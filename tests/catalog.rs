//! Checks the text files in `catalog/` against the original files from the repo.

use latency_optimizer::catalog::{ActionKind, Catalog, Form, Page, Proof, Risk};
use latency_optimizer::engine::{self, Part};
use latency_optimizer::nvidia::{Value, read_nip};
use latency_optimizer::reg::{Data, Key, decode_text, read_reg_file};
use latency_optimizer::sys::fake::{Fake, desktop, laptop};
use latency_optimizer::{games, priority};
use std::collections::BTreeSet;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Lines of the .reg file no tweak needs, because they write what Windows already has there.
fn already_the_windows_default(key: &str, name: &str, data: &Data) -> bool {
    let task = key.rsplit('\\').next().unwrap_or("");
    let same = |text: &str| data.same(&Data::Sz(text.into()));
    match (task, name) {
        ("games" | "audio" | "displaypostprocessing", "clock rate") => *data == Data::Dword(10_000),
        ("games" | "displaypostprocessing", "affinity") => *data == Data::Dword(0),
        ("games", "background only") => same("False"),
        ("audio" | "displaypostprocessing", "background only") => same("True"),
        ("games" | "audio", "gpu priority") => *data == Data::Dword(8),
        ("audio", "priority") => *data == Data::Dword(6),
        ("displaypostprocessing", "priority") => *data == Data::Dword(8),
        ("audio", "scheduling category") => same("Medium"),
        ("displaypostprocessing", "scheduling category") => same("High"),
        ("audio", "sfio priority") => same("Normal"),
        _ => false,
    }
}

/// Lines the app writes differently on purpose.
fn fixed_on_purpose(key: &str, name: &str) -> bool {
    // 0x18 is out of range: Windows takes 1 to 8. The app keeps the default, 8.
    (key.ends_with("displaypostprocessing") && name == "backgroundpriority")
        // Written by powercfg instead, which also deletes the hibernation file.
        || name == "hibernateenabled"
}

fn all_registry_changes() -> Vec<(String, String, Data)> {
    let cat = Catalog::built_in();
    let mut out = Vec::new();
    for t in &cat.tweaks {
        for r in &t.reg {
            // Things Windows ships turned on may be turned off or on by the file.
            out.push((r.key.folded(), r.name.to_lowercase(), r.on.clone()));
            if let (true, Some(off)) = (t.default_on, &r.off) {
                out.push((r.key.folded(), r.name.to_lowercase(), off.clone()));
            }
        }
        // Services are changed through Windows' service manager, which writes the same value.
        for s in &t.services {
            out.push((engine::service_key(&s.name).folded(), "start".into(), Data::Dword(4)));
        }
    }
    let sys = Fake::new(&cat, desktop());
    for t in cat.tweaks.iter().filter(|t| t.builtin.is_some()) {
        for p in engine::parts(t, &sys, &desktop()) {
            if let Part::Reg(op) = p {
                out.push((op.key.folded(), op.name.to_lowercase(), op.on));
            }
        }
    }
    out
}

#[test]
fn every_line_of_the_reg_file_is_covered() {
    let (entries, skipped) = read_reg_file(&decode_text(&fixture("Latency Tweaks.reg")));
    assert!(entries.len() > 40, "only {} values read", entries.len());
    // Regedit ignores these two because of the "Computer\" in front. The app fixes both.
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(skipped.iter().all(|k| k.starts_with("Computer\\")));

    let ours = all_registry_changes();
    let mut missing = Vec::new();
    for e in &entries {
        let key = e.key.folded().replace("controlset001", "currentcontrolset");
        let name = e.name.to_lowercase();
        let Some(data) = &e.data else { continue };
        let same = ours.iter().any(|(k, n, d)| *k == key && *n == name && d.same(data));
        let handled_elsewhere = name == priority::NAME.to_lowercase()
            || (key.contains("image file execution options") && key.contains("fortnite"));
        let fine = already_the_windows_default(&key, &name, data) || fixed_on_purpose(&key, &name);
        if !(same || handled_elsewhere || fine) {
            missing.push(format!("{} : {} = {data}", e.key, e.name));
        }
    }
    assert!(missing.is_empty(), "not covered by any tweak:\n{}", missing.join("\n"));
}

