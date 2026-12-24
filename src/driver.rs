//! The clean driver install: DDU in Safe Mode, then NVCleanstall. The app does the restarts and the
//! waiting, and picks up where it left off each time.

use crate::catalog::{Catalog, Form};
use crate::engine::{self, Saved};
use crate::hw::{Hardware, Vendor};
use crate::reg::{Data, Key};
use crate::sys::{Res, Sys};
use crate::tasks::{self, When};
use serde::{Deserialize, Serialize};

/// Whether the driver Windows is using came with NVIDIA's telemetry file. NVCleanstall can leave it out.
pub fn telemetry_file(sys: &dyn Sys) -> Option<bool> {
    let driver = sys.text(&crate::engine::service_key("nvlddmkm"), "ImagePath")?;
    let at = driver.to_lowercase().find(r"\driverstore\")?;
    let folder = sys.expand(&format!(r"%SystemRoot%\System32{}", driver.get(at..)?.rsplit_once('\\')?.0));
    let files = sys.list_dir(&folder);
    let telemetry = |f: &String| f.to_lowercase().starts_with("nvtelemetry") && f.to_lowercase().ends_with(".dll");
    (!files.is_empty()).then(|| files.iter().any(telemetry))
}

pub const DDU_PAGE: &str = "https://www.wagnardsoft.com/display-driver-uninstaller-ddu";
const DDU_EXE: &str = "Display Driver Uninstaller.exe";
const RUN_ONCE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce";
/// The star makes Windows run it in Safe Mode too.
const RUN_ONCE_NAME: &str = "*LatencyOptimizer";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    #[default]
    GetReady,
    /// Waiting for the restart into Safe Mode.
    GoingToSafeMode,
    /// DDU has been started. The next normal startup continues from here.
    Cleaning,
    Install,
    Finish,
}

/// Saved between restarts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub stage: Stage,
    pub ddu: Option<String>,
    pub nvcleanstall: Option<String>,
    /// How Windows' own driver downloads were set before the app stopped them for the install.
    pub held: Vec<Saved>,
    /// BitLocker was paused for the trip, so it has to go back on if the trip gets cancelled.
    pub paused_bitlocker: bool,
    /// The one-time Safe Mode entry in the boot menu.
    pub boot_entry: Option<String>,
    /// Checked-off lines of the install checklist.
    pub done: Vec<String>,
}

/// The Desktop and Downloads folders. Windows lets people move these to another drive, so it gets asked
/// where they are.
fn personal_folders(sys: &dyn Sys) -> Vec<String> {
    let moved = Key::cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders");
    let mut list: Vec<String> = Vec::new();
    // The long one is Downloads.
    let asked = ["Desktop", "{374DE290-123F-4565-9164-39C4925E467B}"].iter().filter_map(|n| sys.text(&moved, n));
    let usual =
        [r"%USERPROFILE%\Desktop", r"%USERPROFILE%\Downloads", r"%USERPROFILE%\OneDrive\Desktop", r"%PUBLIC%\Desktop"];
    for path in asked.chain(usual.map(String::from)) {
        let path = sys.expand(&path);
        if !list.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
            list.push(path);
        }
    }
    list
}

/// Looks for a program where people usually put it. Folders named after it are searched two deep, any
/// other folder on the Desktop or in Downloads one deep.
fn find_program(sys: &dyn Sys, is_it: fn(&str) -> bool, folder_names: &[&str], extra: &[&str]) -> Option<String> {
    let extra = extra.iter().map(|r| sys.expand(r));
    personal_folders(sys).into_iter().chain(extra).find_map(|r| search(sys, &r, is_it, folder_names, 2))
}

