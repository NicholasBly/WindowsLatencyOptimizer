//! Runs against real Windows. Everything here stays inside a test key of its own, except for the last
//! test, which only runs when it's asked for.
#![cfg(windows)]

use latency_optimizer::catalog::{Catalog, Tweak};
use latency_optimizer::engine::{self, Saved};
use latency_optimizer::reg::{Data, Key};
use latency_optimizer::sys::Sys;
use latency_optimizer::sys::windows::{Windows, swap_command};
use sha2::Digest;

/// A key that's gone again when the test ends, even if it fails.
struct Sandbox {
    sys: Windows,
    key: Key,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let s = Sandbox { sys: Windows::new(), key: Key::cu(&format!(r"Software\LatencyOptimizerTest-{name}")) };
        s.clear(&s.key);
        s
    }

    fn clear(&self, key: &Key) {
        for sub in self.sys.subkeys(key) {
            self.clear(&key.join(&sub));
        }
        for (name, _) in self.sys.values(key) {
            let _ = self.sys.delete(key, &name);
        }
        if self.sys.key_exists(key) {
            let _ = self.sys.delete_empty_key(key);
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.clear(&self.key);
    }
}

#[test]
fn every_kind_of_value_is_stored_and_read_back() {
    let s = Sandbox::new("values");
    for (name, data) in [
        ("dword", Data::Dword(0xFFFF_FFFF)),
        ("qword", Data::Qword(1 << 40)),
        ("text", Data::Sz("High".into())),
        ("empty text", Data::Sz(String::new())),
        ("path", Data::ExpandSz(r"%SystemRoot%\System32".into())),
        ("list", Data::MultiSz(vec!["one".into(), "two".into()])),
        ("binary", Data::Binary(vec![0, 1, 2, 255])),
        ("empty binary", Data::Binary(vec![])),
        ("long", Data::Binary(vec![7; 5000])),
        ("", Data::Sz("the default value".into())),
    ] {
        s.sys.set(&s.key, name, &data).unwrap();
        assert_eq!(s.sys.get(&s.key, name).unwrap(), Some(data), "{name}");
    }
    assert_eq!(s.sys.values(&s.key).len(), 10);
}

#[test]
fn missing_things_are_not_errors() {
    let s = Sandbox::new("missing");
    assert_eq!(s.sys.get(&s.key, "nothing").unwrap(), None);
    assert!(!s.sys.key_exists(&s.key));
    assert!(s.sys.subkeys(&s.key).is_empty());
    s.sys.delete(&s.key, "nothing").unwrap();
    assert!(!s.sys.key_exists(&s.key), "deleting nothing must not create the key");
}

#[test]
fn empty_keys_are_cleaned_up_and_full_ones_are_not() {
    let s = Sandbox::new("prune");
    let deep = s.key.join(r"a\b\c");
    s.sys.set(&deep, "x", &Data::Dword(1)).unwrap();
    s.sys.set(&s.key.join("a"), "keep", &Data::Dword(1)).unwrap();
    s.sys.prune(&deep);
    assert!(s.sys.key_exists(&deep), "it still has a value");
    s.sys.delete(&deep, "x").unwrap();
    s.sys.prune(&deep);
    assert!(!s.sys.key_exists(&s.key.join(r"a\b")));
    assert!(s.sys.key_exists(&s.key.join("a")), "this one still has a value");
}

#[test]
fn the_pc_can_be_looked_over() {
    let sys = Windows::new();
    let hw = sys.scan();
    assert!(hw.build > 10_000, "build {}", hw.build);
    assert!(hw.threads >= 1);
    assert!(hw.ram_gb >= 1);
    assert!(!hw.cpu.is_empty());
    let (coarsest, finest, now) = sys.timer().unwrap();
    assert!(finest <= now && now <= coarsest, "{finest} {now} {coarsest}");
    // Reading the state of every tweak must never fail outright.
    let cat = Catalog::built_in();
    for t in &cat.tweaks {
        engine::detect(&engine::parts(t, &sys, &hw), &sys);
    }
}

#[test]
fn programs_and_files_work() {
    let sys = Windows::new();
    let root = sys.expand("%SystemRoot%");
    assert!(root.to_lowercase().contains("windows"), "{root}");
    assert!(sys.file_exists(&format!(r"{root}\System32\kernel32.dll")));
    let out = sys.run("cmd.exe", &["/c", "echo hello& exit 3"]).unwrap();
    assert_eq!((out.code, out.text.trim()), (3, "hello"));
    assert!(sys.run("there-is-no-such-program.exe", &[]).is_err());

    let folder = std::env::temp_dir().join("latency-optimizer-test");
    let file = folder.join("deep").join("a.txt").to_string_lossy().into_owned();
    sys.write_file(&file, b"one").unwrap();
    sys.write_file(&file, b"two").unwrap();
    assert_eq!(sys.read_file(&file).unwrap(), b"two");
    assert_eq!(sys.list_dir(&folder.join("deep").to_string_lossy()), ["a.txt"]);
    sys.remove_file(&folder.to_string_lossy()).unwrap();
    assert!(!sys.file_exists(&file));
}

