//! What the app remembers between runs, and moving a setup to a fresh Windows.

use latency_optimizer::app::{Core, Event, Job};
use latency_optimizer::catalog::Catalog;
use latency_optimizer::engine::Status;
use latency_optimizer::hw::Hardware;
use latency_optimizer::nvidia::Value;
use latency_optimizer::power::Pick;
use latency_optimizer::reg::{Data, Key, decode_text, read_reg_file};
use latency_optimizer::setup::{self, Loaded};
use latency_optimizer::sys::Sys;
use latency_optimizer::sys::fake::{Fake, desktop, laptop};
use latency_optimizer::watch::What;
use latency_optimizer::{engine, games, hosts, priority};
use std::sync::Arc;

fn open(sys: &Fake) -> Core {
    Core::new(Arc::new(sys.clone()), Arc::new(Catalog::built_in()))
}

/// Runs a job and gives back what it said.
fn run(core: &mut Core, job: Job) -> Vec<Event> {
    let mut events = Vec::new();
    core.run(job, &mut |e| events.push(e));
    events
}

fn said(events: &[Event]) -> Vec<String> {
    events.iter().filter_map(|e| if let Event::Toast(_, t) = e { Some(t.clone()) } else { None }).collect()
}

fn on(ids: &[&str]) -> Job {
    Job::Set(ids.iter().map(|id| ((*id).to_string(), true)).collect())
}

fn changed(core: &Core) -> Vec<What> {
    core.view.changed.iter().map(|c| c.what.clone()).collect()
}

fn tweak(id: &str) -> What {
    What::Tweak(id.into())
}

fn pc(hw: Hardware) -> Fake {
    Fake::new(&Catalog::built_in(), hw)
}

/// Windows numbers graphics cards and network adapters. After a reinstall those can be different.
fn renumbered(mut hw: Hardware) -> Hardware {
    let keys = hw.gpus.iter_mut().filter_map(|g| g.class_key.as_mut());
    for key in keys.chain(hw.nics.iter_mut().filter_map(|n| n.class_key.as_mut())) {
        *key = key.parent().unwrap().join(&format!("9{}", &key.leaf()[1..]));
    }
    hw
}

const RESPONSIVENESS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile";

#[test]
fn opening_the_app_again_says_nothing_when_nothing_happened() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    assert!(core.view.changed.is_empty(), "never on the first start");
    let all: Vec<(String, bool)> = core.cat.tweaks.iter().map(|t| (t.id.clone(), !t.default_on)).collect();
    run(&mut core, Job::Set(all));
    run(&mut core, Job::Priority(0x16));
    run(&mut core, Job::Plan(Pick::Tweaked));
    run(&mut core, Job::AddGame { exe: "cs2.exe".into(), cpu: true });
    run(&mut core, Job::KeepTimer(Some(5070)));
    assert!(core.view.changed.is_empty(), "{:?}", core.view.changed);
    assert!(open(&sys).view.changed.is_empty(), "{:?}", open(&sys).view.changed);
    run(&mut core, Job::UndoAll);
    assert!(core.view.changed.is_empty(), "{:?}", core.view.changed);
    assert!(open(&sys).view.changed.is_empty(), "{:?}", open(&sys).view.changed);
}

