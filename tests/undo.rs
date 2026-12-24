//! Proves the promise on the box: every tweak can be undone, and undo means the Windows default.

use latency_optimizer::backup::{self, Kind};
use latency_optimizer::catalog::{Catalog, Form};
use latency_optimizer::driver::{self, Job, Stage};
use latency_optimizer::engine::{self, Status};
use latency_optimizer::hw::Hardware;
use latency_optimizer::power::{self, Pick};
use latency_optimizer::reg::{Data, Key};
use latency_optimizer::settings::Settings;
use latency_optimizer::sys::Sys;
use latency_optimizer::sys::fake::{Fake, LASSO_FILE, amd, desktop, laptop};
use latency_optimizer::{games, hosts, lasso, priority, tasks, timer};

fn pcs() -> Vec<(&'static str, Hardware)> {
    let mut old = desktop();
    old.gpus[0].name = "NVIDIA GeForce GTX 1070".into();
    old.build = 22631;
    let amd = Hardware { hpet: vec![], ..amd() };
    vec![("desktop", desktop()), ("laptop", laptop()), ("older card", old), ("AMD card", amd)]
}

fn status(cat: &Catalog, id: &str, sys: &Fake, hw: &Hardware) -> Status {
    engine::detect(&engine::parts(cat.tweak(id).unwrap(), sys, hw), sys).status
}

#[test]
fn every_tweak_turns_on_and_back_to_the_windows_default() {
    let cat = Catalog::built_in();
    for (pc, hw) in pcs() {
        for t in &cat.tweaks {
            let sys = Fake::new(&cat, hw.clone());
            let before = sys.world();
            let start = status(&cat, &t.id, &sys, &hw);
            if !start.can_change() {
                continue;
            }
            assert_eq!(start == Status::On, t.default_on, "{pc}: {} starts as {start:?}", t.id);

            // Away from the default and back.
            let problems = engine::change(t, &sys, &hw, !t.default_on);
            assert!(problems.is_empty(), "{pc}: {}: {problems:?}", t.id);
            let moved = status(&cat, &t.id, &sys, &hw);
            assert_eq!(moved.is_on(), !t.default_on, "{pc}: {} is {moved:?}", t.id);
            assert_ne!(sys.world(), before, "{pc}: {} changed nothing", t.id);

            let problems = engine::change(t, &sys, &hw, t.default_on);
            assert!(problems.is_empty(), "{pc}: {}: {problems:?}", t.id);
            assert_eq!(status(&cat, &t.id, &sys, &hw), start, "{pc}: {}", t.id);
            assert_same(&sys, &before, &format!("{pc}: {}", t.id));
        }
    }
}

/// Compares worlds and names the first difference, because printing a whole PC helps nobody.
fn assert_same(sys: &Fake, before: &latency_optimizer::sys::fake::World, what: &str) {
    let after = sys.world();
    for (key, value) in &after.reg {
        assert_eq!(before.reg.get(key), Some(value), "{what} left something behind in {key}");
    }
    for key in before.reg.keys() {
        assert!(after.reg.contains_key(key), "{what} removed {key}");
    }
    assert_eq!(after.files.keys().collect::<Vec<_>>(), before.files.keys().collect::<Vec<_>>(), "{what}: files");
    for (path, (_, bytes)) in &after.files {
        let old = &before.files[path].1;
        // Discord's file may be laid out differently, as long as it says the same thing.
        let same = bytes == old
            || matches!(
                (serde_json::from_slice::<serde_json::Value>(bytes), serde_json::from_slice::<serde_json::Value>(old)),
                (Ok(a), Ok(b)) if a == b
            );
        assert!(same, "{what} left {path} different");
    }
    assert!(after.nvidia == before.nvidia, "{what}: NVIDIA settings differ");
}