#[test]
fn the_fortnite_entries_match_the_guide() {
    let fortnite = &games::PRESETS[0];
    assert_eq!(fortnite.title, "Fortnite");
    let eac = fortnite.files.iter().find(|(f, _)| f.to_lowercase().contains("eac_eos")).unwrap();
    assert!(!eac.1, "the anti-cheat starter only gets disk priority");
}

#[test]
fn every_nvidia_setting_that_changes_something_is_covered() {
    let nip = read_nip(&fixture("457-tweaks-updated-for-617.14-RTX3080.nip")).unwrap();
    assert_eq!(nip.settings.len(), 101);
    assert!(nip.skipped_profiles.is_empty());
    let cat = Catalog::built_in();
    let ours: BTreeSet<(u32, u32)> = cat.nvidia.iter().flat_map(|t| &t.set).map(|s| (s.id, s.value)).collect();

    // What NVIDIA's public headers list as the default for the settings no switch covers.
    let same_as_driver: BTreeSet<u32> = include_str!("fixtures/nvidia-defaults.txt")
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|w| w.starts_with("0x"))
        .map(|w| u32::from_str_radix(&w[2..], 16).unwrap())
        .collect();
    let mut missing = Vec::new();
    for s in &nip.settings {
        let covered = matches!(s.value, Value::Number(n) if ours.contains(&(s.id, n)));
        if !covered && !same_as_driver.contains(&s.id) {
            missing.push(format!("{:#010x} {} = {:?}", s.id, s.name, s.value));
        }
    }
    assert!(missing.is_empty(), "not covered:\n{}", missing.join("\n"));
}

#[test]
fn the_hosts_list_is_the_same_as_the_bat_file() {
    let bat = String::from_utf8_lossy(&fixture("Block-Tracking-Hosts-Enable.bat")).into_owned();
    let theirs: BTreeSet<String> =
        bat.split("$domain ='").skip(1).filter_map(|p| p.split('\'').next()).map(str::to_lowercase).collect();
    let cat = Catalog::built_in();
    let ours: BTreeSet<String> = cat.hosts.iter().flat_map(|g| &g.hosts).map(|h| h.to_lowercase()).collect();
    assert!(theirs.len() > 50, "only {} sites found in the .bat", theirs.len());
    assert_eq!(theirs, ours);
}

#[test]
fn risky_tweaks_are_never_ticked_for_the_user() {
    let cat = Catalog::built_in();
    for hw in [desktop(), laptop()] {
        for form in [Form::Desktop, Form::Laptop] {
            let facts = hw.facts(form);
            for t in &cat.tweaks {
                if t.recommended(form, &facts) {
                    assert_ne!(t.risk, Risk::Expert, "{}", t.id);
                    assert_ne!(t.proof, Proof::None, "{}", t.id);
                    assert_ne!(t.page, Page::Legacy, "{}", t.id);
                    assert!(t.warning(&facts).is_none(), "{} is pre-ticked but would warn", t.id);
                }
            }
        }
    }
}

#[test]
fn laptops_keep_their_battery_life() {
    let cat = Catalog::built_in();
    let facts = laptop().facts(Form::Laptop);
    for id in ["gpu-pstates", "power-throttling", "hibernate", "energy-logging", "nic-power", "wu-drivers"] {
        let t = cat.tweak(id).unwrap();
        assert!(!t.recommended(Form::Laptop, &facts), "{id} costs battery or is for desktops");
    }
    let power = cat.nvidia.iter().find(|t| t.id == "max-performance").unwrap();
    assert!(!power.for_.contains(&Form::Laptop));
}

#[test]
fn game_bar_stays_on_two_group_x3d_chips() {
    let cat = Catalog::built_in();
    let t = cat.tweak("gamebar-remove").unwrap();
    let mut hw = desktop();
    assert!(t.recommended(Form::Desktop, &hw.facts(Form::Desktop)));
    hw.cpu = "AMD Ryzen 9 7950X3D".into();
    let facts = hw.facts(Form::Desktop);
    assert!(!t.recommended(Form::Desktop, &facts));
    assert!(t.warning(&facts).is_some());
}