fn search(sys: &dyn Sys, folder: &str, is_it: fn(&str) -> bool, names: &[&str], depth: u32) -> Option<String> {
    let entries = sys.list_dir(folder);
    if let Some(name) = entries.iter().find(|e| is_it(e)) {
        return Some(format!(r"{folder}\{name}"));
    }
    if depth == 0 {
        return None;
    }
    let named = |e: &String| names.iter().any(|n| e.to_uppercase().contains(n));
    let (first, rest): (Vec<_>, Vec<_>) = entries.iter().partition(|e| named(e));
    let deeper = |e: &String, depth| search(sys, &format!(r"{folder}\{e}"), is_it, names, depth);
    first.into_iter().find_map(|e| deeper(e, depth - 1)).or_else(|| {
        // Files have an ending, so this skips asking Windows what's "inside" each one.
        let folders = rest.into_iter().filter(|_| depth == 2).filter(|e| !has_ending(e));
        folders.into_iter().find_map(|e| deeper(e, 0))
    })
}

fn has_ending(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| matches!(e.len(), 2..=4) && e.chars().any(|c| c.is_ascii_alphabetic()))
}

pub fn find_ddu(sys: &dyn Sys) -> Option<String> {
    let extra = [
        r"%SystemDrive%\DDU",
        r"%ProgramFiles%\Display Driver Uninstaller",
        r"%ProgramFiles(x86)%\Display Driver Uninstaller",
    ];
    find_program(sys, looks_like_ddu, &["DDU", "DISPLAY DRIVER"], &extra)
}

pub fn find_nvcleanstall(sys: &dyn Sys) -> Option<String> {
    let extra = [r"%ProgramFiles%\NVCleanstall", r"%ProgramFiles(x86)%\NVCleanstall"];
    find_program(sys, looks_like_nvcleanstall, &["NVCLEANSTALL"], &extra)
}

/// Things worth knowing before the restart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    pub ddu: Option<String>,
    pub nvcleanstall: Option<String>,
    /// Windows wants to finish an update first. Doing that in Safe Mode can go wrong.
    pub update_pending: bool,
    /// BitLocker is protecting the Windows drive right now.
    pub bitlocker: bool,
}

/// The program inside the download, not the download itself, which only unpacks it.
pub fn looks_like_ddu(path: &str) -> bool {
    path.rsplit('\\').next().is_some_and(|name| name.eq_ignore_ascii_case(DDU_EXE))
}

/// It's one file with the version in its name, like `NVCleanstall_1.19.0.exe`.
pub fn looks_like_nvcleanstall(path: &str) -> bool {
    let name = path.rsplit('\\').next().unwrap_or("").to_lowercase();
    name.starts_with("nvcleanstall") && name.ends_with(".exe")
}

pub fn check(sys: &dyn Sys, job: &Job) -> Check {
    let pending = [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
    ];
    let drive = sys.expand("%SystemDrive%");
    Check {
        // One that was picked by hand comes first.
        ddu: job.ddu.clone().filter(|p| sys.file_exists(p)).or_else(|| find_ddu(sys)),
        nvcleanstall: job.nvcleanstall.clone().filter(|p| sys.file_exists(p)).or_else(|| find_nvcleanstall(sys)),
        update_pending: pending.iter().any(|k| sys.key_exists(&Key::lm(k))),
        // With this option the exit code says whether the drive is protected, in any language.
        bitlocker: sys.run("manage-bde.exe", &["-status", &drive, "-protectionaserrorlevel"]).is_ok_and(|o| o.ok()),
    }
}

fn bcdedit(sys: &dyn Sys, args: &[&str]) -> Res<String> {
    sys.run_ok("bcdedit.exe", args)
}

fn guid_in(text: &str) -> Option<String> {
    let start = text.find('{')?;
    let guid = text.get(start..start + 38)?;
    guid.ends_with('}').then(|| guid.to_string())
}