#[test]
fn everything_on_then_everything_off_is_a_clean_pc() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let before = sys.world();
    for t in &cat.tweaks {
        assert!(engine::change(t, &sys, &hw, !t.default_on).is_empty(), "{}", t.id);
    }
    for t in &cat.tweaks {
        assert!(engine::change(t, &sys, &hw, t.default_on).is_empty(), "{}", t.id);
    }
    assert_same(&sys, &before, "undo everything");
}

#[test]
fn half_applied_tweaks_say_so() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let key = Key::cu(r"Control Panel\Mouse");
    sys.set(&key, "MouseSpeed", &Data::Sz("0".into())).unwrap();
    assert_eq!(status(&cat, "mouse-accel", &sys, &hw), Status::Partial { on: 1, total: 3 });
    // Finishing it works from there.
    assert!(engine::change(cat.tweak("mouse-accel").unwrap(), &sys, &hw, true).is_empty());
    assert_eq!(status(&cat, "mouse-accel", &sys, &hw), Status::On);
}

#[test]
fn settings_made_by_hand_in_other_ways_still_count() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    // The written guide uses 4 for CSRSS, the .reg file uses 3.
    let t = cat.tweak("csrss-priority").unwrap();
    assert!(engine::change(t, &sys, &hw, true).is_empty());
    sys.set(&t.reg[0].key, "CpuPriorityClass", &Data::Dword(4)).unwrap();
    assert_eq!(status(&cat, "csrss-priority", &sys, &hw), Status::On);
}

#[test]
fn a_blocked_change_is_reported_in_plain_words() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let t = cat.tweak("fast-startup").unwrap();
    sys.lock_key(&t.reg[0].key);
    let problems = engine::change(t, &sys, &hw, true);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("access denied"), "{problems:?}");
    assert_eq!(status(&cat, "fast-startup", &sys, &hw), Status::Off, "the switch shows what's really there");
}

#[test]
fn discord_has_to_be_closed_first() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    sys.pretend_running("Discord.exe");
    let problems = engine::change(cat.tweak("discord-gpu").unwrap(), &sys, &hw, true);
    assert!(problems[0].contains("Quit Discord"), "{problems:?}");
}

#[test]
fn a_missing_hpet_is_already_fine() {
    let cat = Catalog::built_in();
    let mut hw = desktop();
    hw.hpet.clear();
    let sys = Fake::new(&cat, hw.clone());
    assert!(matches!(status(&cat, "hpet-off", &sys, &hw), Status::Already(_)));
    // Unless Windows was told to use the clock anyway.
    sys.run("bcdedit.exe", &["/set", "{current}", "useplatformclock", "yes"]).unwrap();
    assert_eq!(status(&cat, "hpet-off", &sys, &hw), Status::Off);
    assert!(engine::change(cat.tweak("hpet-off").unwrap(), &sys, &hw, true).is_empty());
    assert!(matches!(status(&cat, "hpet-off", &sys, &hw), Status::Already(_)));
}

#[test]
fn undo_never_turns_on_something_the_pc_did_not_have() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let integrity = Key::lm(r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity");
    let power = Key::lm(r"SYSTEM\CurrentControlSet\Control\Power");
    sys.delete(&integrity, "Enabled").unwrap();
    sys.delete(&power, "HibernateEnabled").unwrap();
    for id in ["core-isolation", "hibernate"] {
        assert!(matches!(status(&cat, id, &sys, &hw), Status::Already(_)), "{id}");
        assert!(engine::change(cat.tweak(id).unwrap(), &sys, &hw, false).is_empty(), "{id}");
    }
    assert_eq!(sys.get(&integrity, "Enabled").unwrap(), None);
    assert_eq!(sys.get(&power, "HibernateEnabled").unwrap(), None);
}

#[test]
fn network_buffers_stay_within_what_the_adapter_allows() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    assert!(engine::change(cat.tweak("nic-buffers").unwrap(), &sys, &hw, true).is_empty());
    let class = hw.nics[0].class_key.clone().unwrap();
    // The guide says 4096, but this adapter stops at 2048.
    assert_eq!(sys.text(&class, "*TransmitBuffers").as_deref(), Some("2048"));
}

