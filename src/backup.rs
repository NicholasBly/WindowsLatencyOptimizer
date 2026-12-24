//! Backups: a small one with every value the app can touch, a full copy of the registry, and
//! System Restore points.

use crate::catalog::{Catalog, Tweak};
use crate::engine::{self, Saved, service_key};
use crate::hw::Hardware;
use crate::nvidia::{self, Setting, Value};
use crate::power::{self, Plan};
use crate::reg::{Data, Entry, Key, read_reg_file, reg_file_bytes, write_reg_file};
use crate::sys::{Res, Sys};
use crate::{games, hosts, lasso, priority, timer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const SNAPSHOT: &str = "snapshot.json";
const REG_FILE: &str = "restore-registry.reg";
const NIP_FILE: &str = "nvidia-profile.nip";
const HOSTS_FILE: &str = "hosts.txt";
const HKLM_FILE: &str = "full-HKEY_LOCAL_MACHINE.reg";
const HKU_FILE: &str = "full-HKEY_USERS.reg";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Made by the app before the first change of a session.
    Auto,
    Quick,
    Full,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct NvidiaSaved {
    id: u32,
    name: String,
    value: Value,
}

/// Everything needed to put this PC back the way it was.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Snapshot {
    app: String,
    kind: Kind,
    when: String,
    note: String,
    pc: String,
    settings: Vec<Saved>,
    power_plan: Option<(String, String)>,
    /// The timer resolution kept by the app, if any.
    timer: Option<u32>,
    /// The timer in Process Lasso's settings. Older backups don't have it.
    #[serde(default)]
    lasso: Option<u32>,
    hosts: Option<String>,
    /// Only the driver settings somebody changed. `None` when the driver couldn't be read.
    nvidia: Option<Vec<NvidiaSaved>>,
}

/// A backup as shown in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub folder: String,
    pub kind: Kind,
    pub when: String,
    pub note: String,
    pub count: usize,
}

pub fn stamp(sys: &dyn Sys) -> String {
    let (y, mo, d, h, mi, s) = sys.now();
    format!("{y:04}-{mo:02}-{d:02} {h:02}-{mi:02}-{s:02}")
}

/// `2026-12-23 07-10-12` → `23 Dec 2026, 07:10`
pub fn readable(stamp: &str) -> String {
    let n: Vec<usize> = stamp.split([' ', '-']).filter_map(|p| p.parse().ok()).collect();
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match n[..] {
        [y, m @ 1..=12, d, h, mi, ..] => format!("{d} {} {y}, {h:02}:{mi:02}", MONTHS[m - 1]),
        _ => stamp.to_string(),
    }
}

pub fn root(sys: &dyn Sys) -> Res<String> {
    Ok(format!(r"{}\Backups", sys.data_dir()?))
}

/// Every setting any tweak could change, once each.
fn collect(sys: &dyn Sys, cat: &Catalog, hw: &Hardware) -> Vec<Saved> {
    let mut all: Vec<Saved> = Vec::new();
    let mut push = |s: Saved| {
        let new = match &s {
            Saved::Reg { key, name, .. } => !all.iter().any(|o| {
                matches!(o, Saved::Reg { key: k, name: n, .. }
                    if k.folded() == key.folded() && n.eq_ignore_ascii_case(name))
            }),
            other => !all.contains(other),
        };
        if new {
            all.push(s);
        }
    };
    let of = |t: &Tweak| engine::parts(t, sys, hw);
    cat.tweaks.iter().flat_map(of).filter_map(|p| p.save(sys)).for_each(&mut push);
    Saved::reg(sys, &priority::key(), priority::NAME).into_iter().for_each(&mut push);
    games::save(sys).into_iter().for_each(&mut push);
    all
}

fn registry_entries(settings: &[Saved]) -> Vec<Entry> {
    settings
        .iter()
        .filter_map(|s| match s {
            Saved::Reg { key, name, data, .. } => {
                Some(Entry { key: key.clone(), name: name.clone(), data: data.clone() })
            }
            // A service's start type is a plain registry value too, so the .reg file can fix it.
            Saved::Service { name, start } => {
                Some(Entry { key: service_key(name), name: "Start".into(), data: Some(Data::Dword(*start)) })
            }
            _ => None,
        })
        .collect()
}

