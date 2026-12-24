//! Your setup in one .reg file, for putting everything back on a fresh Windows.
//!
//! The file works two ways. Double-clicking it imports the registry values, without the app. But tasks,
//! the NVIDIA profile, the power plan and a few others aren't registry values, and some registry keys have
//! a number in them that's different after reinstalling Windows. So the file also has a list of what was
//! turned on, in comments that regedit skips. The app reads only that list and works out the rest for the
//! PC it's on.

use crate::app::View;
use crate::catalog::{Catalog, Risk, Tweak};
use crate::engine::{self, Line, Now, Part, Status, service_key};
use crate::games::{self, Game};
use crate::nvidia::{Setting, Value};
use crate::reg::{Data, Entry, Key, decode_text, write_reg_file};
use crate::sys::{Res, Sys};
use crate::{backup, power, priority, timer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Starts every line that's meant for the app.
const MARK: &str = "; setup: ";

/// One thing in the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Item {
    Tweak {
        id: String,
        /// `false` for something Windows ships turned on and you turned off.
        on: bool,
        /// Only these settings of it. Empty means all.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        only: Vec<String>,
        /// This PC was like that from the start.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        already: bool,
    },
    Nvidia {
        id: u32,
        name: String,
        value: Value,
    },
    Priority {
        value: u32,
    },
    Plan {
        name: String,
    },
    Hosts {
        id: String,
    },
    Game(Game),
    Timer {
        value: u32,
    },
}

const PLANS: [(&str, power::Pick); 2] = [("tweaked", power::Pick::Tweaked), ("plugged-in", power::Pick::PluggedIn)];

pub fn plan(name: &str) -> Option<power::Pick> {
    PLANS.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
}

// ───────────── saving ─────────────