#[test]
fn a_backup_puts_everything_back() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    // Start from a PC that's already partly tweaked, so this isn't just "reset to default".
    for id in ["mouse-accel", "hags", "tdr-off", "hibernate", "nvidia-telemetry"] {
        assert!(engine::change(cat.tweak(id).unwrap(), &sys, &hw, true).is_empty());
    }
    priority::write(&sys, 0x2A).unwrap();
    games::add(&sys, "cs2.exe", true).unwrap();
    let mut drs = sys.nvidia().unwrap();
    cat.nvidia[0].change(&mut *drs, true).unwrap();
    drs.save().unwrap();
    let before = sys.world();

    let made = backup::quick(&sys, &cat, &hw, Kind::Quick, "test").unwrap();
    for t in &cat.tweaks {
        engine::change(t, &sys, &hw, !t.default_on);
    }
    for g in &cat.hosts {
        hosts::set(&sys, g, true).unwrap();
    }
    priority::write(&sys, 0x16).unwrap();
    power::choose(&sys, Pick::Tweaked).unwrap();
    games::add(&sys, "other.exe", true).unwrap();
    games::remove(&sys, "cs2.exe").unwrap();
    timer::keep(&sys, Some(5070), false).unwrap();
    let mut drs = sys.nvidia().unwrap();
    for t in &cat.nvidia {
        t.change(&mut *drs, true).unwrap();
    }
    drs.save().unwrap();

    let problems = backup::restore(&sys, &hw, &made.folder).unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    let after = sys.world();
    let scheme = |w: &latency_optimizer::sys::fake::World| {
        w.reg.keys().filter(|k| !k.contains("powerschemes")).cloned().collect::<Vec<_>>()
    };
    assert_eq!(scheme(&after), scheme(&before));
    for (key, value) in before.reg.iter() {
        assert_eq!(after.reg.get(key), Some(value), "{key}");
    }
    assert!(after.nvidia == before.nvidia);
    assert_eq!(hosts::read(&sys), String::from_utf8_lossy(&before.files[&hosts::path(&sys).to_lowercase()].1));
    assert_eq!(games::list(&sys).len(), 1);
    assert_eq!(timer::kept(&sys), None);
    assert_eq!(power::active(&sys).unwrap().guid, power::BALANCED);
}

#[test]
fn backup_folders_hold_files_that_work_without_the_app() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let made = backup::full(&sys, &cat, &hw, |_, _| {}).unwrap();
    let files = sys.list_dir(&made.folder);
    for f in [
        "restore-registry.reg",
        "hosts.txt",
        "nvidia-profile.nip",
        "full-HKEY_LOCAL_MACHINE.reg",
        "full-HKEY_USERS.reg",
    ] {
        assert!(files.iter().any(|x| x == f), "{f} is missing from {files:?}");
    }
    let reg =
        latency_optimizer::reg::decode_text(&sys.read_file(&format!(r"{}\restore-registry.reg", made.folder)).unwrap());
    let (entries, skipped) = latency_optimizer::reg::read_reg_file(&reg);
    assert!(skipped.is_empty());
    // Values Windows doesn't have by default are listed as deletions.
    assert!(entries.iter().any(|e| e.name == "TdrLevel" && e.data.is_none()));
    assert!(entries.iter().any(|e| e.name == "SystemResponsiveness" && e.data == Some(Data::Dword(20))));

    assert_eq!(backup::list(&sys).len(), 1);
    backup::remove(&sys, &made.folder).unwrap();
    assert!(backup::list(&sys).is_empty());
    assert!(backup::remove(&sys, r"C:\Windows").is_err());
    assert!(backup::remove(&sys, r"C:\ProgramData\LatencyOptimizer\Backups\..\..\x").is_err());
}