fn driver_settings(sys: &dyn Sys) -> Option<Vec<Setting>> {
    Some(sys.nvidia().ok()?.all().ok()?.into_iter().filter(|s| s.changed).collect())
}

/// Saves everything the app can change. Quick, and enough to undo anything done here.
pub fn quick(sys: &dyn Sys, cat: &Catalog, hw: &Hardware, kind: Kind, note: &str) -> Res<Info> {
    let when = stamp(sys);
    let folder = format!(r"{}\{when}", root(sys)?);
    let settings = collect(sys, cat, hw);
    let driver = driver_settings(sys);
    let plan = power::active(sys);
    let hosts_text = hosts::read(sys);
    let snapshot = Snapshot {
        app: env!("CARGO_PKG_VERSION").into(),
        kind,
        when: when.clone(),
        note: note.into(),
        pc: format!("{}, {}", hw.cpu, hw.main_gpu().map_or("no GPU", |g| &g.name)),
        settings,
        power_plan: plan.map(|p| (p.guid, p.name)),
        timer: timer::kept(sys),
        lasso: lasso::find(sys).map(|l| l.resolution),
        hosts: Some(hosts_text.clone()).filter(|t| !t.is_empty()),
        nvidia: driver.as_ref().map(|list| {
            list.iter().map(|s| NvidiaSaved { id: s.id, name: s.name.clone(), value: s.value.clone() }).collect()
        }),
    };
    let put = |name: &str, bytes: &[u8]| sys.write_file(&format!(r"{folder}\{name}"), bytes);
    let comment = format!(
        "Latency Optimizer backup from {}.\nDouble-click this file to put these registry values back by hand.",
        readable(&when)
    );
    put(REG_FILE, &reg_file_bytes(&write_reg_file(&registry_entries(&snapshot.settings), &comment)))?;
    if !hosts_text.is_empty() {
        // Byte for byte, so letters from old Windows code pages survive.
        put(HOSTS_FILE, &sys.read_file(&hosts::path(sys))?)?;
    }
    if let Some(list) = &driver {
        put(NIP_FILE, nvidia::write_nip(list).as_bytes())?;
    }
    // Written last, so a backup that got cut off never shows up in the list.
    put(SNAPSHOT, serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())?.as_bytes())?;
    Ok(info(folder, &snapshot))
}

/// A quick backup plus every key in the registry, as two .reg files.
pub fn full(sys: &dyn Sys, cat: &Catalog, hw: &Hardware, mut progress: impl FnMut(usize, usize)) -> Res<Info> {
    progress(0, 3);
    let made = quick(sys, cat, hw, Kind::Full, "Full registry backup")?;
    for (i, (hive, name)) in [("HKLM", HKLM_FILE), ("HKU", HKU_FILE)].into_iter().enumerate() {
        progress(i + 1, 3);
        let file = format!(r"{}\{name}", made.folder);
        if let Err(e) = sys.run_ok("reg.exe", &["export", hive, &file, "/y"]) {
            let _ = sys.remove_file(&made.folder);
            return Err(format!("The full export didn't finish: {e}"));
        }
    }
    Ok(made)
}

fn info(folder: String, s: &Snapshot) -> Info {
    Info { folder, kind: s.kind, when: readable(&s.when), note: s.note.clone(), count: s.settings.len() }
}

fn load(sys: &dyn Sys, folder: &str) -> Res<Snapshot> {
    let bytes = sys.read_file(&format!(r"{folder}\{SNAPSHOT}"))?;
    serde_json::from_slice(&bytes).map_err(|_| "This backup is damaged and can't be read.".into())
}

/// Newest first.
pub fn list(sys: &dyn Sys) -> Vec<Info> {
    let Ok(root) = root(sys) else { return vec![] };
    let mut names = sys.list_dir(&root);
    names.sort();
    names
        .into_iter()
        .rev()
        .filter_map(|n| {
            let folder = format!(r"{root}\{n}");
            load(sys, &folder).ok().map(|s| info(folder, &s))
        })
        .collect()
}

