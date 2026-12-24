//! A pretend Windows 11 PC that lives in memory. The tests use it to prove that every tweak can be
//! undone, and `--demo` uses it so the app can be tried without changing anything.

use super::{Output, Res, Sys};
use crate::catalog::{Builtin, Catalog};
use crate::engine::service_key;
use crate::hw::{GPU_CLASS, Gpu, Hardware, Monitor, NIC_CLASS, Nic, Series, Vendor};
use crate::nvidia::{Drs, Setting, Value};
use crate::reg::{Data, Key, REG_DWORD};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

const BOOT: &str = "{b1f1c0de-0000-4000-8000-00000000c0de}";
/// Where a driver for the pretend card lives.
const NV_DRIVER: &str = r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_0123456789abcdef";
pub const LASSO_FILE: &str = r"C:\ProgramData\ProcessLasso\config\prolasso.ini";
const NEW_BOOT: &str = "{b1f1c0de-0000-4000-8000-0000000005af}";

type Values = BTreeMap<String, (String, Data)>;

/// Everything that can change on the pretend PC. Two of these being equal means nothing changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    /// Folded key path → the path as written, and its values.
    pub reg: BTreeMap<String, (Key, Values)>,
    pub files: BTreeMap<String, (String, Vec<u8>)>,
    pub nvidia: BTreeMap<u32, Setting>,
}

#[derive(Default)]
struct Extra {
    /// Every program the app started, for tests that check how something was done.
    ran: Vec<String>,
    opened: Vec<String>,
    running: BTreeSet<String>,
    /// Keys that refuse changes, to test error messages.
    locked: BTreeSet<String>,
    /// Files that are there but can't be opened.
    unreadable: BTreeSet<String>,
    /// Commands that fail when they contain one of these.
    broken: Vec<String>,
    bitlocker: bool,
    /// The file that gets picked the next time a file window opens.
    pick: Option<String>,
    /// What the pretend internet has at an address.
    web: BTreeMap<String, Vec<u8>>,
    clock: u32,
}

#[derive(Clone)]
pub struct Fake {
    world: Arc<Mutex<World>>,
    extra: Arc<Mutex<Extra>>,
    hw: Hardware,
}

/// A desktop like the one the .nip file was made on.
pub fn desktop() -> Hardware {
    Hardware {
        gpus: vec![Gpu {
            name: "NVIDIA GeForce RTX 3080".into(),
            vendor: Vendor::Nvidia,
            instance: r"PCI\VEN_10DE&DEV_2206&SUBSYS_38811462&REV_A1\4&2283F625&0&0019".into(),
            class_key: Some(Key::lm(&format!(r"{GPU_CLASS}\0000"))),
            driver: "32.0.16.1714".into(),
            irq: Some(4_294_967_199),
        }],
        nics: vec![
            Nic {
                name: "Realtek Gaming 2.5GbE Family Controller".into(),
                class_key: Some(Key::lm(&format!(r"{NIC_CLASS}\0001"))),
                wifi: false,
            },
            Nic {
                name: "Wi-Fi 6E adapter".into(),
                class_key: Some(Key::lm(&format!(r"{NIC_CLASS}\0002"))),
                wifi: true,
            },
        ],
        monitors: vec![
            Monitor { name: "320 Hz OLED".into(), width: 2560, height: 1440, hz: 320, max_hz: 320 },
            Monitor { name: "360 Hz IPS".into(), width: 1920, height: 1080, hz: 240, max_hz: 360 },
        ],
        cpu: "AMD Ryzen 7 7800X3D".into(),
        cores: 8,
        threads: 16,
        ram_gb: 32,
        board: "ASRock X670E Steel Legend".into(),
        windows: "Windows 11 Pro 25H2".into(),
        build: 26200,
        revision: 7462,
        scale: 100,
        secure_boot: Some(true),
        hpet: vec![r"ACPI\PNP0103\2&DABA3FF&0".into()],
        boot_entry: Some(BOOT.into()),
        discord: vec![r"C:\Users\Player\AppData\Roaming\discord\settings.json".into()],
        ..Hardware::default()
    }
}