#[test]
fn old_automatic_backups_get_cleaned_up_but_not_yours() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    backup::quick(&sys, &cat, &hw, Kind::Quick, "mine").unwrap();
    for _ in 0..13 {
        backup::quick(&sys, &cat, &hw, Kind::Auto, "auto").unwrap();
    }
    backup::trim_auto(&sys);
    let left = backup::list(&sys);
    assert_eq!(left.iter().filter(|b| b.kind == Kind::Auto).count(), 10);
    assert_eq!(left.last().unwrap().note, "mine");
}

#[test]
fn power_plans_switch_and_clean_up() {
    let cat = Catalog::built_in();
    for (hw, pick) in [(desktop(), Pick::Tweaked), (laptop(), Pick::PluggedIn)] {
        let sys = Fake::new(&cat, hw);
        let before = sys.world();
        power::choose(&sys, pick).unwrap();
        assert_eq!(power::picked(&power::active(&sys).unwrap()), Some(pick));
        power::choose(&sys, Pick::Balanced).unwrap();
        assert_same(&sys, &before, "power plan");
    }
}

#[test]
fn the_timer_task_is_made_and_removed() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    let scores = timer::find(&sys, |_, _| {}).unwrap();
    let best = timer::best(&scores).unwrap();
    assert_eq!(best.resolution, 5070, "the pretend PC is best at 0.507 ms");
    timer::keep(&sys, Some(best.resolution), false).unwrap();
    assert_eq!(timer::kept(&sys), Some(5070));
    // The task has to start a copy that normal programs can't replace.
    let task = sys.read_file(&sys.expand(&format!(r"%SystemRoot%\System32\Tasks{}", tasks::TIMER))).unwrap();
    assert!(
        latency_optimizer::reg::decode_text(&task).contains(r"C:\Program Files\LatencyOptimizer\LatencyOptimizer.exe")
    );
    timer::keep(&sys, None, false).unwrap();
    assert_eq!(timer::kept(&sys), None);
}

#[test]
fn the_safe_mode_trip_only_ever_happens_once() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let before = sys.world();
    let mut job = Job { ddu: driver::find_ddu(&sys), ..Job::default() };
    assert!(job.ddu.as_ref().unwrap().ends_with(r"DDU v18.1.6.4\Display Driver Uninstaller.exe"));

    driver::prepare_safe_mode(&sys, &mut job, false).unwrap();
    assert_eq!(job.stage, Stage::GoingToSafeMode);
    let ran = sys.ran();
    let boot: Vec<&String> = ran.iter().filter(|r| r.starts_with("bcdedit")).collect();
    // Safe Mode goes on the copy, never on the normal entry, and only for the next start.
    assert!(boot.iter().any(|r| r.contains("/bootsequence")));
    assert!(!boot.iter().any(|r| r.contains("{current} safeboot") || r.contains("/default")), "{boot:?}");

    // The task scheduler is off in Safe Mode, so the way back has to be ready before.
    assert!(tasks::exists(&sys, tasks::RESUME));

    // In Safe Mode.
    let run_once = Key::lm(r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce");
    assert!(sys.text(&run_once, "*LatencyOptimizer").unwrap().ends_with("--safe-mode"));
    sys.delete(&run_once, "*LatencyOptimizer").unwrap();
    driver::catch_up(&sys, &mut job, true);
    assert_eq!(job.stage, Stage::GoingToSafeMode, "nothing changes while still in Safe Mode");
    driver::start_ddu(&sys, &mut job, hw.main_gpu().unwrap().vendor, false).unwrap();
    assert!(sys.opened()[0].contains("-CleanNvidia -Restart"));

    // Back in normal Windows.
    driver::catch_up(&sys, &mut job, false);
    assert_eq!(job.stage, Stage::Install);
    assert_eq!(job.boot_entry, None);
    assert!(!tasks::exists(&sys, tasks::RESUME));
    let _ = sys.remove_file(&tasks::installed_path(&sys));
    let _ = sys.delete_empty_key(&run_once);
    assert_same(&sys, &before, "the Safe Mode trip");
}