/// Sets up one Safe Mode start and nothing more: the normal Windows entry isn't touched, so even if
/// everything goes wrong, the next restart is a normal one.
pub fn prepare_safe_mode(sys: &dyn Sys, job: &mut Job, bitlocker: bool) -> Res<()> {
    let program = tasks::install_copy(sys)?;
    let copied = bcdedit(sys, &["/copy", "{current}", "/d", "Safe Mode once (Latency Optimizer)"])?;
    let entry = guid_in(&copied).ok_or("Windows didn't say where it put the Safe Mode entry.")?;
    job.boot_entry = Some(entry.clone());

    let mut paused = false;
    let mut steps = || -> Res<()> {
        bcdedit(sys, &["/set", &entry, "safeboot", "minimal"])?;
        // Keep it out of the boot menu.
        let _ = sys.run("bcdedit.exe", &["/displayorder", &entry, "/remove"]);
        if bitlocker {
            // Otherwise the drive asks for its recovery key. It turns itself back on after 2 restarts.
            let drive = sys.expand("%SystemDrive%");
            sys.run_ok("manage-bde.exe", &["-protectors", "-disable", &drive, "-RebootCount", "2"])?;
            paused = true;
        }
        sys.set(&Key::lm(RUN_ONCE), RUN_ONCE_NAME, &Data::Sz(format!("\"{program}\" --safe-mode")))?;
        // Brings the app back once DDU is done. It has to be made now, because Windows' task scheduler
        // doesn't run in Safe Mode. That's also why it won't start there by accident.
        tasks::create(sys, tasks::RESUME, "--resume", When::SignIn)?;
        bcdedit(sys, &["/bootsequence", &entry]).map(drop)
    };
    let result = steps();
    job.paused_bitlocker = paused;
    if let Err(e) = result {
        call_off(sys, job);
        return Err(e);
    }
    job.stage = Stage::GoingToSafeMode;
    Ok(())
}

/// Removes the Safe Mode entry, the "start me in Safe Mode" note and the task that reopens the app.
pub fn cancel_leftovers(sys: &dyn Sys, job: &mut Job) {
    let _ = tasks::remove(sys, tasks::RESUME);
    if let Some(entry) = job.boot_entry.take() {
        let _ = sys.run("bcdedit.exe", &["/delete", &entry, "/f"]);
    }
    let _ = sys.delete(&Key::lm(RUN_ONCE), RUN_ONCE_NAME);
}

/// For when the trip doesn't happen after all: also turns BitLocker back on and lets Windows look for
/// drivers again, if the app was the one that stopped those.
pub fn call_off(sys: &dyn Sys, job: &mut Job) {
    cancel_leftovers(sys, job);
    if std::mem::take(&mut job.paused_bitlocker) {
        let _ = sys.run("manage-bde.exe", &["-protectors", "-enable", &sys.expand("%SystemDrive%")]);
    }
    let _ = let_windows_look(sys, job);
}

/// The tweak that keeps Windows from installing drivers by itself. DDU sets the first half of it too.
pub const HOLD: &str = "wu-drivers";

/// Stops Windows from grabbing its own driver before the new one is in, and remembers how it was.
pub fn hold_windows_back(sys: &dyn Sys, cat: &Catalog, hw: &Hardware, job: &mut Job) -> Res<()> {
    let Some(t) = cat.tweak(HOLD) else { return Ok(()) };
    let parts = engine::parts(t, sys, hw);
    if engine::detect(&parts, sys).status.is_on() {
        return Ok(());
    }
    if job.held.is_empty() {
        job.held = parts.iter().filter_map(|p| p.save(sys)).collect();
    }
    engine::change(t, sys, hw, true).into_iter().next().map_or(Ok(()), Err)
}

/// Puts Windows' driver downloads back to how they were before [`hold_windows_back`].
pub fn let_windows_look(sys: &dyn Sys, job: &mut Job) -> Res<()> {
    for s in std::mem::take(&mut job.held) {
        s.restore(sys)?;
    }
    Ok(())
}