/// Puts back everything in a backup. Anything already right is left alone. Returns the problems.
pub fn restore(sys: &dyn Sys, hw: &Hardware, folder: &str) -> Res<Vec<String>> {
    let snap = load(sys, folder)?;
    let mut problems: Vec<String> = Vec::new();

    // Games added since the backup aren't in it, so they'd be left behind.
    let known: BTreeSet<String> = snap
        .settings
        .iter()
        .filter_map(|s| match s {
            Saved::Reg { key, .. } => key.parent().map(|p| p.leaf().to_lowercase()),
            _ => None,
        })
        .collect();
    for g in games::list(sys) {
        if !known.contains(&g.exe.to_lowercase()) {
            problems.extend(games::remove(sys, &g.exe).err());
        }
    }

    problems.extend(snap.settings.iter().filter_map(|s| s.restore(sys).err()));
    if let Some((guid, name)) = &snap.power_plan {
        problems.extend(power::activate(sys, &Plan { guid: guid.clone(), name: name.clone() }).err());
    }
    if timer::kept(sys) != snap.timer {
        problems.extend(timer::keep(sys, snap.timer, hw.laptop).err());
    }
    if let (Some(before), Some(now)) = (snap.lasso, lasso::find(sys))
        && before != now.resolution
    {
        problems.extend(lasso::set(sys, before).err());
    }
    if let Some(text) = &snap.hosts
        && hosts::read(sys) != *text
    {
        let bytes = sys.read_file(&format!(r"{folder}\{HOSTS_FILE}")).unwrap_or_else(|_| text.clone().into_bytes());
        problems.extend(hosts::write_bytes(sys, &bytes).err());
    }
    if let Some(saved) = &snap.nvidia {
        problems.extend(restore_driver(sys, saved).err());
    }
    let _ = sys.refresh_mouse();
    problems.dedup();
    Ok(problems)
}

fn restore_driver(sys: &dyn Sys, saved: &[NvidiaSaved]) -> Res<()> {
    let mut drs = sys.nvidia()?;
    let mut touched = false;
    for now in drs.all()?.into_iter().filter(|s| s.changed) {
        if !saved.iter().any(|s| s.id == now.id) {
            drs.reset(now.id)?;
            touched = true;
        }
    }
    for s in saved {
        if drs.get(s.id)?.is_none_or(|now| now.value != s.value) {
            drs.set(s.id, &s.value).map_err(|e| format!("{}: {e}", s.name))?;
            touched = true;
        }
    }
    if touched { drs.save() } else { Ok(()) }
}

pub fn remove(sys: &dyn Sys, folder: &str) -> Res<()> {
    // Only ever delete inside our own folder.
    let root = root(sys)?;
    let inside = folder.strip_prefix(&root).and_then(|r| r.strip_prefix('\\'));
    if inside.is_none_or(|name| name.is_empty() || name.contains("..") || name.contains('\\')) {
        return Err("That isn't one of this app's backups.".into());
    }
    sys.remove_file(folder)
}

/// Keeps the ten newest automatic backups. Ones the user made are never deleted.
pub fn trim_auto(sys: &dyn Sys) {
    for old in list(sys).into_iter().filter(|b| b.kind == Kind::Auto).skip(10) {
        let _ = remove(sys, &old.folder);
    }
}

/// Asks Windows for a restore point. Windows normally allows one per day, so that limit is lifted
/// for a moment.
pub fn restore_point(sys: &dyn Sys) -> Res<()> {
    let key = Key::lm(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore");
    let name = "SystemRestorePointCreationFrequency";
    let before = sys.get(&key, name)?;
    sys.set(&key, name, &Data::Dword(0))?;
    let made = sys.powershell(
        "Checkpoint-Computer -Description 'Before Latency Optimizer changes' -RestorePointType MODIFY_SETTINGS",
    );
    match before {
        Some(d) => sys.set(&key, name, &d)?,
        None => sys.delete(&key, name)?,
    }
    made.map(drop).map_err(|_| {
        "Windows couldn't make a restore point. System Protection is probably off. Turn it on for drive C, then try again.".into()
    })
}

/// Reads a .reg file and says which keys regedit would skip.
pub fn skipped_keys(text: &str) -> Vec<String> {
    read_reg_file(text).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_easy_to_read() {
        assert_eq!(readable("2026-12-23 07-10-12"), "23 Dec 2026, 07:10");
        assert_eq!(readable("whatever"), "whatever");
    }
}