#[test]
fn leaving_safe_mode_without_running_ddu_starts_over() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    let mut job = Job::default();
    driver::prepare_safe_mode(&sys, &mut job, false).unwrap();
    // Opened again before the restart: still waiting.
    driver::catch_up(&sys, &mut job, false);
    assert_eq!(job.stage, Stage::GoingToSafeMode);
    // Been there, didn't clean, came back.
    sys.delete(&Key::lm(r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce"), "*LatencyOptimizer").unwrap();
    driver::catch_up(&sys, &mut job, false);
    assert_eq!((job.stage, job.boot_entry.clone()), (Stage::GetReady, None));
    assert!(!tasks::exists(&sys, tasks::RESUME));
}

#[test]
fn getting_stuck_before_safe_mode_changes_nothing() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    let run_once = Key::lm(r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce");
    sys.lock_key(&run_once);
    let mut job = Job::default();
    assert!(driver::prepare_safe_mode(&sys, &mut job, false).is_err());
    assert!(!tasks::exists(&sys, tasks::RESUME));
    assert_eq!(job.stage, Stage::GetReady);
    assert_eq!(job.boot_entry, None);
    assert!(!sys.ran().iter().any(|r| r.contains("/bootsequence")), "the PC would have gone to Safe Mode anyway");
}

#[test]
fn settings_survive_a_restart() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    let mut s = Settings { form: Some(Form::Laptop), wanted_priority: Some(0x16), ..Settings::default() };
    s.wanted.insert("hags".into());
    s.driver.stage = Stage::Install;
    s.save(&sys).unwrap();
    assert_eq!(Settings::load(&sys), s);
    sys.write_file(r"C:\ProgramData\LatencyOptimizer\settings.json", b"{broken").unwrap();
    assert_eq!(Settings::load(&sys), Settings::default());
}

#[test]
fn a_hosts_file_that_cannot_be_read_is_left_alone() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    let before = sys.world();
    sys.lock_file(&hosts::path(&sys));
    assert!(hosts::set(&sys, &cat.hosts[0], true).is_err());
    assert!(sys.world() == before, "the user's own entries would be gone");
}

#[test]
fn telemetry_that_was_never_installed_counts_as_off() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    let see = |sys: &Fake| status(&cat, "nvidia-telemetry", sys, &sys.scan());
    assert_eq!(see(&sys), Status::Off);
    sys.without_telemetry();
    assert!(matches!(see(&sys), Status::Already(_)), "{:?}", see(&sys));

    // Opt-outs from the old .bat file can still be undone.
    let telemetry = cat.tweak("nvidia-telemetry").unwrap();
    let r = &telemetry.reg[0];
    sys.set(&r.key, &r.name, &r.on).unwrap();
    assert!(!matches!(see(&sys), Status::Already(_)));
}

#[test]
fn process_lasso_is_edited_with_care() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    assert!(lasso::find(&sys).is_none());
    sys.with_process_lasso();
    let old = sys.read_file(LASSO_FILE).unwrap();
    assert_eq!(lasso::find(&sys).unwrap().file, LASSO_FILE);

    // A backup remembers it.
    let hw = desktop();
    let saved = backup::quick(&sys, &cat, &hw, Kind::Quick, "test").unwrap();
    lasso::set(&sys, 5070).unwrap();
    assert_eq!(lasso::find(&sys).unwrap().resolution, 5070);
    let copies = sys.list_dir(r"C:\ProgramData\LatencyOptimizer\Process Lasso");
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert!(backup::restore(&sys, &hw, &saved.folder).unwrap().is_empty());
    assert_eq!(sys.read_file(LASSO_FILE).unwrap(), old, "back to the exact same file");

    // Its open window would save over the change.
    sys.pretend_running("ProcessLasso.exe");
    assert!(lasso::set(&sys, 5070).is_err());
    assert_eq!(sys.read_file(LASSO_FILE).unwrap(), old);
}