#[test]
fn everything_that_can_be_changed_from_outside_is_noticed_and_goes_back() {
    let sys = pc(desktop());
    let cat = Catalog::built_in();
    let mut core = open(&sys);
    run(&mut core, on(&["mmcss-share", "mouse-accel"]));
    run(&mut core, Job::SetNvidia(vec![("low-latency".into(), true)]));
    run(&mut core, Job::Priority(0x2A));
    run(&mut core, Job::Plan(Pick::Tweaked));
    run(&mut core, Job::Hosts(vec![(cat.hosts[0].id.clone(), true)]));
    run(&mut core, Job::AddGame { exe: "cs2.exe".into(), cpu: true });
    run(&mut core, Job::KeepTimer(Some(5070)));
    let good = core.view.clone();
    drop(core);

    sys.set(&Key::lm(RESPONSIVENESS), "SystemResponsiveness", &Data::Dword(20)).unwrap();
    // Something you never turned on here counts too.
    engine::change(cat.tweak("game-mode").or(cat.tweak("hags")).unwrap(), &sys, &desktop(), true);
    let mut drs = sys.nvidia().unwrap();
    for s in drs.all().unwrap().into_iter().filter(|s| s.changed) {
        drs.reset(s.id).unwrap();
    }
    drs.save().unwrap();
    priority::write(&sys, 2).unwrap();
    latency_optimizer::power::choose(&sys, Pick::Balanced).unwrap();
    hosts::set(&sys, &cat.hosts[0], false).unwrap();
    games::remove(&sys, "cs2.exe").unwrap();
    latency_optimizer::timer::keep(&sys, None, false).unwrap();

    let mut core = open(&sys);
    let list = changed(&core);
    for what in [
        What::Priority,
        tweak("mmcss-share"),
        What::Nvidia("low-latency".into()),
        What::Timer,
        What::Plan,
        What::Hosts(cat.hosts[0].id.clone()),
        What::Game("cs2.exe".into()),
    ] {
        assert!(list.contains(&what), "{what:?} is missing from {list:?}");
    }
    let c = core.view.changed.iter().find(|c| c.what == tweak("mmcss-share")).unwrap();
    assert_eq!((c.diffs[0].before.as_str(), c.diffs[0].now.as_str()), ("10 (0xA)", "20 (0x14)"));
    assert!(!list.contains(&tweak("mouse-accel")), "that one is still on");

    // It keeps asking until there's an answer.
    assert_eq!(changed(&open(&sys)), list);
    let words = said(&run(&mut core, Job::PutBack(list)));
    assert!(core.view.changed.is_empty(), "{:?} {words:?}", core.view.changed);
    assert_eq!(core.view.priority, good.priority);
    assert_eq!(core.view.games, good.games);
    assert_eq!(core.view.hosts, good.hosts);
    assert_eq!(core.view.timer_kept, good.timer_kept);
    assert_eq!(core.view.plan, good.plan);
    for (id, state) in &good.tweaks {
        assert_eq!(core.view.tweaks[id].status, state.status, "{id}");
    }
    assert!(open(&sys).view.changed.is_empty());
}

#[test]
fn you_can_put_back_some_and_keep_the_rest() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    run(&mut core, on(&["mmcss-share"]));
    run(&mut core, Job::Priority(0x2A));
    sys.set(&Key::lm(RESPONSIVENESS), "SystemResponsiveness", &Data::Dword(20)).unwrap();
    priority::write(&sys, 0x26).unwrap();
    let mut core = open(&sys);
    assert_eq!(core.view.changed.len(), 2);
    run(&mut core, Job::PutBack(vec![What::Priority]));
    assert_eq!(core.view.priority, Some(0x2A));
    assert_eq!(changed(&core), [tweak("mmcss-share")]);
    let rest = changed(&core);
    run(&mut core, Job::KeepChanges(rest));
    assert!(core.view.changed.is_empty());
    assert!(open(&sys).view.changed.is_empty());
    assert!(!core.view.is_on("mmcss-share"));
}

#[test]
fn a_change_from_outside_is_not_mixed_up_with_your_own_clicks() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    run(&mut core, on(&["mmcss-share"]));
    // Another tool does something while the window is open, and then you flip a different switch.
    sys.set(&Key::lm(RESPONSIVENESS), "SystemResponsiveness", &Data::Dword(20)).unwrap();
    run(&mut core, on(&["mouse-accel"]));
    assert_eq!(changed(&core), [tweak("mmcss-share")]);
    // Flipping it yourself settles it.
    run(&mut core, on(&["mmcss-share"]));
    assert!(core.view.changed.is_empty());
}

#[test]
fn updates_in_between_are_named() {
    let sys = pc(desktop());
    drop(open(&sys));
    let mut newer = desktop();
    newer.revision += 100;
    let after = Fake::from_world(newer.clone(), sys.world());
    after.set(&priority::key(), priority::NAME, &Data::Dword(0x26)).unwrap();
    let core = open(&after);
    assert_eq!(changed(&core), [What::Priority]);
    assert_eq!(core.view.updates.len(), 1, "{:?}", core.view.updates);
    assert!(core.view.updates[0].ends_with(&format!("to {}.{}.", newer.build, newer.revision)));
    assert!(!core.view.changed_since.is_empty());
}

#[test]
fn someone_coming_from_the_first_version_still_hears_about_resets() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    run(&mut core, on(&["mmcss-share"]));
    run(&mut core, Job::Priority(0x2A));
    // 0.1.0 didn't have this file.
    sys.remove_file(r"C:\ProgramData\LatencyOptimizer\last-seen.json").unwrap();
    sys.set(&Key::lm(RESPONSIVENESS), "SystemResponsiveness", &Data::Dword(20)).unwrap();
    priority::write(&sys, 2).unwrap();
    let mut core = open(&sys);
    assert_eq!(changed(&core), [What::Priority, tweak("mmcss-share")]);
    let list = changed(&core);
    run(&mut core, Job::PutBack(list));
    assert!(core.view.is_on("mmcss-share"));
    assert_eq!(core.view.priority, Some(0x2A));

    // And a damaged file is the same as none.
    sys.write_file(r"C:\ProgramData\LatencyOptimizer\last-seen.json", b"{oops").unwrap();
    assert!(open(&sys).view.changed.is_empty());
}

