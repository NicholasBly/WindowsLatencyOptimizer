//! Turns a tweak into concrete changes, reads their current state, and makes or undoes them.

use crate::catalog::{Builtin, RegOp, Tweak};
use crate::hw::{Hardware, Series, Vendor};
use crate::reg::{Data, Key};
use crate::sys::{Res, Sys};
use serde::{Deserialize, Serialize};

/// One thing a tweak changes.
#[derive(Clone, Debug)]
pub enum Part {
    Reg(RegOp),
    /// One `name=value;` inside a longer text value.
    Token {
        key: Key,
        name: String,
        token: String,
        on: String,
    },
    Service {
        name: String,
        off: u32,
    },
    Task {
        path: String,
    },
    Bcd {
        entry: Option<String>,
        element: String,
        on: String,
        off: Option<String>,
    },
    MemoryCompression,
    Hibernate,
    /// A device that gets disabled in Device Manager.
    Device {
        instance: String,
        label: String,
    },
    GameBar,
    /// Discord's own settings file.
    Discord {
        path: String,
    },
    /// Always the way the tweak wants it on this PC, with the reason.
    Already(String),
}

/// What a part is right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    On,
    Off,
    /// Changed along with the rest but doesn't decide whether the tweak is on.
    Quiet,
    /// Doesn't exist on this PC, so there's nothing to change.
    Gone,
    Unknown,
}

/// A row in the "What this changes" list.
#[derive(Clone, Debug)]
pub struct Line {
    pub what: String,
    pub now: String,
    pub on: String,
    pub off: String,
    pub key: Option<Key>,
    pub state: Now,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    On,
    Off,
    Partial {
        on: usize,
        total: usize,
    },
    /// Nothing to do: this PC is already like that.
    Already(String),
    /// Can't be offered here.
    Blocked(String),
    Unknown(String),
}

impl Status {
    pub fn is_on(&self) -> bool {
        matches!(self, Status::On | Status::Already(_))
    }

    /// Whether the switch can be clicked.
    pub fn can_change(&self) -> bool {
        matches!(self, Status::On | Status::Off | Status::Partial { .. })
    }
}

#[derive(Clone, Debug)]
pub struct State {
    pub status: Status,
    pub lines: Vec<Line>,
}

const MISSING: &str = "not set";

fn show(data: Option<&Data>) -> String {
    data.map_or(MISSING.to_string(), ToString::to_string)
}

// ───────────── boot settings ─────────────

/// The registry copy of a boot setting. Reading it there avoids bcdedit's output, which changes
/// with the Windows display language.
fn bcd_id(element: &str) -> Option<(u32, &'static [(&'static str, u64)])> {
    Some(match element {
        "hypervisorlaunchtype" => (0x2500_00F0, &[("off", 0), ("auto", 1)]),
        "useplatformclock" => (0x2600_00A2, &[("no", 0), ("yes", 1)]),
        _ => return None,
    })
}

fn bcd_read(sys: &dyn Sys, entry: &str, element: &str) -> Option<String> {
    let (id, names) = bcd_id(element)?;
    let key = Key::lm(&format!(r"BCD00000000\Objects\{entry}\Elements\{id:08x}"));
    let Some(Data::Binary(bytes)) = sys.get(&key, "Element").ok().flatten() else { return None };
    let number = bytes.iter().take(8).rev().fold(0u64, |n, b| (n << 8) | u64::from(*b));
    Some(names.iter().find(|(_, v)| *v == number).map_or_else(|| number.to_string(), |(n, _)| n.to_string()))
}

fn bcd_write(sys: &dyn Sys, entry: Option<&str>, element: &str, value: Option<&str>) -> Res<()> {
    let entry = entry.unwrap_or("{current}");
    match value {
        Some(v) => sys.run_ok("bcdedit.exe", &["/set", entry, element, v]).map(drop),
        // bcdedit complains when there's nothing to delete, which is fine.
        None => sys.run("bcdedit.exe", &["/deletevalue", entry, element]).map(drop),
    }
}

// ───────────── services, tasks, devices ─────────────

pub fn service_key(name: &str) -> Key {
    Key::lm(&format!(r"SYSTEM\CurrentControlSet\Services\{name}"))
}

const DISABLED: u32 = 4;

fn start_label(start: u32) -> &'static str {
    match start {
        0 | 1 => "starts with Windows",
        2 => "automatic",
        3 => "manual",
        _ => "disabled",
    }
}

fn task_file(sys: &dyn Sys, path: &str) -> String {
    sys.expand(&format!(r"%SystemRoot%\System32\Tasks{path}"))
}