#[test]
fn process_lasso_with_its_settings_somewhere_else() {
    let cat = Catalog::built_in();
    let sys = Fake::new(&cat, desktop());
    sys.with_process_lasso();
    let service = r#""C:\PL\ProcessGovernor.exe" /ConfigFolder="D:\My Settings" /LogFolder=x"#;
    let key = Key::lm(r"SYSTEM\CurrentControlSet\Services\ProcessGovernor");
    sys.set(&key, "ImagePath", &Data::Sz(service.into())).unwrap();
    sys.write_file(r"D:\My Settings\prolasso.ini", b"[Performance]\r\nsettimerresolutionatstartup = 5000\r\n").unwrap();
    let found = lasso::find(&sys).unwrap();
    assert_eq!((found.file.as_str(), found.resolution), (r"D:\My Settings\prolasso.ini", 5000));

    // Settings left behind by an uninstall don't count.
    sys.delete(&key, "ImagePath").unwrap();
    assert!(lasso::find(&sys).is_none());
}

#[test]
fn tools_are_found_on_a_desktop_that_was_moved_to_another_drive() {
    let sys = Fake::new(&Catalog::built_in(), desktop());
    assert_eq!(driver::find_nvcleanstall(&sys), None);
    let folders = Key::cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders");
    sys.set(&folders, "Desktop", &Data::ExpandSz(r"D:\Users\Gamer\Desktop".into())).unwrap();
    sys.write_file(r"D:\Users\Gamer\Desktop\NVCleanstall_1.19.0.exe", b"MZ").unwrap();
    let ddu = r"D:\Users\Gamer\Desktop\Drivers\Display Driver Uninstaller.exe";
    sys.write_file(ddu, b"MZ").unwrap();
    let found = driver::check(&sys, &Job::default());
    assert_eq!(found.nvcleanstall.as_deref(), Some(r"D:\Users\Gamer\Desktop\NVCleanstall_1.19.0.exe"));
    assert_eq!(found.ddu.as_deref(), Some(ddu));
    assert!(!driver::looks_like_nvcleanstall(r"C:\NVCleanstall\setup.exe"));
}

#[test]
fn windows_only_stays_out_of_the_driver_install_for_as_long_as_needed() {
    let cat = Catalog::built_in();
    let hw = desktop();
    let sys = Fake::new(&cat, hw.clone());
    let before = sys.world();
    let mut job = Job::default();

    // Cancelled before the restart: everything the app did for the trip gets taken back.
    sys.pretend_bitlocker();
    driver::hold_windows_back(&sys, &cat, &hw, &mut job).unwrap();
    assert!(status(&cat, driver::HOLD, &sys, &hw).is_on());
    driver::prepare_safe_mode(&sys, &mut job, true).unwrap();
    assert!(job.paused_bitlocker);
    driver::call_off(&sys, &mut job);
    assert!(sys.ran().iter().any(|c| c == "manage-bde.exe -protectors -enable C:"), "{:?}", sys.ran());
    assert!(!status(&cat, driver::HOLD, &sys, &hw).is_on());
    let _ = sys.remove_file(&tasks::installed_path(&sys));
    let _ = sys.delete_empty_key(&Key::lm(r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce"));
    assert_same(&sys, &before, "cancelling");

    // Someone who already had it on keeps it on.
    engine::change(cat.tweak(driver::HOLD).unwrap(), &sys, &hw, true);
    driver::hold_windows_back(&sys, &cat, &hw, &mut job).unwrap();
    driver::let_windows_look(&sys, &mut job).unwrap();
    assert!(status(&cat, driver::HOLD, &sys, &hw).is_on());
}

#[test]
fn a_card_windows_does_not_know_still_gets_nvcleanstall() {
    use latency_optimizer::hw::Vendor;
    assert!(driver::source(Vendor::Nvidia).is_nvcleanstall());
    assert!(driver::source(Vendor::Other).is_nvcleanstall());
    assert!(!driver::source(Vendor::Amd).is_nvcleanstall());
    assert!(!driver::source(Vendor::Intel).is_nvcleanstall());
}
