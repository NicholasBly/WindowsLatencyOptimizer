//! Everything the app does to a PC goes through the [`Sys`] trait. The real one talks to Windows;
//! the fake one keeps a pretend PC in memory for the tests and `--demo`.

use crate::hw::Hardware;
use crate::reg::{Data, Key};

pub mod fake;
#[cfg(windows)]
pub mod windows;

pub type Res<T> = Result<T, String>;

#[derive(Clone, Debug, Default)]
pub struct Output {
    pub code: i32,
    pub text: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

pub trait Sys: Send + Sync {
    /// Looks the PC over: graphics card, CPU, network adapters, Windows version and so on.
    fn scan(&self) -> Hardware;

    fn get(&self, key: &Key, name: &str) -> Res<Option<Data>>;
    fn set(&self, key: &Key, name: &str, data: &Data) -> Res<()>;
    /// Deleting something that isn't there counts as success.
    fn delete(&self, key: &Key, name: &str) -> Res<()>;
    fn key_exists(&self, key: &Key) -> bool;
    fn subkeys(&self, key: &Key) -> Vec<String>;
    fn values(&self, key: &Key) -> Vec<(String, Data)>;
    /// Deletes the key if it has no values and no subkeys. Does nothing otherwise.
    fn delete_empty_key(&self, key: &Key) -> Res<()>;

    /// Runs a program from System32 (or a full path) with no window and waits for it.
    fn run(&self, program: &str, args: &[&str]) -> Res<Output>;
    /// Starts something the user will see: a web page, a Settings page, a program. Pages open as the
    /// normal user, not as administrator.
    fn open(&self, target: &str, args: &str) -> Res<()>;
    /// Runs a command in a new PowerShell window that stays open, so the user can watch it.
    fn terminal(&self, command: &str) -> Res<()>;
    /// Starts the window that replaces this program with `new` as soon as it's closed, then opens it again.
    fn swap_program(&self, new: &str, sha256: &str) -> Res<()>;
    /// Asks the user for a file. `save_as` is a suggested name when saving, `None` when opening.
    fn pick_file(&self, title: &str, extension: &str, save_as: Option<&str>) -> Option<String>;

    fn set_service_start(&self, name: &str, start: u32) -> Res<()>;
    /// Whether a program with this file name is open.
    fn is_running(&self, exe: &str) -> bool;
    /// Asks Windows to use the current mouse settings without signing out.
    fn refresh_mouse(&self) -> Res<()>;
    /// Tells running programs that a setting changed.
    fn announce(&self, area: &str);

    fn read_file(&self, path: &str) -> Res<Vec<u8>>;
    /// Replaces a file without ever leaving a half-written one behind.
    fn write_file(&self, path: &str, bytes: &[u8]) -> Res<()>;
    fn file_exists(&self, path: &str) -> bool;
    fn remove_file(&self, path: &str) -> Res<()>;
    /// Names of the files and folders inside a folder.
    fn list_dir(&self, path: &str) -> Vec<String>;
    /// Expands things like `%APPDATA%\discord`.
    fn expand(&self, path: &str) -> String;

    /// The app's own folder, which only administrators can change.
    fn data_dir(&self) -> Res<String>;
    /// Where the running program is.
    fn own_path(&self) -> String;

    /// The Windows timer as `(coarsest, finest, current)`, in units of 100 nanoseconds.
    fn timer(&self) -> Res<(u32, u32, u32)>;
    /// Asks for this timer resolution, then times `Sleep(1)` over and over. Returns milliseconds.
    fn time_sleep(&self, resolution: u32, samples: u32) -> Res<Vec<f64>>;
    /// Tells the background copy that holds the timer to quit.
    fn stop_timer_helper(&self);

    /// The NVIDIA driver's settings, or an error saying why they can't be reached.
    fn nvidia(&self) -> Res<Box<dyn crate::nvidia::Drs>>;

    /// Local time as `(year, month, day, hour, minute, second)`.
    fn now(&self) -> (u16, u16, u16, u16, u16, u16);

    // Built on top of the calls above.

    fn dword(&self, key: &Key, name: &str) -> Option<u32> {
        self.get(key, name).ok().flatten().and_then(|d| d.as_dword())
    }

    fn text(&self, key: &Key, name: &str) -> Option<String> {
        self.get(key, name).ok().flatten().and_then(|d| d.as_text().map(str::to_string))
    }

    /// Deletes a key that ended up empty, then its parents while they're empty too.
    fn prune(&self, key: &Key) {
        let mut at = Some(key.clone());
        // Never goes near the top of the registry, like SOFTWARE or SOFTWARE\Microsoft.
        while let Some(k) = at.filter(|k| k.path.matches('\\').count() >= 2) {
            let empty = || self.values(&k).is_empty() && self.subkeys(&k).is_empty();
            if self.key_exists(&k) && !(empty() && self.delete_empty_key(&k).is_ok()) {
                return;
            }
            at = k.parent();
        }
    }

    /// Runs a program and turns a bad exit code into a readable error.
    fn run_ok(&self, program: &str, args: &[&str]) -> Res<String> {
        let out = self.run(program, args)?;
        if out.ok() {
            return Ok(out.text);
        }
        let reason = out.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
        Err(if reason.is_empty() {
            format!("{program} stopped with code {}", out.code)
        } else {
            format!("{program}: {reason}")
        })
    }

    /// Runs one PowerShell command. The script is passed as text, so callers must never put
    /// anything in it that came from a file or the web.
    fn powershell(&self, script: &str) -> Res<String> {
        let script = format!("$ProgressPreference='SilentlyContinue';$ErrorActionPreference='Stop';{script}");
        self.run_ok(
            r"WindowsPowerShell\v1.0\powershell.exe",
            &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script],
        )
    }
}