/// Reads whether a scheduled task is enabled. `None` when the task doesn't exist.
fn task_enabled(sys: &dyn Sys, path: &str) -> Option<bool> {
    let bytes = sys.read_file(&task_file(sys, path)).ok()?;
    let text = crate::reg::decode_text(&bytes);
    // Triggers have their own <Enabled>, so only look inside <Settings>.
    let settings = text.split("<Settings>").nth(1).and_then(|s| s.split("</Settings>").next()).unwrap_or("");
    Some(!settings.contains("<Enabled>false</Enabled>"))
}

fn set_task(sys: &dyn Sys, path: &str, enabled: bool) -> Res<()> {
    let flag = if enabled { "/enable" } else { "/disable" };
    sys.run_ok("schtasks.exe", &["/change", "/tn", path, flag]).map(drop)
}

fn device_enabled(sys: &dyn Sys, instance: &str) -> bool {
    let key = Key::lm(&format!(r"SYSTEM\CurrentControlSet\Enum\{instance}"));
    sys.dword(&key, "ConfigFlags").unwrap_or(0) & 1 == 0
}

fn set_device(sys: &dyn Sys, instance: &str, enabled: bool) -> Res<()> {
    let flag = if enabled { "/enable-device" } else { "/disable-device" };
    let out = sys.run("pnputil.exe", &[flag, instance])?;
    // 3010 means "done, restart to finish".
    if out.ok() || out.code == 3010 {
        Ok(())
    } else {
        Err(format!("Windows wouldn't change the device: {}", out.text.trim()))
    }
}

// ───────────── memory compression, hibernation, Game Bar, Discord ─────────────