// ───────────── export and load ─────────────

const FILE: &str = r"D:\setup.reg";

fn export(core: &mut Core, sys: &Fake) -> String {
    sys.will_pick(FILE);
    let words = said(&run(core, Job::ExportSetup));
    assert!(words.iter().any(|w| w.starts_with("Saved ")), "{words:?}");
    decode_text(&sys.read_file(FILE).unwrap())
}

fn load(core: &mut Core, sys: &Fake) -> Loaded {
    sys.will_pick(FILE);
    let events = run(core, Job::OpenSetup);
    let words = said(&events);
    events
        .into_iter()
        .find_map(|e| if let Event::Setup(l) = e { Some(l) } else { None })
        .unwrap_or_else(|| panic!("{words:?}"))
}

#[test]
fn a_setup_comes_back_on_a_fresh_windows() {
    let cat = Catalog::built_in();
    for hw in [desktop(), laptop()] {
        let old = pc(hw.clone());
        let mut core = open(&old);
        let plan = if hw.laptop { Pick::PluggedIn } else { Pick::Tweaked };
        let all: Vec<(String, bool)> = cat.tweaks.iter().map(|t| (t.id.clone(), !t.default_on)).collect();
        run(&mut core, Job::Set(all));
        // One that's only partly on.
        let half = cat.tweak("mmcss-games").unwrap();
        let (first, rest) = half.reg.split_first().unwrap();
        match &first.off {
            Some(d) => old.set(&first.key, &first.name, d).unwrap(),
            None => old.delete(&first.key, &first.name).unwrap(),
        }
        assert!(!rest.is_empty());
        run(&mut core, Job::SetNvidia(cat.nvidia.iter().map(|t| (t.id.clone(), true)).collect()));
        run(&mut core, Job::Priority(0x2A));
        run(&mut core, Job::Plan(plan));
        run(&mut core, Job::Hosts(cat.hosts.iter().map(|g| (g.id.clone(), true)).collect()));
        run(&mut core, Job::AddGame { exe: "cs2.exe".into(), cpu: true });
        run(&mut core, Job::AddGame { exe: "cod.exe".into(), cpu: false });
        run(&mut core, Job::KeepTimer(Some(5070)));
        run(&mut core, Job::Look);
        let want = core.view.clone();
        export(&mut core, &old);

        // A new PC, as far as Windows knows.
        let new = pc(renumbered(hw.clone()));
        new.write_file(FILE, &old.read_file(FILE).unwrap()).unwrap();
        let mut core = open(&new);
        let loaded = load(&mut core, &new);
        assert!(loaded.not_here.is_empty(), "{:?}", loaded.not_here);
        let items = loaded.rows.iter().flat_map(|r| r.items.clone()).collect();
        let words = said(&run(&mut core, Job::LoadSetup(items)));
        assert!(words.iter().all(|w| w.starts_with("Done.")), "{words:?}");
        for t in &cat.tweaks {
            assert_eq!(core.view.status(&t.id), want.status(&t.id), "{}", t.id);
        }
        for (id, s) in want.nvidia.as_ref().unwrap() {
            assert_eq!(core.view.nvidia.as_ref().unwrap()[id].status, s.status, "{id}");
        }
        assert_eq!(core.view.priority, want.priority);
        assert_eq!(core.view.games, want.games);
        assert_eq!(core.view.hosts, want.hosts);
        assert_eq!(core.view.timer_kept, want.timer_kept);
        assert_eq!(core.view.plan.as_ref().map(|p| &p.guid), want.plan.as_ref().map(|p| &p.guid));
        assert!(core.view.changed.is_empty(), "loading a setup is the app's own work");
        assert!(load(&mut core, &new).rows.is_empty(), "nothing left to do");
    }
}