/// A gaming laptop with a newer card.
pub fn laptop() -> Hardware {
    let mut hw = desktop();
    hw.gpus[0].name = "NVIDIA GeForce RTX 4070 Laptop GPU".into();
    hw.gpus.push(Gpu {
        name: "AMD Radeon 780M Graphics".into(),
        vendor: Vendor::Amd,
        instance: r"PCI\VEN_1002&DEV_15BF&SUBSYS_00000000&REV_C1\4&11AA22BB&0&0041".into(),
        class_key: Some(Key::lm(&format!(r"{GPU_CLASS}\0001"))),
        driver: "32.0.21013.1000".into(),
        irq: None,
    });
    hw.monitors = vec![Monitor { name: "Built-in screen".into(), width: 2560, height: 1600, hz: 240, max_hz: 240 }];
    hw.laptop = true;
    hw.on_battery = true;
    hw.cpu = "AMD Ryzen 7 7840HS".into();
    hw.ram_gb = 16;
    hw.board = "ASUS G614JI".into();
    hw.scale = 150;
    hw
}

/// A desktop with an AMD card and a CPU with uneven cores.
pub fn amd() -> Hardware {
    let mut hw = desktop();
    hw.gpus[0].name = "AMD Radeon RX 7900 XTX".into();
    hw.gpus[0].vendor = Vendor::Amd;
    hw.gpus[0].instance = r"PCI\VEN_1002&DEV_744C&SUBSYS_0E3B1002&REV_C8\6&2A5C1D3F&0&00000019".into();
    hw.gpus[0].driver = "32.0.21030.2001".into();
    hw.cpu = "AMD Ryzen 9 7950X3D".into();
    hw.cores = 16;
    hw.threads = 32;
    hw
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Fake {
    /// A PC where every setting is at the Windows default.
    pub fn new(cat: &Catalog, hw: Hardware) -> Fake {
        let fake = Fake { world: Arc::default(), extra: Arc::default(), hw };
        fake.fill(cat);
        fake
    }

    fn fill(&self, cat: &Catalog) {
        let put = |key: &Key, name: &str, data: Data| self.set(key, name, &data).unwrap();
        for t in &cat.tweaks {
            for r in &t.reg {
                // Windows comes with these keys, unless the tweak says it cleans them up.
                if !t.prune {
                    let mut world = guard(&self.world);
                    world.reg.entry(r.key.folded()).or_insert_with(|| (r.key.clone(), Values::new()));
                }
                // For things Windows ships turned on, "on" is the default.
                let default = if t.default_on { Some(&r.on) } else { r.off.as_ref() };
                if let Some(d) = default {
                    put(&r.key, &r.name, d.clone());
                }
            }
            for s in &t.services {
                put(&service_key(&s.name), "Start", Data::Dword(s.off.number()));
            }
            for path in &t.tasks {
                self.put_task(path, true);
            }
        }
        put(&crate::priority::key(), crate::priority::NAME, Data::Dword(crate::priority::DEFAULT));
        put(&service_key("SysMain"), "Start", Data::Dword(2));

        let power = Key::lm(r"SYSTEM\CurrentControlSet\Control\Power");
        put(&power, "HibernateEnabled", Data::Dword(1));
        let schemes = power.join(r"User\PowerSchemes");
        put(&schemes, "ActivePowerScheme", Data::Sz(crate::power::BALANCED.into()));
        let balanced = r"@%SystemRoot%\system32\powrprof.dll,-15,Balanced";
        put(&schemes.join(crate::power::BALANCED), "FriendlyName", Data::ExpandSz(balanced.into()));

        for id in &self.hw.hpet {
            put(&Key::lm(&format!(r"SYSTEM\CurrentControlSet\Enum\{id}")), "ConfigFlags", Data::Dword(0));
        }
        for g in &self.hw.gpus {
            if let Some(class) = &g.class_key {
                put(class, "DriverDesc", Data::Sz(g.name.clone()));
            }
            let msi = g.interrupt_key().join("MessageSignaledInterruptProperties");
            // NVIDIA turned this on by default starting with the RTX 30 series.
            let old = g.vendor == Vendor::Nvidia && g.series() < Series::Rtx30;
            put(&msi, "MSISupported", Data::Dword(u32::from(!old)));
        }
        for n in self.hw.nics.iter().filter(|n| !n.wifi) {
            let Some(class) = &n.class_key else { continue };
            for (word, default, max) in [
                ("*EEE", "1", "1"),
                ("EnableGreenEthernet", "1", "1"),
                ("PowerSavingMode", "1", "1"),
                ("*ReceiveBuffers", "512", "2048"),
                ("*TransmitBuffers", "128", "2048"),
                ("*LsoV2IPv4", "1", "1"),
                ("*TCPChecksumOffloadIPv4", "3", "3"),
            ] {
                let info = class.join(&format!(r"Ndi\Params\{word}"));
                put(&info, "Default", Data::Sz(default.into()));
                put(&info, "Min", Data::Sz("0".into()));
                put(&info, "Max", Data::Sz(max.into()));
                put(class, word, Data::Sz(default.into()));
            }
        }
        if cat.tweaks.iter().any(|t| t.builtin == Some(Builtin::Hvci)) {
            let hvci = r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity";
            put(&Key::lm(hvci), "Enabled", Data::Dword(1));
        }
        put(&self.game_bar(), "PackageID", Data::Sz("Microsoft.XboxGamingOverlay".into()));
        let other = self.game_bar().parent().unwrap().join("Microsoft.WindowsNotepad_11.0.0.0_x64__8wekyb3d8bbwe");
        put(&other, "PackageID", Data::Sz("Microsoft.WindowsNotepad".into()));
        self.set_bcd(BOOT, "hypervisorlaunchtype", Some("auto"));

        if self.hw.nvidia().is_some() {
            let driver = NV_DRIVER.replace(r"C:\Windows", r"\SystemRoot");
            put(&service_key("nvlddmkm"), "ImagePath", Data::ExpandSz(format!(r"{driver}\nvlddmkm.sys")));
            for file in ["nvlddmkm.sys", "NvTelemetry64.dll"] {
                self.write_file(&format!(r"{NV_DRIVER}\{file}"), b"MZ").unwrap();
            }
        }
        for path in &self.hw.discord {
            self.write_file(path, br#"{"SKIP_HOST_UPDATE":true,"WINDOW_BOUNDS":{"x":10}}"#).unwrap();
        }
        self.write_file(
            &crate::hosts::path(self),
            b"# Copyright (c) Microsoft Corp.\r\n\r\n127.0.0.1       localhost\r\n",
        )
        .unwrap();
        self.write_file(&self.own_path(), b"MZ pretend program").unwrap();
        self.write_file(r"C:\Users\Player\Downloads\DDU v18.1.6.4\Display Driver Uninstaller.exe", b"MZ").unwrap();
    }

    fn game_bar(&self) -> Key {
        Key::cu(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\Microsoft.XboxGamingOverlay_7.325.0_x64__8wekyb3d8bbwe",
        )
    }

    fn put_task(&self, path: &str, enabled: bool) {
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-16\"?><Task><Triggers><TimeTrigger><Enabled>true</Enabled></TimeTrigger></Triggers>\
             <Settings><Enabled>{enabled}</Enabled></Settings></Task>"
        );
        self.write_file(&self.task_path(path), &crate::reg::reg_file_bytes(&text)).unwrap();
    }

    fn task_path(&self, name: &str) -> String {
        self.expand(&format!(r"%SystemRoot%\System32\Tasks{name}"))
    }

    fn set_bcd(&self, entry: &str, element: &str, value: Option<&str>) -> bool {
        let (id, bytes) = match (element, value) {
            ("hypervisorlaunchtype", v) => ("250000f0", vec![u8::from(v == Some("auto")), 0, 0, 0, 0, 0, 0, 0]),
            ("useplatformclock", v) => ("260000a2", vec![u8::from(v == Some("yes"))]),
            ("safeboot", _) => ("25000080", vec![0; 8]),
            _ => return false,
        };
        let key = Key::lm(&format!(r"BCD00000000\Objects\{entry}\Elements\{id}"));
        match value {
            Some(_) => self.set(&key, "Element", &Data::Binary(bytes)).is_ok(),
            None => {
                let there = self.get(&key, "Element").ok().flatten().is_some();
                let _ = self.delete(&key, "Element");
                let _ = self.delete_empty_key(&key);
                there
            }
        }
    }

    pub fn world(&self) -> World {
        guard(&self.world).clone()
    }

    pub fn ran(&self) -> Vec<String> {
        guard(&self.extra).ran.clone()
    }

    pub fn opened(&self) -> Vec<String> {
        guard(&self.extra).opened.clone()
    }

    /// Pretends a program is open.
    pub fn pretend_running(&self, exe: &str) {
        guard(&self.extra).running.insert(exe.to_lowercase());
    }

    /// Makes every change to a key fail.
    pub fn lock_key(&self, key: &Key) {
        guard(&self.extra).locked.insert(key.folded());
    }

    /// Makes a file impossible to read, like when another program has it locked.
    pub fn lock_file(&self, path: &str) {
        guard(&self.extra).unreadable.insert(path.to_lowercase());
    }

    /// Makes every command with this text in it fail, until it's called with an empty text.
    pub fn break_commands(&self, with: &str) {
        let mut extra = guard(&self.extra);
        extra.broken.clear();
        extra.broken.extend((!with.is_empty()).then(|| with.to_string()));
    }

    pub fn will_pick(&self, path: &str) {
        guard(&self.extra).pick = Some(path.into());
    }

    /// The same disk and registry, with other parts or another Windows version around them.
    pub fn from_world(hw: Hardware, world: World) -> Fake {
        Fake { world: Arc::new(Mutex::new(world)), extra: Arc::default(), hw }
    }

    /// Puts a release on the pretend GitHub. `served` is what really downloads.
    pub fn release(&self, tag: &str, file: &[u8], served: &[u8]) {
        let answer = crate::update::pretend_answer(tag, file);
        let page = format!("{}/releases/download/{tag}/LatencyOptimizer.exe", crate::app::REPO);
        guard(&self.extra).web =
            [(crate::update::LATEST.to_string(), answer.into_bytes()), (page, served.to_vec())].into();
    }

    pub fn pretend_bitlocker(&self) {
        guard(&self.extra).bitlocker = true;
    }

    /// The driver the way NVCleanstall installs it with telemetry off.
    pub fn without_telemetry(&self) {
        self.remove_file(&format!(r"{NV_DRIVER}\NvTelemetry64.dll")).unwrap();
        self.delete(&service_key("NvTelemetryContainer"), "Start").unwrap();
        let tasks = self.expand(r"%SystemRoot%\System32\Tasks");
        for name in self.list_dir(&tasks).iter().filter(|n| n.starts_with("NvTm")) {
            self.remove_file(&format!(r"{tasks}\{name}")).unwrap();
        }
    }

    /// Installs Process Lasso, with its settings where a normal setup puts them.
    pub fn with_process_lasso(&self) {
        let service =
            r#""C:\Program Files\Process Lasso\ProcessGovernor.exe" "/logfolder=C:\ProgramData\ProcessLasso\logs""#;
        self.set(&service_key("ProcessGovernor"), "ImagePath", &Data::ExpandSz(service.into())).unwrap();
        let ini =
            "[Performance]\r\nForcedMode=false\r\nSetTimerResolutionAtStartup=0\r\n[Logging]\r\nLogDisable=false\r\n";
        self.write_file(LASSO_FILE, &crate::reg::reg_file_bytes(ini)).unwrap();
    }

    fn check_lock(&self, key: &Key) -> Res<()> {
        if guard(&self.extra).locked.contains(&key.folded()) {
            return Err(format!("Couldn't write to {key}: Windows said no (access denied)"));
        }
        Ok(())
    }

    fn bcdedit(&self, args: &[&str]) -> Output {
        let real = |e: &str| if e == "{current}" { BOOT.to_string() } else { e.to_string() };
        let ok = match args {
            ["/set", entry, element, value] => self.set_bcd(&real(entry), element, Some(value)),
            ["/deletevalue", entry, element] => self.set_bcd(&real(entry), element, None),
            ["/copy", ..] => {
                return Output { code: 0, text: format!("The entry was successfully copied to {NEW_BOOT}.") };
            }
            ["/delete", entry, "/f"] => {
                self.set_bcd(entry, "safeboot", None);
                true
            }
            ["/displayorder" | "/bootsequence" | "/enum", ..] => true,
            _ => false,
        };
        if ok { Output::default() } else { Output { code: 1, text: "Element not found.".into() } }
    }

    fn schtasks(&self, args: &[&str]) -> Output {
        let bad = Output { code: 1, text: "ERROR: The system cannot find the file specified.".into() };
        match args {
            ["/change", "/tn", name, flag] => {
                if !self.file_exists(&self.task_path(name)) {
                    return bad;
                }
                self.put_task(name, *flag == "/enable");
            }
            ["/create", "/tn", name, "/xml", file, "/f"] => {
                let Ok(xml) = self.read_file(file) else { return bad };
                self.write_file(&self.task_path(name), &xml).unwrap();
            }
            ["/delete", "/tn", name, "/f"] => {
                let _ = self.remove_file(&self.task_path(name));
            }
            ["/run", ..] => {}
            _ => return bad,
        }
        Output::default()
    }

    fn powercfg(&self, args: &[&str]) -> Output {
        let schemes = Key::lm(r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes");
        let name =
            |guid: &str, name: &str| self.set(&schemes.join(guid), "FriendlyName", &Data::Sz(name.into())).is_ok();
        let ok = match args {
            ["/hibernate", v] => {
                let key = Key::lm(r"SYSTEM\CurrentControlSet\Control\Power");
                self.set(&key, "HibernateEnabled", &Data::Dword(u32::from(*v == "on"))).is_ok()
            }
            ["/setactive", guid] => {
                self.key_exists(&schemes.join(guid))
                    && self.set(&schemes, "ActivePowerScheme", &Data::Sz(guid.to_string())).is_ok()
            }
            ["/import", file, guid] => self.file_exists(file) && name(guid, "Bitsum Highest Performance"),
            ["/duplicatescheme", _, guid] => name(guid, "Balanced"),
            ["/changename", guid, n, _] => name(guid, n),
            ["/delete", guid] => {
                let key = schemes.join(guid);
                self.delete(&key, "FriendlyName").is_ok() && self.delete_empty_key(&key).is_ok()
            }
            ["/setacvalueindex", ..] => true,
            _ => false,
        };
        if ok { Output::default() } else { Output { code: 1, text: "Invalid Parameters".into() } }
    }

    fn pretend_powershell(&self, script: &str) -> Output {
        let superfetch = Key::lm(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Superfetch");
        if script.contains("Disable-MMAgent") {
            self.set(&superfetch, "AdminDisable", &Data::Dword(0x200)).unwrap();
        } else if script.contains("Enable-MMAgent") {
            self.delete(&superfetch, "AdminDisable").unwrap();
            let _ = self.delete_empty_key(&superfetch);
        } else if script.contains("Remove-AppxPackage") {
            self.delete(&self.game_bar(), "PackageID").unwrap();
            self.delete_empty_key(&self.game_bar()).unwrap();
        } else if script.contains("Add-AppxPackage") {
            self.set(&self.game_bar(), "PackageID", &Data::Sz("Microsoft.XboxGamingOverlay".into())).unwrap();
        } else if !script.contains("Checkpoint-Computer") {
            return Output { code: 1, text: "unknown script".into() };
        }
        Output::default()
    }
}

impl Sys for Fake {
    fn scan(&self) -> Hardware {
        Hardware { nvidia_telemetry: crate::driver::telemetry_file(self), ..self.hw.clone() }
    }

    fn get(&self, key: &Key, name: &str) -> Res<Option<Data>> {
        let world = guard(&self.world);
        Ok(world.reg.get(&key.folded()).and_then(|(_, v)| v.get(&name.to_lowercase())).map(|(_, d)| d.clone()))
    }

    fn set(&self, key: &Key, name: &str, data: &Data) -> Res<()> {
        self.check_lock(key)?;
        // The same trip through raw bytes the real registry makes.
        let (kind, bytes) = data.to_raw();
        assert!(kind != REG_DWORD || bytes.len() == 4);
        let data = Data::from_raw(kind, &bytes);
        let mut world = guard(&self.world);
        let (_, values) = world.reg.entry(key.folded()).or_insert_with(|| (key.clone(), Values::new()));
        values.insert(name.to_lowercase(), (name.to_string(), data));
        Ok(())
    }

    fn delete(&self, key: &Key, name: &str) -> Res<()> {
        if self.get(key, name)?.is_none() {
            return Ok(());
        }
        self.check_lock(key)?;
        if let Some((_, values)) = guard(&self.world).reg.get_mut(&key.folded()) {
            values.remove(&name.to_lowercase());
        }
        Ok(())
    }

    fn key_exists(&self, key: &Key) -> bool {
        let start = key.folded();
        guard(&self.world).reg.keys().any(|k| *k == start || k.starts_with(&format!("{start}\\")))
    }

    fn subkeys(&self, key: &Key) -> Vec<String> {
        let depth = key.path.len() + 1;
        let start = format!("{}\\", key.folded());
        let world = guard(&self.world);
        let names: BTreeSet<String> = world
            .reg
            .iter()
            .filter(|(folded, _)| folded.starts_with(&start))
            .filter_map(|(_, (k, _))| k.path.get(depth..)?.split('\\').next().map(str::to_string))
            .collect();
        names.into_iter().collect()
    }

    fn values(&self, key: &Key) -> Vec<(String, Data)> {
        guard(&self.world).reg.get(&key.folded()).map(|(_, v)| v.values().cloned().collect()).unwrap_or_default()
    }

    fn delete_empty_key(&self, key: &Key) -> Res<()> {
        if !self.subkeys(key).is_empty() {
            return Err("The key has subkeys".into());
        }
        guard(&self.world).reg.remove(&key.folded());
        Ok(())
    }

    fn run(&self, program: &str, args: &[&str]) -> Res<Output> {
        let line = format!("{program} {}", args.join(" "));
        let broken = guard(&self.extra).broken.iter().any(|b| line.contains(b));
        guard(&self.extra).ran.push(line);
        if broken {
            return Ok(Output { code: 1, text: "Something went wrong.".into() });
        }
        Ok(match program.rsplit('\\').next().unwrap_or(program) {
            "bcdedit.exe" => self.bcdedit(args),
            "schtasks.exe" => self.schtasks(args),
            "powercfg.exe" => self.powercfg(args),
            "powershell.exe" => self.pretend_powershell(args.last().unwrap_or(&"")),
            "pnputil.exe" => {
                let key = Key::lm(&format!(r"SYSTEM\CurrentControlSet\Enum\{}", args[1]));
                self.set(&key, "ConfigFlags", &Data::Dword(u32::from(args[0] == "/disable-device")))?;
                Output { code: 3010, text: String::new() }
            }
            "curl.exe" => {
                let (url, file) = (args[args.len() - 1], args[args.len() - 2]);
                let answer = guard(&self.extra).web.get(url).cloned();
                let Some(answer) = answer else { return Ok(Output { code: 22, text: String::new() }) };
                self.write_file(file, &answer)?;
                Output::default()
            }
            "reg.exe" => {
                self.write_file(args[2], b"Windows Registry Editor Version 5.00")?;
                Output::default()
            }
            "manage-bde.exe" if guard(&self.extra).bitlocker => Output::default(),
            "manage-bde.exe" => Output { code: -1, text: "ERROR: No key protectors found.".into() },
            _ => Output::default(),
        })
    }

    fn open(&self, target: &str, args: &str) -> Res<()> {
        guard(&self.extra).opened.push(format!("{target} {args}").trim().to_string());
        Ok(())
    }

    fn terminal(&self, command: &str) -> Res<()> {
        guard(&self.extra).opened.push(format!("terminal: {command}"));
        Ok(())
    }

    fn swap_program(&self, new: &str, sha256: &str) -> Res<()> {
        guard(&self.extra).opened.push(format!("swap: {new} {sha256}"));
        Ok(())
    }

    fn pick_file(&self, _: &str, extension: &str, save_as: Option<&str>) -> Option<String> {
        if let Some(path) = guard(&self.extra).pick.take() {
            return Some(path);
        }
        Some(format!(r"C:\Users\Player\Downloads\{}", save_as.map_or(format!("picked.{extension}"), str::to_string)))
    }

    fn set_service_start(&self, name: &str, start: u32) -> Res<()> {
        self.set(&service_key(name), "Start", &Data::Dword(start))
    }

    fn is_running(&self, exe: &str) -> bool {
        guard(&self.extra).running.contains(&exe.to_lowercase())
    }

    fn refresh_mouse(&self) -> Res<()> {
        Ok(())
    }

    fn announce(&self, _: &str) {}

    fn read_file(&self, path: &str) -> Res<Vec<u8>> {
        if guard(&self.extra).unreadable.contains(&path.to_lowercase()) {
            return Err(format!("Couldn't read {path}: another program is using it"));
        }
        guard(&self.world)
            .files
            .get(&path.to_lowercase())
            .map(|(_, b)| b.clone())
            .ok_or_else(|| format!("Couldn't read {path}: not found"))
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> Res<()> {
        guard(&self.world).files.insert(path.to_lowercase(), (path.to_string(), bytes.to_vec()));
        Ok(())
    }

    fn file_exists(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        guard(&self.world).files.keys().any(|f| *f == path || f.starts_with(&format!("{path}\\")))
    }

    fn remove_file(&self, path: &str) -> Res<()> {
        let path = path.to_lowercase();
        guard(&self.world).files.retain(|f, _| *f != path && !f.starts_with(&format!("{path}\\")));
        Ok(())
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        let start = format!("{}\\", path.to_lowercase());
        let world = guard(&self.world);
        let names: BTreeSet<String> = world
            .files
            .iter()
            .filter(|(folded, _)| folded.starts_with(&start))
            .filter_map(|(_, (real, _))| real.get(start.len()..)?.split('\\').next().map(str::to_string))
            .collect();
        names.into_iter().collect()
    }

    fn expand(&self, path: &str) -> String {
        [
            ("%SystemRoot%", r"C:\Windows"),
            ("%SystemDrive%", "C:"),
            ("%ProgramFiles(x86)%", r"C:\Program Files (x86)"),
            ("%ProgramFiles%", r"C:\Program Files"),
            ("%ProgramData%", r"C:\ProgramData"),
            ("%PUBLIC%", r"C:\Users\Public"),
            ("%USERPROFILE%", r"C:\Users\Player"),
            ("%APPDATA%", r"C:\Users\Player\AppData\Roaming"),
            ("%LOCALAPPDATA%", r"C:\Users\Player\AppData\Local"),
        ]
        .iter()
        .fold(path.to_string(), |p, (from, to)| p.replace(from, to))
    }

    fn data_dir(&self) -> Res<String> {
        Ok(r"C:\ProgramData\LatencyOptimizer".into())
    }

    fn own_path(&self) -> String {
        r"C:\Users\Player\Downloads\LatencyOptimizer.exe".into()
    }

    fn timer(&self) -> Res<(u32, u32, u32)> {
        Ok((156_250, 5_000, crate::timer::kept(self).unwrap_or(156_250)))
    }

    fn time_sleep(&self, resolution: u32, samples: u32) -> Res<Vec<f64>> {
        // Shaped like a real run: some values line up with the clock and some keep missing it.
        let step = resolution / 10 - 500;
        let miss = [4, 5, 5, 3, 4, 2, 1, 0, 1, 2, 3, 3, 4, 2, 3, 4, 5, 3, 4, 4, 5][step.min(20) as usize];
        let base = f64::from(resolution) / 5000.0;
        Ok((0..samples).map(|i| base + if i % 12 < miss { 0.48 } else { 0.004 * f64::from(i % 3) }).collect())
    }

    fn stop_timer_helper(&self) {}

    fn nvidia(&self) -> Res<Box<dyn Drs>> {
        if self.hw.nvidia().is_none() {
            return Err("The NVIDIA driver isn't installed.".into());
        }
        Ok(Box::new(FakeDrs { work: self.world().nvidia, fake: self.clone() }))
    }

    fn now(&self) -> (u16, u16, u16, u16, u16, u16) {
        // Moves on a second each time, so backups made in a row get different names.
        let mut extra = guard(&self.extra);
        extra.clock += 1;
        let s = extra.clock;
        (2026, 12, 23, 7 + (s / 3600) as u16, (s / 60 % 60) as u16, (s % 60) as u16)
    }
}

/// Like the real driver, changes only stick after `save`.
struct FakeDrs {
    fake: Fake,
    work: BTreeMap<u32, Setting>,
}

impl Drs for FakeDrs {
    fn get(&self, id: u32) -> Res<Option<Setting>> {
        Ok(self.work.get(&id).cloned())
    }

    fn set(&mut self, id: u32, value: &Value) -> Res<()> {
        self.work.insert(id, Setting { id, name: format!("Setting {id:#x}"), value: value.clone(), changed: true });
        Ok(())
    }

    fn reset(&mut self, id: u32) -> Res<()> {
        self.work.remove(&id);
        Ok(())
    }

    fn all(&self) -> Res<Vec<Setting>> {
        Ok(self.work.values().cloned().collect())
    }

    fn save(&mut self) -> Res<()> {
        guard(&self.fake.world).nvidia = self.work.clone();
        Ok(())
    }
}