fn superfetch() -> Key {
    Key::lm(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Superfetch")
}

fn sysmain_disabled(sys: &dyn Sys) -> bool {
    sys.dword(&service_key("SysMain"), "Start") == Some(DISABLED)
}

fn compression_on(sys: &dyn Sys) -> bool {
    sys.dword(&superfetch(), "AdminDisable").unwrap_or(0) & 0x200 == 0
}

fn set_compression(sys: &dyn Sys, on: bool) -> Res<()> {
    if on {
        // The setting lives in the SysMain service, so that has to be able to run.
        if sysmain_disabled(sys) {
            sys.set_service_start("SysMain", 2)?;
        }
        sys.powershell("Enable-MMAgent -MemoryCompression").map(drop)
    } else {
        sys.powershell("Disable-MMAgent -MemoryCompression").map(drop)
    }
}

fn power_key() -> Key {
    Key::lm(r"SYSTEM\CurrentControlSet\Control\Power")
}

fn hibernation_on(sys: &dyn Sys) -> bool {
    // Windows only looks at the second value when the first one is missing.
    let on = |v: Option<u32>| v.map(|v| v != 0 && v != u32::MAX);
    on(sys.dword(&power_key(), "HibernateEnabled"))
        .or_else(|| on(sys.dword(&power_key(), "HibernateEnabledDefault")))
        .unwrap_or(false)
}

fn set_hibernation(sys: &dyn Sys, on: bool) -> Res<()> {
    sys.run_ok("powercfg.exe", &["/hibernate", if on { "on" } else { "off" }]).map(drop)
}

fn app_packages() -> Key {
    Key::cu(r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages")
}

const GAME_BAR: &str = "Microsoft.XboxGamingOverlay_";

/// Whether the signed-in user has a Store app whose package name starts like this.
pub fn has_app(sys: &dyn Sys, start: &str) -> bool {
    sys.subkeys(&app_packages()).iter().any(|k| k.starts_with(start))
}

fn game_bar_installed(sys: &dyn Sys) -> bool {
    has_app(sys, GAME_BAR)
}

fn set_game_bar(sys: &dyn Sys, install: bool) -> Res<()> {
    if install {
        let from_disk = "$m = Get-ChildItem \"$env:ProgramFiles\\WindowsApps\\Microsoft.XboxGamingOverlay_*_8wekyb3d8bbwe\\AppxManifest.xml\" \
                         | Sort-Object FullName | Select-Object -Last 1; if (-not $m) { throw 'not on disk' }; \
                         Add-AppxPackage -DisableDevelopmentMode -Register $m.FullName";
        sys.powershell(from_disk).map(drop).map_err(|_| {
            let _ = sys.open("ms-windows-store://pdp/?productid=9NZKPSTSNW4P", "");
            "Windows no longer has Game Bar on disk. Its Microsoft Store page just opened, so click Install there."
                .into()
        })
    } else {
        sys.powershell(
            "Get-Process GameBar,GameBarFTServer -ErrorAction SilentlyContinue | Stop-Process -Force; \
             Get-AppxPackage Microsoft.XboxGamingOverlay | Remove-AppxPackage",
        )
        .map(drop)
    }
}

/// Without this, Windows nags "You'll need a new app to open this link" when a game asks for the
/// Game Bar that's no longer there.
fn game_bar_link() -> Vec<Part> {
    let root = Key::cu(r"Software\Classes\ms-gamingoverlay");
    let command = root.join(r"shell\open\command");
    [
        (command, "", r#""%SystemRoot%\System32\systray.exe""#),
        (root.clone(), "", "URL:ms-gamingoverlay"),
        (root.clone(), "URL Protocol", ""),
        (root, "NoOpenWith", ""),
    ]
    .into_iter()
    .map(|(key, name, value)| {
        let on = if value.contains('%') { Data::ExpandSz(value.into()) } else { Data::Sz(value.into()) };
        Part::Reg(RegOp { key, name: name.into(), on, off: None, accept: vec![], on_if_missing: false, quiet: true })
    })
    .collect()
}

const DISCORD_FIELD: &str = "enableHardwareAcceleration";

fn discord_json(sys: &dyn Sys, path: &str) -> Res<serde_json::Map<String, serde_json::Value>> {
    let text = crate::reg::decode_text(&sys.read_file(path)?);
    serde_json::from_str(&text).map_err(|_| "Discord's settings file couldn't be read".to_string())
}

fn set_discord(sys: &dyn Sys, path: &str, gpu: bool) -> Res<()> {
    let name = path.rsplit('\\').nth(1).unwrap_or("discord").to_string();
    if sys.is_running(&format!("{name}.exe")) {
        return Err("Discord is running and would undo this. Right-click its icon by the clock, pick Quit Discord, then try again.".into());
    }
    let mut json = discord_json(sys, path)?;
    if gpu {
        json.remove(DISCORD_FIELD);
    } else {
        json.insert(DISCORD_FIELD.into(), false.into());
    }
    let text = serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?;
    sys.write_file(path, text.as_bytes())
}

// ───────────── "a=1;b=2;" values ─────────────

fn token_get(text: &str, token: &str) -> Option<String> {
    text.split(';')
        .filter_map(|p| p.split_once('='))
        .find(|(n, _)| n.eq_ignore_ascii_case(token))
        .map(|(_, v)| v.into())
}

fn token_set(text: &str, token: &str, value: Option<&str>) -> String {
    let mut parts: Vec<String> = text
        .split(';')
        .filter(|p| !p.trim().is_empty() && !p.split('=').next().unwrap_or("").eq_ignore_ascii_case(token))
        .map(str::to_string)
        .collect();
    if let Some(v) = value {
        parts.push(format!("{token}={v}"));
    }
    if parts.is_empty() { String::new() } else { parts.join(";") + ";" }
}

// ───────────── parts ─────────────

fn reg(key: Key, name: &str, on: Data, off: Option<Data>) -> Part {
    let quiet = off.as_ref() == Some(&on);
    Part::Reg(RegOp { key, name: name.into(), on, off, accept: vec![], on_if_missing: false, quiet })
}

/// Network adapter settings are text, and each adapter lists its own defaults and limits.
fn nic_parts(sys: &dyn Sys, hw: &Hardware, words: &[(&str, u32)]) -> Vec<Part> {
    let mut parts = Vec::new();
    for nic in hw.ethernet() {
        let Some(class) = &nic.class_key else { continue };
        for (word, want) in words {
            let info = class.join(&format!(r"Ndi\Params\{word}"));
            let Some(default) = sys.text(&info, "Default") else { continue };
            let number = |name: &str| sys.text(&info, name).and_then(|t| t.trim().parse::<u32>().ok());
            let want = number("Max").map_or(*want, |max| (*want).min(max)).max(number("Min").unwrap_or(0));
            // A list setting can only take one of its choices.
            let choices: Vec<String> = sys.values(&info.join("Enum")).into_iter().map(|(n, _)| n).collect();
            if !choices.is_empty() && !choices.contains(&want.to_string()) {
                continue;
            }
            let mut part = reg(class.clone(), word, Data::Sz(want.to_string()), Some(Data::Sz(default.clone())));
            if let Part::Reg(op) = &mut part {
                op.on_if_missing = default.trim() == want.to_string();
            }
            parts.push(part);
        }
    }
    parts
}

const NIC_POWER: [(&str, u32); 9] = [
    ("*EEE", 0),
    ("AdvancedEEE", 0),
    ("EEELinkAdvertisement", 0),
    ("EnableGreenEthernet", 0),
    ("GigaLite", 0),
    ("PowerSavingMode", 0),
    ("ULPMode", 0),
    ("ReduceSpeedOnPowerDown", 0),
    ("*SelectiveSuspend", 0),
];
const NIC_BUFFERS: [(&str, u32); 2] = [("*ReceiveBuffers", 2048), ("*TransmitBuffers", 4096)];
const NIC_OFFLOAD: [(&str, u32); 14] = [
    ("*IPChecksumOffloadIPv4", 0),
    ("*TCPChecksumOffloadIPv4", 0),
    ("*TCPChecksumOffloadIPv6", 0),
    ("*UDPChecksumOffloadIPv4", 0),
    ("*UDPChecksumOffloadIPv6", 0),
    ("*LsoV1IPv4", 0),
    ("*LsoV2IPv4", 0),
    ("*LsoV2IPv6", 0),
    ("*UsoIPv4", 0),
    ("*UsoIPv6", 0),
    ("*RscIPv4", 0),
    ("*RscIPv6", 0),
    ("*PMARPOffload", 0),
    ("*PMNSOffload", 0),
];

fn builtin_parts(b: Builtin, sys: &dyn Sys, hw: &Hardware) -> Vec<Part> {
    let gpus = |f: &dyn Fn(&crate::hw::Gpu) -> Option<Part>| hw.gpus.iter().filter_map(f).collect::<Vec<_>>();
    match b {
        Builtin::MouseRefresh => vec![],
        Builtin::Hpet => {
            let clock = Part::Bcd {
                entry: hw.boot_entry.clone(),
                element: "useplatformclock".into(),
                on: String::new(),
                off: None,
            };
            if hw.hpet.is_empty() {
                return vec![Part::Already("Your PC doesn't have an HPET device, so it's already off.".into()), clock];
            }
            let devices = hw
                .hpet
                .iter()
                .map(|i| Part::Device { instance: i.clone(), label: "High precision event timer".into() });
            devices.chain([clock]).collect()
        }
        Builtin::GpuPstates => gpus(&|g| {
            let key = g.class_key.clone().filter(|_| g.vendor == Vendor::Nvidia)?;
            Some(reg(key, "DisableDynamicPstate", Data::Dword(1), None))
        }),
        Builtin::GpuMsi => gpus(&|g| {
            let key = g.interrupt_key().join("MessageSignaledInterruptProperties");
            let already = sys.dword(&key, "MSISupported") == Some(1);
            if already && (g.vendor != Vendor::Nvidia || g.series() >= Series::Rtx30) {
                return Some(Part::Already(format!("The driver already does this for your {}.", g.name)));
            }
            Some(reg(key, "MSISupported", Data::Dword(1), Some(Data::Dword(0))))
        }),
        Builtin::GpuIrq => hw
            .main_gpu()
            .map(|g| reg(g.interrupt_key().join("Affinity Policy"), "DevicePriority", Data::Dword(3), None))
            .into_iter()
            .collect(),
        Builtin::LegacyGpuIrq => {
            let key = crate::priority::key();
            let mut names: Vec<String> = sys
                .values(&key)
                .into_iter()
                .map(|(n, _)| n)
                .filter(|n| {
                    let digits = n.strip_prefix("IRQ").and_then(|n| n.strip_suffix("Priority")).unwrap_or("");
                    digits.len() > 1 && digits.bytes().all(|b| b.is_ascii_digit())
                })
                .collect();
            if let Some(irq) = hw.main_gpu().and_then(|g| g.irq) {
                let name = format!("IRQ{irq}Priority");
                if irq != 0 && irq != 8 && !names.contains(&name) {
                    names.push(name);
                }
            }
            names.into_iter().map(|n| reg(key.clone(), &n, Data::Dword(1), None)).collect()
        }
        Builtin::WindowedOpt => vec![Part::Token {
            key: Key::cu(r"Software\Microsoft\DirectX\UserGpuPreferences"),
            name: "DirectXUserGlobalSettings".into(),
            token: "SwapEffectUpgradeEnable".into(),
            on: "1".into(),
        }],
        Builtin::Gamebar => [Part::GameBar].into_iter().chain(game_bar_link()).collect(),
        // Nobody turned it off if it was never there, so undo mustn't turn it on.
        Builtin::Hibernate if sys.dword(&power_key(), "HibernateEnabled").is_none() && !hibernation_on(sys) => {
            vec![Part::Already("This PC doesn't use hibernation, so it's already off.".into())]
        }
        Builtin::Hibernate => vec![Part::Hibernate],
        Builtin::MemoryCompression => vec![Part::MemoryCompression],
        Builtin::Hvci => {
            let key =
                Key::lm(r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity");
            // Same here. PCs upgraded from Windows 10 often never had it.
            if sys.dword(&key, "Enabled").is_none() {
                return vec![Part::Already(
                    "Memory integrity was never turned on on this PC. If you want it, it's in Windows Security under Device \
                     security > Core isolation."
                        .into(),
                )];
            }
            vec![reg(key, "Enabled", Data::Dword(0), Some(Data::Dword(1)))]
        }
        Builtin::NicPower => nic_parts(sys, hw, &NIC_POWER),
        Builtin::NicBuffers => nic_parts(sys, hw, &NIC_BUFFERS),
        Builtin::NicOffload => nic_parts(sys, hw, &NIC_OFFLOAD),
        // Handled in `parts`, because it decides about the whole tweak.
        Builtin::NvTelemetry => vec![],
        Builtin::DiscordGpu => hw.discord.iter().map(|p| Part::Discord { path: p.clone() }).collect(),
    }
}

/// Whether the driver was installed without any of its reporting parts. Opt-outs that are already set
/// don't count as "never installed", so they can still be undone.
fn telemetry_never_installed(t: &Tweak, sys: &dyn Sys, hw: &Hardware) -> bool {
    hw.nvidia_telemetry == Some(false)
        && t.services.iter().all(|s| sys.dword(&service_key(&s.name), "Start").is_none())
        && t.tasks.iter().all(|p| !sys.file_exists(&task_file(sys, p)))
        && t.reg.iter().all(|r| matches!(sys.get(&r.key, &r.name), Ok(None)))
}

/// Everything a tweak changes on this particular PC.
pub fn parts(t: &Tweak, sys: &dyn Sys, hw: &Hardware) -> Vec<Part> {
    if t.builtin == Some(Builtin::NvTelemetry) && telemetry_never_installed(t, sys, hw) {
        let why = "NVIDIA's telemetry isn't on this PC: no reporting service, no tasks, and the driver came without its \
                   telemetry file. That's what NVCleanstall does when you turn telemetry off there.";
        return vec![Part::Already(why.into())];
    }
    let mut out: Vec<Part> = t.reg.iter().cloned().map(Part::Reg).collect();
    out.extend(t.services.iter().map(|s| Part::Service { name: s.name.clone(), off: s.off.number() }));
    out.extend(t.tasks.iter().map(|p| Part::Task { path: p.clone() }));
    out.extend(t.bcd.iter().map(|b| Part::Bcd {
        entry: hw.boot_entry.clone(),
        element: b.element.clone(),
        on: b.on.clone(),
        off: b.off.clone(),
    }));
    if let Some(b) = t.builtin {
        out.extend(builtin_parts(b, sys, hw));
    }
    out
}

impl Part {
    pub fn look(&self, sys: &dyn Sys) -> Line {
        let line = |what: &str, now: String, on: &str, off: &str, state: Now| Line {
            what: what.into(),
            now,
            on: on.into(),
            off: off.into(),
            key: None,
            state,
        };
        let flag = |yes: bool| if yes { Now::On } else { Now::Off };
        match self {
            Part::Reg(op) => {
                let read = sys.get(&op.key, &op.name);
                let state = match &read {
                    Err(_) => Now::Unknown,
                    Ok(_) if op.quiet => Now::Quiet,
                    Ok(None) => flag(op.on_if_missing),
                    Ok(Some(d)) => flag(d.same(&op.on) || op.accept.iter().any(|a| d.same(a))),
                };
                let now = read.map_or_else(|e| e, |d| show(d.as_ref()));
                let name = if op.name.is_empty() { "(Default)" } else { &op.name };
                let mut l = line(name, now, &op.on.to_string(), &show(op.off.as_ref()), state);
                l.key = Some(op.key.clone());
                l
            }
            Part::Token { key, name, token, on } => {
                let now = sys.text(key, name).and_then(|t| token_get(&t, token));
                let state = flag(now.as_deref() == Some(on));
                let mut l = line(token, now.unwrap_or(MISSING.into()), on, MISSING, state);
                l.key = Some(key.clone());
                l
            }
            Part::Service { name, off } => {
                let start = sys.dword(&service_key(name), "Start");
                let state = start.map_or(Now::Gone, |s| flag(s == DISABLED));
                let now = start.map_or("not installed", start_label).to_string();
                let mut l = line(&format!("{name} service"), now, "disabled", start_label(*off), state);
                l.key = start.map(|_| service_key(name));
                l
            }
            Part::Task { path } => {
                let on = task_enabled(sys, path);
                let now = on.map_or("not installed", |e| if e { "enabled" } else { "disabled" }).to_string();
                let short = path.rsplit('\\').next().unwrap_or(path);
                line(&format!("{short} task"), now, "disabled", "enabled", on.map_or(Now::Gone, |e| flag(!e)))
            }
            Part::Bcd { entry, element, on, off } => {
                let Some(entry) = entry else {
                    return line(
                        element,
                        "couldn't be read".into(),
                        on,
                        off.as_deref().unwrap_or(MISSING),
                        Now::Unknown,
                    );
                };
                let now = bcd_read(sys, entry, element);
                // An empty "on" means the setting shouldn't exist.
                let state = if on.is_empty() { flag(now.is_none()) } else { flag(now.as_deref() == Some(on)) };
                // A setting that has to be missing both ways only gets cleaned up, it isn't the tweak.
                let state = if on.is_empty() && off.is_none() && state == Now::On { Now::Quiet } else { state };
                let label = |v: &str| if v.is_empty() { MISSING.to_string() } else { v.to_string() };
                line(
                    &format!("Boot setting {element}"),
                    label(now.as_deref().unwrap_or("")),
                    &label(on),
                    &label(off.as_deref().unwrap_or("")),
                    state,
                )
            }
            Part::MemoryCompression => {
                let (now, off) = match (sysmain_disabled(sys), compression_on(sys)) {
                    (true, _) => ("off, because the SysMain service is disabled", true),
                    (_, on) => (if on { "on" } else { "off" }, !on),
                };
                line("Memory compression", now.into(), "off", "on", flag(off))
            }
            Part::Hibernate => {
                let on = hibernation_on(sys);
                line("Hibernation", if on { "on" } else { "off" }.into(), "off", "on", flag(!on))
            }
            Part::Device { instance, label } => {
                let on = device_enabled(sys, instance);
                line(label, if on { "enabled" } else { "disabled" }.into(), "disabled", "enabled", flag(!on))
            }
            Part::GameBar => {
                if !sys.key_exists(&app_packages()) {
                    return line("Xbox Game Bar", "couldn't be checked".into(), "removed", "installed", Now::Unknown);
                }
                let there = game_bar_installed(sys);
                line(
                    "Xbox Game Bar",
                    if there { "installed" } else { "removed" }.into(),
                    "removed",
                    "installed",
                    flag(!there),
                )
            }
            Part::Discord { path } => {
                let name = path.rsplit('\\').nth(1).unwrap_or("Discord");
                match discord_json(sys, path) {
                    Ok(json) => {
                        let gpu = json.get(DISCORD_FIELD).and_then(|v| v.as_bool()).unwrap_or(true);
                        line(
                            &format!("{name} GPU acceleration"),
                            if gpu { "on" } else { "off" }.into(),
                            "off",
                            "on",
                            flag(!gpu),
                        )
                    }
                    Err(e) => line(name, e, "off", "on", Now::Unknown),
                }
            }
            Part::Already(why) => line(why, "nothing to change".into(), "", "", Now::Quiet),
        }
    }

    fn change(&self, sys: &dyn Sys, on: bool) -> Res<()> {
        match self {
            Part::Reg(op) if on => sys.set(&op.key, &op.name, &op.on),
            Part::Reg(op) => match &op.off {
                Some(d) => sys.set(&op.key, &op.name, d),
                None => sys.delete(&op.key, &op.name),
            },
            Part::Token { key, name, token, on: value } => {
                let old = sys.text(key, name).unwrap_or_default();
                let new = token_set(&old, token, on.then_some(value.as_str()));
                if new.is_empty() { sys.delete(key, name) } else { sys.set(key, name, &Data::Sz(new)) }
            }
            Part::Service { name, off } => {
                if sys.dword(&service_key(name), "Start").is_none() {
                    return Ok(());
                }
                sys.set_service_start(name, if on { DISABLED } else { *off })
            }
            Part::Task { path } => match task_enabled(sys, path) {
                Some(enabled) if enabled == on => set_task(sys, path, !on),
                _ => Ok(()),
            },
            Part::Bcd { entry, element, on: want, off } => {
                let value = if on { Some(want.as_str()).filter(|v| !v.is_empty()) } else { off.as_deref() };
                bcd_write(sys, entry.as_deref(), element, value)
            }
            Part::MemoryCompression => set_compression(sys, !on),
            Part::Hibernate => set_hibernation(sys, !on),
            Part::Device { instance, .. } => {
                if device_enabled(sys, instance) == on {
                    set_device(sys, instance, !on)
                } else {
                    Ok(())
                }
            }
            Part::GameBar => {
                if game_bar_installed(sys) == on {
                    set_game_bar(sys, !on)
                } else {
                    Ok(())
                }
            }
            Part::Discord { path } => set_discord(sys, path, !on),
            Part::Already(_) => Ok(()),
        }
    }

    /// Records the current state so a backup can put it back exactly.
    pub fn save(&self, sys: &dyn Sys) -> Option<Saved> {
        Some(match self {
            Part::Reg(RegOp { key, name, .. }) | Part::Token { key, name, .. } => Saved::reg(sys, key, name)?,
            Part::Service { name, .. } => {
                Saved::Service { name: name.clone(), start: sys.dword(&service_key(name), "Start")? }
            }
            Part::Task { path } => Saved::Task { path: path.clone(), enabled: task_enabled(sys, path)? },
            Part::Bcd { entry, element, .. } => {
                let entry = entry.clone()?;
                let value = bcd_read(sys, &entry, element);
                Saved::Bcd { entry, element: element.clone(), value }
            }
            Part::MemoryCompression => Saved::MemoryCompression { on: compression_on(sys) },
            Part::Hibernate => Saved::Hibernate { on: hibernation_on(sys) },
            Part::Device { instance, .. } => {
                Saved::Device { instance: instance.clone(), enabled: device_enabled(sys, instance) }
            }
            Part::GameBar => {
                if !sys.key_exists(&app_packages()) {
                    return None;
                }
                Saved::GameBar { installed: game_bar_installed(sys) }
            }
            Part::Discord { path } => Saved::Discord {
                path: path.clone(),
                gpu: discord_json(sys, path).ok()?.get(DISCORD_FIELD).and_then(|v| v.as_bool()).unwrap_or(true),
            },
            Part::Already(_) => return None,
        })
    }
}

/// One remembered setting inside a backup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Saved {
    /// `key_existed` says whether to remove the key again if nothing is left in it.
    Reg {
        key: Key,
        name: String,
        data: Option<Data>,
        key_existed: bool,
    },
    Service {
        name: String,
        start: u32,
    },
    Task {
        path: String,
        enabled: bool,
    },
    Bcd {
        entry: String,
        element: String,
        value: Option<String>,
    },
    MemoryCompression {
        on: bool,
    },
    Hibernate {
        on: bool,
    },
    Device {
        instance: String,
        enabled: bool,
    },
    GameBar {
        installed: bool,
    },
    Discord {
        path: String,
        gpu: bool,
    },
}

impl Saved {
    pub fn reg(sys: &dyn Sys, key: &Key, name: &str) -> Option<Saved> {
        let data = sys.get(key, name).ok()?;
        Some(Saved::Reg { key: key.clone(), name: name.into(), data, key_existed: sys.key_exists(key) })
    }

    /// Puts the setting back, skipping anything that's already right.
    pub fn restore(&self, sys: &dyn Sys) -> Res<()> {
        match self {
            Saved::Reg { key, name, data, key_existed } => {
                if sys.get(key, name)? != *data {
                    match data {
                        Some(d) => sys.set(key, name, d)?,
                        None => sys.delete(key, name)?,
                    }
                }
                if !key_existed {
                    sys.prune(key);
                }
                Ok(())
            }
            Saved::Service { name, start } => match sys.dword(&service_key(name), "Start") {
                Some(now) if now != *start => sys.set_service_start(name, *start),
                _ => Ok(()),
            },
            Saved::Task { path, enabled } => match task_enabled(sys, path) {
                Some(now) if now != *enabled => set_task(sys, path, *enabled),
                _ => Ok(()),
            },
            Saved::Bcd { entry, element, value } => {
                if bcd_read(sys, entry, element) == *value {
                    return Ok(());
                }
                bcd_write(sys, Some(entry), element, value.as_deref())
            }
            Saved::MemoryCompression { on } => {
                if compression_on(sys) == *on {
                    Ok(())
                } else {
                    set_compression(sys, *on)
                }
            }
            Saved::Hibernate { on } => {
                if hibernation_on(sys) == *on {
                    Ok(())
                } else {
                    set_hibernation(sys, *on)
                }
            }
            Saved::Device { instance, enabled } => {
                if device_enabled(sys, instance) == *enabled {
                    Ok(())
                } else {
                    set_device(sys, instance, *enabled)
                }
            }
            Saved::GameBar { installed } => {
                if game_bar_installed(sys) == *installed {
                    Ok(())
                } else {
                    set_game_bar(sys, *installed)
                }
            }
            Saved::Discord { path, gpu } => {
                let now = discord_json(sys, path)?.get(DISCORD_FIELD).and_then(|v| v.as_bool()).unwrap_or(true);
                if now == *gpu { Ok(()) } else { set_discord(sys, path, *gpu) }
            }
        }
    }
}

/// Adds up the parts: all on, all off, or somewhere in between.
pub fn detect(parts: &[Part], sys: &dyn Sys) -> State {
    let lines: Vec<Line> = parts.iter().map(|p| p.look(sys)).collect();
    let count = |s: Now| lines.iter().filter(|l| l.state == s).count();
    let (on, off, unknown) = (count(Now::On), count(Now::Off), count(Now::Unknown));
    let status = if on + off > 0 {
        match (on, off) {
            (_, 0) => Status::On,
            (0, _) => Status::Off,
            _ => Status::Partial { on, total: on + off },
        }
    } else if let Some(why) = parts.iter().find_map(|p| if let Part::Already(w) = p { Some(w.clone()) } else { None }) {
        Status::Already(why)
    } else if unknown > 0 {
        Status::Unknown("Windows wouldn't say what this is set to.".into())
    } else {
        Status::Blocked("Nothing on this PC uses it.".into())
    };
    State { status, lines }
}

/// Turns a tweak on or off, then checks that Windows kept it. Problems come back as readable lines.
pub fn change(t: &Tweak, sys: &dyn Sys, hw: &Hardware, on: bool) -> Vec<String> {
    change_parts(t, sys, hw, on, |_| true)
}

/// Turns on (or off) only the settings in a tweak that `pick` says yes to, by the name in the details.
pub fn change_parts(t: &Tweak, sys: &dyn Sys, hw: &Hardware, on: bool, pick: impl Fn(&str) -> bool) -> Vec<String> {
    let picked = |p: &Part| pick(&p.look(sys).what);
    let list: Vec<Part> = parts(t, sys, hw).into_iter().filter(picked).collect();
    let mut problems = Vec::new();
    for p in &list {
        if let Err(e) = p.change(sys, on) {
            problems.push(e);
        }
    }
    if !on {
        // Only tidy up keys that Windows doesn't have by itself.
        for p in &list {
            match p {
                Part::Reg(op) if op.off.is_none() && (t.prune || op.quiet) => sys.prune(&op.key),
                Part::Token { key, .. } => sys.prune(key),
                _ => {}
            }
        }
    }
    if t.builtin == Some(Builtin::MouseRefresh)
        && let Err(e) = sys.refresh_mouse()
    {
        problems.push(e);
    }
    if t.reg.iter().any(|r| r.key.path.contains("Themes\\Personalize")) {
        sys.announce("ImmersiveColorSet");
    }
    if problems.is_empty() {
        let want = if on { Now::On } else { Now::Off };
        let stuck: Vec<String> = parts(t, sys, hw)
            .iter()
            .map(|p| p.look(sys))
            .filter(|l| pick(&l.what))
            .filter(|l| matches!(l.state, Now::On | Now::Off) && l.state != want)
            // Undoing something that's missing by default and "on when missing" can't look off.
            .filter(|l| on || l.off != l.now)
            .map(|l| l.what)
            .collect();
        if !stuck.is_empty() {
            problems.push(format!("Windows didn't keep this change: {}", stuck.join(", ")));
        }
    }
    problems.dedup();
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_lists_change_one_entry_and_keep_the_rest() {
        let old = "VRROptimizeEnable=0;SwapEffectUpgradeEnable=0;";
        let new = token_set(old, "SwapEffectUpgradeEnable", Some("1"));
        assert_eq!(token_get(&new, "swapeffectupgradeenable").as_deref(), Some("1"));
        assert_eq!(token_get(&new, "VRROptimizeEnable").as_deref(), Some("0"));
        assert_eq!(token_set(&new, "SwapEffectUpgradeEnable", None), "VRROptimizeEnable=0;");
        assert_eq!(token_set("SwapEffectUpgradeEnable=1;", "SwapEffectUpgradeEnable", None), "");
    }
}