/// Keys with a number or device name in them that a fresh Windows can hand out differently.
fn moves_around(key: &Key) -> bool {
    let path = key.path.to_lowercase();
    path.contains(r"\control\class\{") || path.contains(r"\currentcontrolset\enum\")
}

/// A driver or program brings its own service. Writing to one that isn't installed yet would leave half a
/// service behind.
fn someone_elses_service(t: &Tweak, key: &Key) -> bool {
    !t.needs.is_empty() && key.path.to_lowercase().contains(r"\services\")
}

/// What a double-click can do for one setting. `None` when it needs the app.
fn entry(t: &Tweak, part: &Part, on: bool, sys: &dyn Sys) -> Option<Entry> {
    let read = |key: &Key, name: &str| sys.get(key, name).ok().flatten();
    match part {
        Part::Reg(op) if !moves_around(&op.key) && !someone_elses_service(t, &op.key) => {
            let data = read(&op.key, &op.name);
            // A missing value only means something for a tweak that's off.
            (data.is_some() || !on).then(|| Entry { key: op.key.clone(), name: op.name.clone(), data })
        }
        Part::Token { key, name, .. } => {
            Some(Entry { key: key.clone(), name: name.clone(), data: Some(read(key, name)?) })
        }
        Part::Service { name, .. } if !someone_elses_service(t, &service_key(name)) => {
            let key = service_key(name);
            let data = Some(read(&key, "Start")?);
            Some(Entry { key, name: "Start".into(), data })
        }
        _ => None,
    }
}

/// Lists everything that isn't at the Windows default: for the app, for regedit, and the names of what
/// regedit can't do.
fn collect(sys: &dyn Sys, cat: &Catalog, v: &View, nvidia: &[Setting]) -> (Vec<Item>, Vec<Entry>, Vec<String>) {
    let (mut items, mut entries, mut needs_app) = (Vec::new(), Vec::new(), Vec::new());
    for t in &cat.tweaks {
        // Windows ships some of these turned on. For those, "off" is the change.
        let on = !t.default_on;
        let status = v.status(&t.id);
        let item = |only: Vec<String>, already| Item::Tweak { id: t.id.clone(), on, only, already };
        let parts = engine::parts(t, sys, &v.hw);
        let want = if on { Now::On } else { Now::Off };
        let look: Vec<(&Part, Line)> = parts.iter().map(|p| (p, p.look(sys))).collect();
        let all = match status {
            Status::On => on,
            Status::Off => !on,
            Status::Partial { .. } => {
                items.push(item(
                    look.iter().filter(|(_, l)| l.state == want).map(|(_, l)| l.what.clone()).collect(),
                    false,
                ));
                false
            }
            Status::Already(_) if on => {
                items.push(item(vec![], true));
                continue;
            }
            _ => continue,
        };
        if all {
            items.push(item(vec![], false));
        } else if !matches!(status, Status::Partial { .. }) {
            continue;
        }
        let (mut mine, mut extras, mut missing) = (Vec::new(), Vec::new(), false);
        for (part, line) in &look {
            if line.state == want {
                match entry(t, part, on, sys) {
                    Some(e) => mine.push(e),
                    None => missing = true,
                }
            } else if all && line.state == Now::Quiet {
                extras.extend(entry(t, part, on, sys));
            }
        }
        // The extras only make sense along with the rest. Like sending Game Bar's links nowhere, which is no
        // good while Game Bar is still there.
        if !missing {
            mine.append(&mut extras);
        }
        entries.append(&mut mine);
        if missing {
            needs_app.push(t.title.clone());
        }
    }
    if let Some(value) = v.priority.filter(|p| *p != priority::DEFAULT) {
        items.push(Item::Priority { value });
        entries.push(Entry { key: priority::key(), name: priority::NAME.into(), data: Some(Data::Dword(value)) });
    }
    for g in &v.games {
        items.push(Item::Game(g.clone()));
        entries.extend(games::entries(g));
    }
    let changed: Vec<&Setting> = nvidia.iter().filter(|s| s.changed).collect();
    if !changed.is_empty() {
        needs_app.push(format!("NVIDIA profile, {} settings", changed.len()));
        items.extend(changed.iter().map(|s| Item::Nvidia { id: s.id, name: s.name.clone(), value: s.value.clone() }));
    }
    let picked = v.plan.as_ref().and_then(power::picked);
    if let Some((name, _)) = PLANS.iter().find(|(_, p)| Some(*p) == picked) {
        needs_app.push("Power plan".into());
        items.push(Item::Plan { name: (*name).into() });
    }
    if let Some(value) = v.timer_set() {
        needs_app.push("Timer resolution".into());
        items.push(Item::Timer { value });
    }
    let blocked: Vec<&String> = v.hosts.iter().filter(|(_, s)| **s == Status::On).map(|(id, _)| id).collect();
    if !blocked.is_empty() {
        needs_app.push("Blocked tracking servers".into());
        items.extend(blocked.into_iter().map(|id| Item::Hosts { id: id.clone() }));
    }
    (items, entries, needs_app)
}

/// The text of the .reg file, and how many things are in it.
pub fn write(sys: &dyn Sys, cat: &Catalog, v: &View, nvidia: &[Setting]) -> Res<(String, usize)> {
    let (items, mut entries, needs_app) = collect(sys, cat, v, nvidia);
    if items.is_empty() {
        return Err("There's nothing to save yet. Everything is at the Windows default.".into());
    }
    // Two tweaks can share a setting.
    let mut seen = std::collections::BTreeSet::new();
    entries.retain(|e| seen.insert((e.key.folded(), e.name.to_lowercase())));

    let gpu = v.hw.main_gpu().map_or("no GPU", |g| &g.name);
    let mut about = format!(
        "My setup, saved by Latency Optimizer {} on {}.\nMade on: {}, {gpu}\n\nThe best way to put it back: open Latency Optimizer, \
         go to Backup & undo, and click \"Load a setup\".\nYou can also double-click this file and restart, but that only does the \
         registry part.",
        env!("CARGO_PKG_VERSION"),
        backup::readable(&backup::stamp(sys)),
        v.hw.cpu,
    );
    if !needs_app.is_empty() {
        about += " These need the app, at least for a part of it:";
        for name in &needs_app {
            about += &format!("\n  - {name}");
        }
    }
    let mut out = write_reg_file(&entries, &about);
    out += "\r\n; ----- Latency Optimizer reads the lines below. Leave them as they are. -----\r\n";
    for i in &items {
        out += &format!("{MARK}{}\r\n", serde_json::to_string(i).map_err(|e| e.to_string())?);
    }
    // The profile counts as one, and what was never changed doesn't count.
    let nvidia = usize::from(items.iter().any(|i| matches!(i, Item::Nvidia { .. })));
    let others = items.iter().filter(|i| !matches!(i, Item::Nvidia { .. } | Item::Tweak { already: true, .. })).count();
    Ok((out, others + nvidia))
}

// ───────────── loading ─────────────

/// One line in the "Load a setup" window.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub title: String,
    pub note: String,
    pub risk: Risk,
    pub on: bool,
    pub items: Vec<Item>,
}

/// What loading a file would do on this PC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub rows: Vec<Row>,
    /// How many are like that already.
    pub same: usize,
    /// Names of things that this PC or this version of the app can't do.
    pub not_here: Vec<String>,
}

pub fn read(bytes: &[u8]) -> Res<Vec<Result<Item, String>>> {
    let text = decode_text(bytes);
    let lines = text.lines().filter_map(|l| l.trim().strip_prefix(MARK.trim_end()));
    let items: Vec<_> = lines
        .map(|l| serde_json::from_str(l.trim()).map_err(|_| "Something from a newer version of this app".to_string()))
        .collect();
    if items.is_empty() {
        return Err("This file wasn't made with \"Export my setup\", so the app doesn't know what's in it.".into());
    }
    Ok(items)
}