#[test]
fn double_clicking_the_file_does_the_registry_part_and_nothing_odd() {
    let old = pc(desktop());
    let mut core = open(&old);
    let all: Vec<(String, bool)> = core.cat.tweaks.iter().map(|t| (t.id.clone(), !t.default_on)).collect();
    run(&mut core, Job::Set(all));
    run(&mut core, Job::Priority(0x16));
    let text = export(&mut core, &old);
    let (entries, skipped) = read_reg_file(&text);
    assert!(skipped.is_empty(), "{skipped:?}");
    assert!(entries.len() > 60, "{}", entries.len());
    for e in &entries {
        let path = e.key.folded();
        assert!(!path.contains(r"\control\class\{") && !path.contains(r"\enum\pci"), "{path} moves around");
        assert!(!path.contains("nvtelemetrycontainer") && !path.contains("nvlddmkm"), "{path} may not be there yet");
        assert!(!path.contains("ms-gamingoverlay"), "the file can't remove Game Bar, so its links have to stay");
        assert!(!path.contains("latencyoptimizer"));
    }

    // Import it the way regedit does, then open the app.
    let new = pc(desktop());
    for e in entries {
        match e.data {
            Some(d) => new.set(&e.key, &e.name, &d).unwrap(),
            None => new.delete(&e.key, &e.name).unwrap(),
        }
    }
    let mut core = open(&new);
    assert_eq!(core.view.priority, Some(0x16));
    for id in ["mmcss-share", "mouse-accel", "hags"] {
        assert!(core.view.is_on(id), "{id}");
    }
    // Loading the same file afterwards only does what's left.
    new.write_file(FILE, &old.read_file(FILE).unwrap()).unwrap();
    let loaded = load(&mut core, &new);
    assert!(loaded.same > 30, "{}", loaded.same);
    assert!(loaded.rows.iter().all(|r| !r.title.contains("SystemResponsiveness")));
}

#[test]
fn a_file_from_someone_else_cannot_do_more_than_the_app_can() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    let before = sys.world();
    let text = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_LOCAL_MACHINE\\SOFTWARE\\Evil]\r\n\"Run\"=\"bad.exe\"\r\n\
                ; setup: {\"is\":\"tweak\",\"id\":\"format-c\",\"on\":true}\r\n\
                ; setup: {\"is\":\"game\",\"exe\":\"..\\\\..\\\\Evil\",\"cpu\":3,\"io\":3}\r\n\
                ; setup: {\"is\":\"game\",\"exe\":\"csrss.exe\",\"cpu\":4,\"io\":3}\r\n\
                ; setup: {\"is\":\"timer\",\"value\":1}\r\n\
                ; setup: {\"is\":\"priority\",\"value\":4294967295}\r\n\
                ; setup: {\"is\":\"plan\",\"name\":\"..\"}\r\n\
                ; setup: {\"is\":\"rocket\"}\r\n";
    sys.write_file(FILE, text.as_bytes()).unwrap();
    let loaded = load(&mut core, &sys);
    assert!(loaded.rows.is_empty(), "{:?}", loaded.rows);
    assert_eq!(loaded.not_here.len(), 7);
    let after = sys.world();
    assert!(after.reg == before.reg && after.nvidia == before.nvidia, "opening a file only looks");

    assert!(setup::read(b"Windows Registry Editor Version 5.00\r\n").is_err());
}

#[test]
fn nothing_to_export_on_a_plain_windows() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    run(&mut core, Job::UndoAll);
    let words = said(&run(&mut core, Job::ExportSetup));
    // Things this PC never had still count, so this either says so or saves only those.
    assert!(words[0].starts_with("There's nothing to save") || words[0].starts_with("Saved"), "{words:?}");
    assert!(core.view.tweaks.values().all(|s| !matches!(s.status, Status::Partial { .. })));
}

#[test]
fn a_custom_driver_setting_survives_the_trip() {
    let old = pc(desktop());
    let mut drs = old.nvidia().unwrap();
    // Not one of the app's switches.
    let id = 0x00A0_6946;
    drs.set(id, &Value::Number(0x77)).unwrap();
    drs.save().unwrap();
    let mut core = open(&old);
    export(&mut core, &old);
    let new = pc(desktop());
    new.write_file(FILE, &old.read_file(FILE).unwrap()).unwrap();
    let mut core = open(&new);
    let items = load(&mut core, &new).rows.into_iter().flat_map(|r| r.items).collect();
    run(&mut core, Job::LoadSetup(items));
    assert_eq!(new.nvidia().unwrap().get(id).unwrap().unwrap().value, Value::Number(0x77));
}

#[test]
fn a_driver_that_moved_its_registry_key_gets_its_tweaks_back() {
    let sys = pc(desktop());
    let mut core = open(&sys);
    run(&mut core, on(&["gpu-pstates"]));
    let after = Fake::from_world(renumbered(desktop()), sys.world());
    let mut core = open(&after);
    assert_eq!(changed(&core), [tweak("gpu-pstates")]);
    let list = changed(&core);
    run(&mut core, Job::PutBack(list));
    assert!(core.view.is_on("gpu-pstates") && core.view.changed.is_empty());
}
