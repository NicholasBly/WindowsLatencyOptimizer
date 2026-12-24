#![cfg_attr(windows, windows_subsystem = "windows")]

use latency_optimizer::app::{self, Core, Event, Job, Level};
use latency_optimizer::backup::Kind;
use latency_optimizer::catalog::Catalog;
use latency_optimizer::sys::Sys;
use latency_optimizer::sys::fake::{self, Fake};
use latency_optimizer::ui::{App, logo_pixels};
use std::process::ExitCode;
use std::sync::Arc;

const TITLE: &str = "Latency Optimizer";

const HELP: &str = "\
Latency Optimizer

Start it without anything to open the window. For scripts, from an administrator terminal:

  --list                 every tweak's id, title and state
  --apply <ids>          turn tweaks on, like: --apply mouse-accel,hags
  --undo <ids>           put tweaks back to the Windows default. \"all\" does everything
  --backup               save a backup of everything the app can change
  --report [file]        a summary of this PC for bug reports
  --demo                 try the window on a pretend PC. Changes nothing
";

/// What to do, from the command line.
#[derive(Debug, PartialEq)]
enum Task {
    Window,
    Demo,
    /// Hold the timer, and whether to let go on battery.
    Hold(u32, bool),
    List,
    Apply(Vec<String>),
    Undo(Vec<String>),
    Backup,
    Report(Option<String>),
    Help,
}