/// Compares the list with this PC. The file can come from anywhere, so only things the app knows count.
pub fn compare(items: Vec<Result<Item, String>>, cat: &Catalog, v: &View, nvidia: &BTreeMap<u32, Value>) -> Loaded {
    let mut out = Loaded::default();
    let mut driver: Vec<Item> = Vec::new();
    for item in items {
        let item = match item {
            Ok(i) => i,
            Err(why) => {
                out.not_here.push(why);
                continue;
            }
        };
        let mut row = |title: String, note: String, risk: Risk, on: bool| {
            out.rows.push(Row { title, note, risk, on, items: vec![item.clone()] });
        };
        match &item {
            Item::Tweak { id, on, only, already } => {
                let Some(t) = cat.tweak(id) else {
                    out.not_here.push(id.clone());
                    continue;
                };
                let status = v.status(id);
                if !status.can_change() {
                    match status {
                        Status::Already(_) => out.same += 1,
                        _ => out.not_here.push(t.title.clone()),
                    }
                    continue;
                }
                let want = if *on { Now::On } else { Now::Off };
                let lines = v.tweaks.get(id).map(|s| s.lines.as_slice()).unwrap_or_default();
                let picked = |l: &&Line| only.is_empty() || only.contains(&l.what);
                if !lines.iter().filter(picked).any(|l| matches!(l.state, Now::On | Now::Off) && l.state != want) {
                    out.same += 1;
                    continue;
                }
                let title = if *on { t.title.clone() } else { format!("Off: {}", t.title) };
                let warning = t.warning(&v.facts).filter(|_| *on).unwrap_or(&t.summary);
                let note = if only.is_empty() { warning.to_string() } else { format!("Partly: {}", only.join(", ")) };
                // Nobody picked it in that case, so it isn't picked here either when it's a risky one.
                row(title, note, if *on { t.risk } else { Risk::Safe }, !(*already && t.risk == Risk::Expert));
            }
            Item::Nvidia { id, value, .. } => {
                if v.nvidia.is_err() {
                    if out.not_here.last().is_none_or(|l| l != "NVIDIA profile") {
                        out.not_here.push("NVIDIA profile".into());
                    }
                } else if nvidia.get(id) != Some(value) {
                    driver.push(item);
                }
            }
            Item::Priority { value } if *value > 0x3F => out.not_here.push(priority::NAME.into()),
            Item::Priority { value } if v.priority == Some(*value) => out.same += 1,
            Item::Priority { value } => {
                row(format!("{} {value:02X}", priority::NAME), priority::decode(*value).sentence(), Risk::Safe, true);
            }
            Item::Plan { name } => match plan(name) {
                None => out.not_here.push("Power plan".into()),
                pick if v.plan.as_ref().and_then(power::picked) == pick => out.same += 1,
                Some(power::Pick::PluggedIn) => {
                    row(
                        "Low latency power plan while plugged in".into(),
                        "Works like Balanced on battery.".into(),
                        Risk::Safe,
                        true,
                    );
                }
                Some(_) => row(
                    "TweakedBitsum power plan".into(),
                    "Keeps every CPU core awake and at full speed. Uses more power at idle.".into(),
                    Risk::Safe,
                    true,
                ),
            },
            Item::Hosts { id } => match cat.hosts.iter().find(|g| g.id == *id) {
                None => out.not_here.push(id.clone()),
                Some(_) if v.hosts.get(id) == Some(&Status::On) => out.same += 1,
                Some(g) => row(format!("Block {}", g.title), "Adds lines to the hosts file.".into(), Risk::Safe, true),
            },
            Item::Game(g) => {
                let fine = games::clean_name(&g.exe).is_ok_and(|n| n == g.exe)
                    && g.cpu.is_none_or(|c| (1..=6).contains(&c))
                    && g.io.is_none_or(|i| i <= 3);
                if !fine {
                    out.not_here.push(g.exe.clone());
                } else if v.games.iter().any(|n| n.exe.eq_ignore_ascii_case(&g.exe) && (n.cpu, n.io) == (g.cpu, g.io)) {
                    out.same += 1;
                } else {
                    row(format!("Priority for {}", g.exe), g.describe(), Risk::Safe, true);
                }
            }
            Item::Timer { value } if !timer::RANGE.contains(value) => out.not_here.push("Timer resolution".into()),
            Item::Timer { value } if v.timer_set() == Some(*value) => out.same += 1,
            Item::Timer { value } => {
                let how = if v.lasso.is_some() { "Process Lasso sets it." } else { "A startup task holds it." };
                row(format!("Timer resolution at {}", timer::label(*value)), how.into(), Risk::Safe, true);
            }
        }
    }
    if !driver.is_empty() {
        let names: Vec<&str> = driver
            .iter()
            .filter_map(|i| if let Item::Nvidia { name, .. } = i { Some(name.as_str()) } else { None })
            .collect();
        let shown = names.iter().take(4).copied().collect::<Vec<_>>().join(", ");
        let more = if names.len() > 4 { format!(" and {} more", names.len() - 4) } else { String::new() };
        out.rows.push(Row {
            title: if names.len() == 1 {
                "NVIDIA profile, 1 setting".into()
            } else {
                format!("NVIDIA profile, {} settings", names.len())
            },
            note: shown + &more,
            risk: Risk::Safe,
            on: true,
            items: driver,
        });
    }
    out
}