/// DDU's command line for "clean and restart".
pub fn ddu_args(vendor: Vendor) -> Res<&'static str> {
    match vendor {
        Vendor::Nvidia => Ok("-Silent -NoSafeModeMsg -NoRestorePoint -PreventWinUpdate -CleanNvidia -Restart"),
        Vendor::Amd => Ok("-Silent -NoSafeModeMsg -NoRestorePoint -PreventWinUpdate -CleanAmd -Restart"),
        Vendor::Intel => Ok("-Silent -NoSafeModeMsg -NoRestorePoint -PreventWinUpdate -CleanIntel -Restart"),
        Vendor::Other => Err("The app can't tell which driver to clean. Open DDU yourself and pick it there.".into()),
    }
}

/// Starts DDU in Safe Mode. It restarts the PC when it's done.
pub fn start_ddu(sys: &dyn Sys, job: &mut Job, vendor: Vendor, by_hand: bool) -> Res<()> {
    let ddu = job.ddu.clone().or_else(|| find_ddu(sys)).ok_or("DDU isn't where it was. Open it yourself.")?;
    let args = if by_hand { "" } else { ddu_args(vendor)? };
    sys.open(&ddu, args)?;
    job.stage = Stage::Cleaning;
    Ok(())
}

/// Called at every start. Tidies up after the Safe Mode trip and moves on to the next step.
pub fn catch_up(sys: &dyn Sys, job: &mut Job, safe_mode: bool) {
    if safe_mode {
        return;
    }
    let next = match job.stage {
        Stage::Cleaning => Stage::Install,
        // Been to Safe Mode without running DDU. Windows deletes the note as it starts the app there.
        Stage::GoingToSafeMode if sys.get(&Key::lm(RUN_ONCE), RUN_ONCE_NAME).ok().flatten().is_none() => {
            Stage::GetReady
        }
        // Still waiting for the restart, or nothing going on.
        _ => return,
    };
    if next == Stage::GetReady {
        call_off(sys, job);
    } else {
        // BitLocker comes back by itself after the second restart, and Windows stays held back until the
        // new driver is in.
        job.paused_bitlocker = false;
        cancel_leftovers(sys, job);
    }
    job.stage = next;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tick {
    pub id: &'static str,
    pub text: &'static str,
    pub hint: &'static str,
}

/// Where a new driver comes from, by who made the card.
pub struct Source {
    pub button: &'static str,
    pub page: &'static str,
    /// Why to get it before the restart.
    pub why: &'static str,
}

impl Source {
    /// Also when Windows doesn't know the card, because right after DDU it may not.
    pub fn is_nvcleanstall(&self) -> bool {
        self.button.contains("NVCleanstall")
    }
}

pub fn source(card: Vendor) -> Source {
    match card {
        Vendor::Amd => Source {
            button: "Get AMD's driver",
            page: "https://www.amd.com/en/support",
            why: "Pick your card on AMD's page and save the installer to your Desktop now, so it's there when you're back in normal Windows.",
        },
        Vendor::Intel => Source {
            button: "Get Intel's assistant",
            page: "https://www.intel.com/content/www/us/en/support/detect.html",
            why: "Save Intel's Driver & Support Assistant to your Desktop now, so it's there when you're back in normal Windows. It finds the \
                  driver itself.",
        },
        _ => Source {
            button: "Get NVCleanstall",
            page: "https://www.techpowerup.com/nvcleanstall/",
            why: "Save it to your Desktop now, so it's there when you're back in normal Windows. It downloads the driver itself.",
        },
    }
}

/// What to click while installing the driver, screen by screen. NVCleanstall's match the guide.
pub fn install_steps(form: Form, hw: &Hardware) -> Vec<(&'static str, Vec<Tick>)> {
    let tick = |id, text, hint| Tick { id, text, hint };
    match hw.card_maker() {
        Vendor::Amd => {
            return vec![(
                "AMD's installer",
                vec![
                    tick("amd-options", "Run it and open Additional Options", "Don't click Accept & Express Install."),
                    tick(
                        "amd-type",
                        "Set Software Type to Minimal",
                        "That leaves out recording and streaming. Driver Only is even smaller, but then there's no app to turn on Anti-Lag in.",
                    ),
                    tick("amd-install", "Click Accept & Install", "The screen may go black for a few seconds."),
                ],
            )];
        }
        Vendor::Intel => {
            return vec![(
                "Intel's assistant",
                vec![
                    tick("intel-run", "Install it and open it", "It shows its list of updates in your web browser."),
                    tick("intel-install", "Install the graphics driver", "The screen may go black for a few seconds."),
                    tick("intel-remove", "Uninstall the assistant", "Otherwise it keeps running in the background."),
                ],
            )];
        }
        _ => {}
    }
    let mut components = vec![match form {
        Form::Desktop => tick("driver", "Display Driver", "The only one you need on a desktop."),
        Form::Laptop => tick("optimus", "Display Driver and Optimus", "Laptops need Optimus to switch between GPUs."),
    }];
    components.push(tick("usbc", "USB-C Driver", "Only if your monitor is plugged into the GPU's USB-C port."));
    let msi = if hw.nvidia().is_some_and(|g| g.series().is_rtx()) {
        "Leave it ticked even if it's already on, then set Interrupt Priority to High."
    } else {
        "Then set Interrupt Priority to High."
    };
    vec![
        ("First screen", vec![tick("best", "Install best driver for my hardware", "Then click Next.")]),
        ("Select components", components),
        (
            "Installation tweaks",
            vec![
                tick("telemetry", "Disable Installer Telemetry & Advertising", ""),
                tick(
                    "unattended",
                    "Unattended Express Installation",
                    "Also tick \"Allow automatic reboot, if needed\".",
                ),
                tick("ansel", "Disable Ansel", "NVIDIA's photo mode."),
                tick("expert", "Show Expert Tweaks", "This opens the rest of the list."),
                tick("driver-telemetry", "Disable Driver Telemetry", ""),
                tick(
                    "audio",
                    "Disable NVIDIA HD Audio device sleep timer",
                    "Stops the short silence when sound starts.",
                ),
                tick("msi", "Enable Message Signaled Interrupts", msi),
                tick("hdcp", "Disable HDCP", "Skip this if you watch Netflix or Blu-rays on this PC."),
                tick("eac", "Use method compatible with Easy-Anti-Cheat", "Needed for Fortnite and other EAC games."),
            ],
        ),
        (
            "Last screen",
            vec![tick("install", "Click Next, then Install", "The screen may go black for a few seconds.")],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::Gpu;

    #[test]
    fn the_new_entry_is_read_out_of_any_language() {
        let text = "Der Eintrag wurde erfolgreich in {0f2b6c11-1111-2222-3333-444455556666} kopiert.";
        assert_eq!(guid_in(text).as_deref(), Some("{0f2b6c11-1111-2222-3333-444455556666}"));
        assert_eq!(guid_in("nothing here"), None);
    }

    #[test]
    fn the_download_is_not_mistaken_for_the_program() {
        assert!(looks_like_ddu(r"D:\Tools\DDU v18.1.6.4\Display Driver Uninstaller.exe"));
        assert!(!looks_like_ddu(r"C:\Users\Me\Downloads\DDU v18.1.6.4.exe"));
    }

    #[test]
    fn every_card_gets_its_own_driver_and_steps() {
        let pc = |vendor| Hardware { gpus: vec![Gpu { vendor, ..Gpu::default() }], ..Hardware::default() };
        for (vendor, site, first) in [
            (Vendor::Nvidia, "https://www.techpowerup.com/", "best"),
            (Vendor::Amd, "https://www.amd.com/", "amd-options"),
            (Vendor::Intel, "https://www.intel.com/", "intel-run"),
            // Right after DDU, Windows may not know what the card is.
            (Vendor::Other, "https://www.techpowerup.com/", "best"),
        ] {
            assert!(source(vendor).page.starts_with(site));
            assert_eq!(install_steps(Form::Desktop, &pc(vendor))[0].1[0].id, first);
        }
    }
}