fn read_args(args: &[String]) -> Result<Task, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let ids = |list: &str| list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    Ok(match words.as_slice() {
        // The last two only say how the window got opened. The page to show comes from saved progress.
        [] | ["--resume"] | ["--safe-mode"] => Task::Window,
        ["--demo"] => Task::Demo,
        ["--timer", value, rest @ ..] if matches!(rest, [] | ["--plugged-in"]) => {
            Task::Hold(value.parse().map_err(|_| format!("'{value}' isn't a timer value"))?, !rest.is_empty())
        }
        ["--list"] => Task::List,
        ["--apply", list] => Task::Apply(ids(list)),
        ["--undo", list] => Task::Undo(ids(list)),
        ["--backup"] => Task::Backup,
        ["--report"] => Task::Report(None),
        ["--report", file] => Task::Report(Some((*file).to_string())),
        ["--help" | "-h" | "/?"] => Task::Help,
        other => return Err(format!("Don't know what to do with: {}\n\n{HELP}", other.join(" "))),
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = match read_args(&args) {
        Ok(task) => task,
        Err(text) => return say(&text, false),
    };
    match task {
        Task::Help => say(HELP, true),
        Task::Demo => window(None),
        Task::Hold(value, only_plugged_in) => hold(value, only_plugged_in),
        Task::Window => match real() {
            Some(sys) => window(Some(sys)),
            // Not on Windows, so all there is to show is the pretend PC.
            None => window(None),
        },
        other => match real() {
            Some(sys) => script(sys, other),
            None => say("This only works on Windows. Try --demo.", false),
        },
    }
}

/// Runs jobs without a window and prints what happened.
fn script(sys: Arc<dyn Sys>, task: Task) -> ExitCode {
    let mut core = Core::new(sys, Arc::new(Catalog::built_in()));
    let unknown = |ids: &[String], core: &Core| ids.iter().find(|id| core.cat.tweak(id).is_none()).cloned();
    let job = match task {
        Task::Report(file) => {
            let text = app::report(&core);
            return match file {
                None => say(&text, true),
                Some(f) => match std::fs::write(&f, text) {
                    Ok(()) => say(&format!("Saved to {f}"), true),
                    Err(e) => say(&format!("Couldn't save {f}: {e}"), false),
                },
            };
        }
        Task::List => {
            let line = |t: &latency_optimizer::catalog::Tweak| {
                format!("{:<24} {:<60} {:?}\n", t.id, t.title, core.view.status(&t.id))
            };
            return say(&core.cat.tweaks.iter().map(line).collect::<String>(), true);
        }
        Task::Undo(ids) if ids == ["all"] => Job::UndoAll,
        Task::Apply(ids) | Task::Undo(ids) if unknown(&ids, &core).is_some() => {
            let id = unknown(&ids, &core).unwrap_or_default();
            return say(&format!("There's no tweak called '{id}'. Use --list to see them all."), false);
        }
        Task::Apply(ids) => Job::Set(ids.into_iter().map(|id| (id, true)).collect()),
        // For things Windows ships turned on, the default is "on".
        Task::Undo(ids) => Job::Set(
            ids.into_iter()
                .map(|id| {
                    let default = core.cat.tweak(&id).is_some_and(|t| t.default_on);
                    (id, default)
                })
                .collect(),
        ),
        Task::Backup => Job::Backup(Kind::Quick),
        _ => return ExitCode::SUCCESS,
    };
    let (mut good, mut lines) = (true, Vec::new());
    core.run(job, &mut |e| {
        if let Event::Toast(level, text) = e {
            good &= level != Level::Bad;
            lines.push(text);
        }
    });
    if lines.is_empty() {
        lines.push("Done.".into());
    }
    say(&lines.join("\n"), good)
}

fn window(sys: Option<Arc<dyn Sys>>) -> ExitCode {
    let demo = sys.is_none();
    if !demo && platform::already_open(TITLE) {
        return ExitCode::SUCCESS;
    }
    platform::catch_crashes();
    let cat = Arc::new(Catalog::built_in());
    let sys = sys.unwrap_or_else(|| Arc::new(Fake::new(&cat, fake::desktop())));
    let icon = logo_pixels().map(|(width, height, rgba)| Arc::new(egui::IconData { rgba, width, height }));
    let config = egui_software_backend::SoftwareBackendAppConfiguration::new()
        .title(Some(TITLE.into()))
        .inner_size(Some(egui::vec2(1180.0, 800.0)))
        .min_inner_size(Some(egui::vec2(860.0, 560.0)))
        .clamp_size_to_monitor_size(Some(true))
        .icon(icon);
    let result = egui_software_backend::run_app_with_software_backend(config, move |ctx| {
        let wake = ctx.clone();
        if !demo {
            let sys = sys.clone();
            std::thread::spawn(move || app::update_installed_copy(&*sys));
        }
        let (jobs, events) = app::start(sys.clone(), cat.clone(), !demo, move || wake.request_repaint());
        App::new(&ctx, cat.clone(), jobs, events, demo)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            platform::message(TITLE, &format!("The window couldn't open.\n\n{e}"));
            ExitCode::FAILURE
        }
    }
}

fn say(text: &str, good: bool) -> ExitCode {
    platform::print(text.trim_end());
    if good { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

#[cfg(windows)]
fn real() -> Option<Arc<dyn Sys>> {
    Some(Arc::new(latency_optimizer::sys::windows::Windows::new()))
}

#[cfg(not(windows))]
fn real() -> Option<Arc<dyn Sys>> {
    None
}

#[cfg(windows)]
fn hold(value: u32, only_plugged_in: bool) -> ExitCode {
    match latency_optimizer::sys::windows::hold_timer(value, only_plugged_in) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(not(windows))]
fn hold(_: u32, _: bool) -> ExitCode {
    say("This only works on Windows.", false)
}

#[cfg(windows)]
mod platform {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, MB_ICONWARNING, MB_OK, MessageBoxW, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows_sys::w;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Two windows changing the same settings would confuse each other, so this brings the first one
    /// to the front instead.
    pub fn already_open(title: &str) -> bool {
        // SAFETY: the names are null-terminated. The mutex is meant to live until the program ends.
        unsafe {
            CreateMutexW(null_mut(), 0, w!("Local\\LatencyOptimizerWindow"));
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return false;
            }
            let window = FindWindowW(null_mut(), wide(title).as_ptr());
            if !window.is_null() {
                if IsIconic(window) != 0 {
                    ShowWindow(window, SW_RESTORE);
                }
                SetForegroundWindow(window);
            }
            true
        }
    }

    pub fn message(title: &str, text: &str) {
        // SAFETY: both strings are null-terminated and outlive the call.
        unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), MB_OK | MB_ICONWARNING) };
    }

    /// Prints to the terminal the program was started from, if there is one.
    pub fn print(text: &str) {
        // SAFETY: plain call. It fails harmlessly when there's no terminal.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        println!("{text}");
    }

    /// A crash in the window would otherwise just make it disappear.
    pub fn catch_crashes() {
        let main = std::thread::current().id();
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let file = std::env::temp_dir().join("LatencyOptimizer-crash.txt");
            let _ = std::fs::write(&file, format!("Latency Optimizer {}\n{info}\n", env!("CARGO_PKG_VERSION")));
            // The background thread reports its own problems inside the window.
            if std::thread::current().id() == main {
                let text =
                    format!("Something went wrong and the app has to close.\n\nDetails are in\n{}", file.display());
                message(super::TITLE, &text);
            }
            before(info);
        }));
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn already_open(_: &str) -> bool {
        false
    }

    pub fn message(title: &str, text: &str) {
        eprintln!("{title}: {text}");
    }

    pub fn print(text: &str) {
        println!("{text}");
    }

    pub fn catch_crashes() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Task, String> {
        read_args(&args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn command_lines_are_understood() {
        assert_eq!(read(&[]), Ok(Task::Window));
        assert_eq!(read(&["--safe-mode"]), Ok(Task::Window));
        assert_eq!(read(&["--timer", "5070"]), Ok(Task::Hold(5070, false)));
        assert_eq!(read(&["--timer", "5070", "--plugged-in"]), Ok(Task::Hold(5070, true)));
        assert_eq!(read(&["--apply", "hags, mouse-accel"]), Ok(Task::Apply(vec!["hags".into(), "mouse-accel".into()])));
        assert!(read(&["--timer", "fast"]).is_err());
        assert!(read(&["--what"]).is_err());
    }
}