#[test]
fn the_dlss_preset_fits_the_card() {
    let cat = Catalog::built_in();
    let mut gpu = desktop().gpus[0].clone();
    for (name, k, newest) in [
        ("NVIDIA GeForce RTX 2070", true, false),
        ("NVIDIA GeForce RTX 3080", true, false),
        ("NVIDIA GeForce RTX 4090", false, true),
        ("NVIDIA GeForce RTX 5080", false, true),
        ("NVIDIA GeForce GTX 1080 Ti", false, false),
    ] {
        gpu.name = name.into();
        let picked = |id: &str| cat.nvidia.iter().find(|t| t.id == id).unwrap().recommended(&gpu, Form::Desktop);
        assert_eq!((picked("dlss-k"), picked("dlss-recommended")), (k, newest), "{name}");
    }
}

#[test]
fn no_two_tweaks_fight_over_the_same_value() {
    let cat = Catalog::built_in();
    let mut seen = BTreeSet::new();
    for t in &cat.tweaks {
        for r in &t.reg {
            assert!(seen.insert((r.key.folded(), r.name.to_lowercase())), "{} repeats {}\\{}", t.id, r.key, r.name);
        }
    }
    let mut ids = BTreeSet::new();
    for s in cat.nvidia.iter().filter(|t| !t.id.starts_with("dlss-")).flat_map(|t| &t.set) {
        assert!(ids.insert(s.id), "{} is in two NVIDIA switches", s.name);
    }
}

#[test]
fn nothing_points_at_a_numbered_control_set() {
    // ControlSet001 isn't always the one that's in use. CurrentControlSet is.
    for t in &Catalog::built_in().tweaks {
        for r in &t.reg {
            assert!(!r.key.path.to_lowercase().contains("controlset0"), "{}", t.id);
        }
    }
}

#[test]
fn guides_only_use_safe_kinds_of_links() {
    for g in &Catalog::built_in().guides {
        assert!(!g.steps.is_empty(), "{} has no steps", g.id);
        for a in &g.actions {
            if let ActionKind::Open(link) = &a.what {
                assert!(link.starts_with("https://") || link.starts_with("ms-settings:"), "{}: {link}", g.id);
            }
        }
    }
}

#[test]
fn text_is_filled_in_and_not_too_long() {
    for t in &Catalog::built_in().tweaks {
        assert!(!t.title.is_empty() && t.title.len() <= 60, "{}: title", t.id);
        assert!(!t.summary.is_empty() && t.summary.len() <= 170, "{}: summary is {} long", t.id, t.summary.len());
        assert!(!t.title.ends_with('.'), "{}: titles have no period", t.id);
        assert!(t.summary.ends_with(['.', '"', ')']), "{}: summary needs a period", t.id);
        // "Read first" is only fair if there's something to read.
        let explained = t.warning_text().is_some() || !t.notes.is_empty();
        assert!(t.risk == Risk::Safe || explained, "{} needs a note or a warning", t.id);
    }
}

#[test]
fn typos_in_the_catalog_are_caught() {
    let load = |tweaks: &str| {
        Catalog::parse(tweaks, "group = []", "guide = []", "tweak = []").err().unwrap_or_else(|| "accepted".into())
    };
    let good = r#"
        [[tweak]]
        id = "a"
        page = "latency"
        section = "S"
        title = "T"
        summary = "S."
        for = ["desktop"]
        risk = "safe"
        proof = "documented"
        restart = "none"
        from = "extra"
        reg = [{ key = 'HKCU\Software\Test', name = "V", on = 1 }]
    "#;
    assert_eq!(load(good), "accepted");
    assert!(load(&good.replace("HKCU", r"Computer\HKEY_CURRENT_USER")).contains("isn't a registry root"));
    assert!(load(&good.replace("risk = \"safe\"", "risk = \"expert\"")).contains("expert tweaks"));
    assert!(load(&good.replace("from = \"extra\"", "from = \"extra\"\nneeds = [\"nvida\"]")).contains("nvida"));
    assert!(load(&good.replace("section", "sektion")).contains("sektion"));
    assert!(load(&format!("{good}{good}")).contains("used twice"));
    assert!(Key::parse(r"HKLM\SOFTWARE\Test").is_ok());
}