#[test]
fn waiting_can_be_timed() {
    let samples = Windows::new().time_sleep(5_000, 20).unwrap();
    assert_eq!(samples.len(), 20);
    assert!(samples.iter().all(|ms| *ms > 0.4 && *ms < 200.0), "{samples:?}");
}

#[test]
fn the_background_timer_copy_starts_and_stops() {
    let Ok(mut copy) =
        std::process::Command::new(env!("CARGO_BIN_EXE_LatencyOptimizer")).args(["--timer", "5070"]).spawn()
    else {
        // The app asks for administrator rights, which a normal terminal can't give it.
        return;
    };
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(copy.try_wait().unwrap().is_none(), "it should keep running");
    Windows::new().stop_timer_helper();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let ended = copy.try_wait().unwrap();
    let _ = copy.kill();
    assert!(ended.is_some_and(|code| code.success()), "it should have stopped by itself: {ended:?}");
}

/// Turns every tweak on and back off on the machine it runs on. The "Try on real Windows" workflow
/// does this on a throwaway GitHub machine. Don't run it on a PC you care about.
#[test]
fn every_tweak_on_this_machine() {
    if std::env::var("LATENCY_TEST_REAL_CHANGES").as_deref() != Ok("yes") {
        return;
    }
    let sys = Windows::new();
    let hw = sys.scan();
    let facts = hw.facts(hw.detected_form());
    let cat = Catalog::built_in();
    // Whether a key exists is allowed to change: an empty one left behind does nothing.
    let values = |t: &Tweak| -> Vec<Saved> {
        let mut list: Vec<Saved> = engine::parts(t, &sys, &hw).iter().filter_map(|p| p.save(&sys)).collect();
        for s in &mut list {
            if let Saved::Reg { key_existed, .. } = s {
                *key_existed = true;
            }
        }
        list
    };
    let mut different = Vec::new();
    for t in &cat.tweaks {
        let start = engine::detect(&engine::parts(t, &sys, &hw), &sys);
        if t.blocked(&facts).is_some() || !start.status.can_change() {
            println!("skipped  {}", t.id);
            continue;
        }
        let saved = values(t);
        let on = engine::change(t, &sys, &hw, !t.default_on);
        let off = engine::change(t, &sys, &hw, t.default_on);
        for s in &saved {
            if let Err(e) = s.restore(&sys) {
                println!("note     {}: {e}", t.id);
            }
        }
        // Not everything exists on every machine. A server has no hibernation, for example.
        for problem in on.iter().chain(&off) {
            println!("note     {}: {problem}", t.id);
        }
        if values(t) == saved {
            println!("ok       {}", t.id);
        } else {
            different.push(format!("{}\n  before {saved:?}\n  after  {:?}", t.id, values(t)));
        }
    }
    assert!(different.is_empty(), "these didn't go back:\n{}", different.join("\n"));
}

/// The window that swaps the program for a new version, with two harmless programs from Windows itself.
#[test]
fn an_update_replaces_the_program_or_leaves_it_alone() {
    let system = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
    let shell = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let works = std::process::Command::new(&shell).args(["-NoProfile", "-Command", "'it ' + 'works'"]).output();
    if !works.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("it works")) {
        println!("Skipped: there's no PowerShell here");
        return;
    }
    let (old, new) =
        (std::fs::read(system.join("whoami.exe")).unwrap(), std::fs::read(system.join("hostname.exe")).unwrap());
    let good: String = sha2::Sha256::digest(&new).iter().map(|b| format!("{b:02x}")).collect();
    for (hash, want) in [(good, &new), ("00".repeat(32), &old)] {
        let dir = std::env::temp_dir().join(format!("it's a [test] {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (app, next) = (dir.join("App.exe"), dir.join("new-version"));
        std::fs::write(&app, &old).unwrap();
        std::fs::write(&next, &new).unwrap();
        // Stands in for the app: a program that's still open for about a second.
        let ping = system.join("ping.exe");
        let mut open = std::process::Command::new(ping).args(["-n", "2", "127.0.0.1"]).spawn().unwrap();
        let out = swap_command(&app, &next, &hash, open.id()).output().unwrap();
        open.wait().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{said}");
        assert!(std::fs::read(&app).unwrap() == *want, "{said}");
        assert!(!dir.join("App.exe.old").exists());
        std::thread::sleep(std::time::Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
