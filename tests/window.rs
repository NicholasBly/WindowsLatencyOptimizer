//! Draws the window without a screen and clicks on it, using the pretend PC.

use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, vec2};
use latency_optimizer::app::{Core, Job};
use latency_optimizer::catalog::{ActionKind, Catalog, Page};
use latency_optimizer::driver::Stage;
use latency_optimizer::hw::Hardware;
use latency_optimizer::sys::Sys;
use latency_optimizer::sys::fake::{Fake, amd, desktop, laptop};
use latency_optimizer::ui::{App, Tab};
use latency_optimizer::watch::What;
use std::sync::Arc;

struct Screen {
    ctx: Context,
    app: App,
    size: Vec2,
    time: f64,
    sys: Fake,
}

impl Screen {
    /// With the backup question already answered.
    fn new(hw: Hardware, size: Vec2) -> Screen {
        let mut screen = Screen::just_opened(hw, size, |_| {});
        screen.app.send(Job::Answer { registry: false, point: false, then: vec![] });
        screen.draw(vec![]);
        screen
    }

    fn just_opened(hw: Hardware, size: Vec2, prepare: impl FnOnce(&Fake)) -> Screen {
        let cat = Arc::new(Catalog::built_in());
        let sys = Fake::new(&cat, hw);
        prepare(&sys);
        let ctx = Context::default();
        let app = App::direct(&ctx, Core::new(Arc::new(sys.clone()), cat));
        let mut screen = Screen { ctx, app, size, time: 0.0, sys };
        screen.draw(vec![]);
        screen
    }

    fn draw(&mut self, events: Vec<Event>) {
        self.time += 0.3;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            focused: true,
            ..RawInput::default()
        };
        let out = self.ctx.run_ui(input, |ui| self.app.frame(ui));
        // Turning shapes into triangles catches bad sizes and coordinates.
        self.ctx.tessellate(out.shapes, out.pixels_per_point);
    }

    fn open(&mut self, tab: Tab) {
        self.app.go(tab);
        self.draw(vec![]);
        self.draw(vec![]);
    }

    fn click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.draw(vec![Event::PointerMoved(at)]);
        self.draw(vec![button(true)]);
        self.draw(vec![button(false)]);
        self.draw(vec![]);
    }

    /// Clickable things of a certain size, top to bottom.
    fn find(&self, size: Vec2) -> Vec<Rect> {
        let mut found: Vec<Rect> = self.ctx.viewport(|v| {
            let widgets = &v.prev_pass.widgets;
            widgets
                .layer_ids()
                .flat_map(|layer| widgets.get_layer(layer))
                .filter(|w| w.sense.senses_click() && (w.rect.size() - size).length() < 0.6)
                .map(|w| w.rect)
                .collect()
        });
        found.sort_by(|a, b| a.top().total_cmp(&b.top()));
        found
    }

    fn switches(&self) -> Vec<Rect> {
        self.find(vec2(50.0, 26.0))
    }

    fn is_on(&self, id: &str) -> bool {
        self.app.view().unwrap().is_on(id)
    }
}

fn pcs() -> Vec<(&'static str, Hardware)> {
    let mut old = desktop();
    old.gpus[0].name = "NVIDIA GeForce GTX 1070".into();
    old.build = 19045;
    old.ram_gb = 8;
    let bare = Hardware { build: 26100, cpu: "Some CPU".into(), scale: 100, ..Hardware::default() };
    vec![("desktop", desktop()), ("laptop", laptop()), ("old PC", old), ("AMD", amd()), ("nothing found", bare)]
}

#[test]
fn every_page_draws_on_every_kind_of_pc() {
    let cat = Catalog::built_in();
    for (_, hw) in pcs() {
        for size in [vec2(860.0, 560.0), vec2(1180.0, 800.0), vec2(2560.0, 5000.0)] {
            let mut s = Screen::new(hw.clone(), size);
            for t in &cat.tweaks {
                s.app.expand(&t.id);
            }
            for t in &cat.nvidia {
                s.app.expand(&format!("nvidia-{}", t.id));
            }
            for g in &cat.guides {
                s.app.expand(&format!("guide-{}", g.id));
            }
            for tab in Tab::ALL {
                s.open(tab);
            }
            for stage in [Stage::GoingToSafeMode, Stage::Cleaning, Stage::Install, Stage::Finish, Stage::GetReady] {
                s.app.send(Job::DriverStage(stage));
                s.open(Tab::Driver);
            }
            s.app.send(Job::FindTimer);
            s.open(Tab::Tweaks(Page::Latency));
            s.app.search_for("timer");
            s.draw(vec![]);
            s.app.search_for("no such thing");
            s.draw(vec![]);
            s.app.show_review();
            s.draw(vec![]);
            s.draw(vec![]);
        }
    }
}

#[test]
fn clicking_a_switch_changes_the_setting_and_clicking_again_undoes_it() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 1400.0));
    s.open(Tab::Tweaks(Page::Input));
    let switch = s.switches()[0];
    assert!(!s.is_on("mouse-accel"));
    s.click(switch.center());
    assert!(s.is_on("mouse-accel"));
    s.click(switch.center());
    assert!(!s.is_on("mouse-accel"));
}

#[test]
fn the_switches_on_the_nvidia_page_work_too() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 2200.0));
    s.open(Tab::Nvidia);
    s.click(s.switches()[0].center());
    let on = s.app.view().unwrap().nvidia.as_ref().unwrap()["low-latency"].status.is_on();
    assert!(on);
    assert!(!s.sys.world().nvidia.is_empty(), "it has to be saved in the driver, not just shown");
}

#[test]
fn a_problem_stays_up_until_you_do_the_next_thing() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 800.0));
    s.app.send(Job::AddGame { exe: "not a program".into(), cpu: true });
    s.draw(vec![]);
    assert_eq!(s.app.messages().len(), 1);
    // Too soon to have read it.
    s.app.send(Job::Do(ActionKind::Open("https://example.com".into())));
    s.draw(vec![]);
    assert_eq!(s.app.messages().len(), 1);
    for _ in 0..50 {
        s.draw(vec![]);
    }
    assert_eq!(s.app.messages().len(), 1, "it doesn't go away by itself");
    s.app.send(Job::Do(ActionKind::Open("https://example.com".into())));
    s.draw(vec![]);
    assert_eq!(s.app.messages(), Vec::<&str>::new());
}

#[test]
fn risky_switches_ask_first() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 1000.0));
    s.open(Tab::Tweaks(Page::Memory));
    let last = *s.switches().last().unwrap();
    s.click(last.center());
    assert!(!s.is_on("cpu-mitigations"), "nothing happens before you confirm");
    // Escape closes the question without doing anything.
    let escape = Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    s.draw(vec![escape]);
    s.draw(vec![]);
    assert!(!s.is_on("cpu-mitigations"));
}

/// Clicks something in the middle of the window by its words, using the names screen readers get.
fn click_words(s: &mut Screen, words: &str) {
    s.ctx.enable_accesskit();
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, s.size)),
        time: Some(s.time),
        focused: true,
        ..RawInput::default()
    };
    let out = s.ctx.run_ui(input, |ui| s.app.frame(ui));
    let nodes = out.platform_output.accesskit_update.expect("names for screen readers").nodes;
    let found =
        nodes.iter().find(|(_, n)| (n.label() == Some(words) || n.value() == Some(words)) && n.bounds().is_some());
    let area = found.unwrap_or_else(|| panic!("\"{words}\" isn't on the screen")).1.bounds().unwrap();
    s.click(Pos2::new(((area.x0 + area.x1) / 2.0) as f32, ((area.y0 + area.y1) / 2.0) as f32));
}

#[test]
fn the_backup_question_comes_up_once_and_then_every_switch_just_works() {
    let mut s = Screen::just_opened(desktop(), vec2(1180.0, 1400.0), |_| {});
    s.open(Tab::Tweaks(Page::Input));
    let before = s.sys.world();
    let switches = s.switches();
    s.click(switches[0].center());
    assert!(s.sys.world() == before, "nothing changes before there's an answer");
    click_words(&mut s, "Yes, back up first");
    assert!(s.is_on("mouse-accel"), "the switch you clicked still happens");
    assert_eq!(s.app.view().unwrap().backups.len(), 1);
    assert_eq!(s.sys.ran().iter().filter(|c| c.contains("Checkpoint-Computer")).count(), 1);

    s.click(switches[0].center());
    assert!(!s.is_on("mouse-accel"), "no second question");
    assert_eq!(s.app.view().unwrap().backups.len(), 1);
}

#[test]
fn saying_no_or_cancel_to_the_backup_question_is_respected() {
    let mut s = Screen::just_opened(desktop(), vec2(1180.0, 1400.0), |_| {});
    s.open(Tab::Tweaks(Page::Input));
    let first = s.switches()[0].center();
    s.click(first);
    click_words(&mut s, "Cancel");
    assert!(!s.is_on("mouse-accel"));
    s.click(first);
    click_words(&mut s, "No, skip it");
    assert!(s.is_on("mouse-accel"));
    assert!(s.app.view().unwrap().backups.is_empty());

    // The big ones promise a backup in their own window, so they still make one.
    s.app.send(Job::UndoAll);
    s.draw(vec![]);
    assert_eq!(s.app.view().unwrap().backups.len(), 1);
}

#[test]
fn a_restore_point_that_fails_changes_nothing_and_asks_again() {
    let mut s = Screen::just_opened(desktop(), vec2(1180.0, 1400.0), |_| {});
    s.open(Tab::Tweaks(Page::Input));
    let first = s.switches()[0].center();
    s.sys.break_commands("Checkpoint-Computer");
    s.click(first);
    click_words(&mut s, "Yes, back up first");
    assert!(!s.is_on("mouse-accel"));
    assert!(s.app.messages()[0].starts_with("Nothing was changed."), "{:?}", s.app.messages());
    s.sys.break_commands("");
    s.click(first);
    click_words(&mut s, "Yes, back up first");
    assert!(s.is_on("mouse-accel"));
}

#[test]
fn process_lasso_gets_asked_instead_of_adding_a_startup_task() {
    let mut s = Screen::just_opened(desktop(), vec2(1180.0, 2400.0), Fake::with_process_lasso);
    s.app.send(Job::Answer { registry: false, point: false, then: vec![] });
    s.open(Tab::Tweaks(Page::Latency));
    let before = s.sys.world();
    click_words(&mut s, "Keep the timer set");
    assert!(s.sys.world() == before, "it says what it's going to do first");
    click_words(&mut s, "Change Process Lasso");
    let view = s.app.view().unwrap();
    assert_eq!((view.lasso.as_ref().unwrap().resolution, view.timer_kept), (5070, None));

    click_words(&mut s, "Keep the timer set");
    click_words(&mut s, "Turn it off");
    assert_eq!(s.app.view().unwrap().lasso.as_ref().unwrap().resolution, 0);

    click_words(&mut s, "Keep the timer set");
    click_words(&mut s, "Use a startup task");
    let view = s.app.view().unwrap();
    assert_eq!((view.lasso.as_ref().unwrap().resolution, view.timer_kept), (0, Some(5070)));
}

#[test]
fn applying_the_recommended_list_turns_all_of_it_on() {
    for (name, hw) in pcs() {
        let mut s = Screen::new(hw, vec2(1180.0, 800.0));
        let cat = Catalog::built_in();
        let view = s.app.view().unwrap().clone();
        let tweaks: Vec<String> =
            cat.tweaks.iter().filter(|t| t.recommended(view.form, &view.facts)).map(|t| t.id.clone()).collect();
        let nvidia: Vec<String> = match view.hw.nvidia() {
            Some(g) => cat.nvidia.iter().filter(|t| t.recommended(g, view.form)).map(|t| t.id.clone()).collect(),
            None => vec![],
        };
        s.app.send(Job::Apply { tweaks, nvidia, priority: Some(0x16), plan: None });
        s.draw(vec![]);
        let view = s.app.view().unwrap();
        let (on, total) = view.score(&cat);
        assert_eq!(on, total, "{name}");
        assert_eq!(view.priority, Some(0x16));

        // And back.
        s.app.send(Job::UndoAll);
        s.draw(vec![]);
        let view = s.app.view().unwrap();
        assert_eq!(view.priority, Some(2));
        for t in cat.tweaks.iter().filter(|t| view.status(&t.id).can_change()) {
            assert_eq!(view.is_on(&t.id), t.default_on, "{name}: {}", t.id);
        }
        assert!(view.settings.wanted.is_empty());
    }
}

#[test]
fn tweaks_that_got_reset_are_noticed_and_put_back() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 800.0));
    s.app.send(Job::Set(vec![("gpu-irq".into(), true), ("hags".into(), true)]));
    s.app.send(Job::Priority(0x2A));
    s.draw(vec![]);
    assert!(s.app.view().unwrap().changed.is_empty());

    // A driver update wipes one, and another tool changes the priority value.
    use latency_optimizer::sys::Sys;
    let gpu = desktop().gpus[0].interrupt_key().join("Affinity Policy");
    s.sys.delete(&gpu, "DevicePriority").unwrap();
    latency_optimizer::priority::write(&s.sys, 0x26).unwrap();
    s.app.send(Job::Look);
    s.draw(vec![]);
    let changed: Vec<What> = s.app.view().unwrap().changed.iter().map(|c| c.what.clone()).collect();
    assert_eq!(changed, [What::Priority, What::Tweak("gpu-irq".into())]);

    s.app.send(Job::PutBack(changed));
    s.draw(vec![]);
    let view = s.app.view().unwrap();
    assert!(view.changed.is_empty());
    assert!(view.is_on("gpu-irq"));
    assert_eq!(view.priority, Some(0x2A));
}

#[test]
fn turning_something_off_yourself_is_not_a_reset() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 800.0));
    s.app.send(Job::Set(vec![("hags".into(), true)]));
    s.app.send(Job::Set(vec![("hags".into(), false)]));
    s.app.send(Job::Look);
    s.draw(vec![]);
    assert!(s.app.view().unwrap().changed.is_empty());
}

#[test]
fn switching_between_desktop_and_laptop_is_remembered() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 800.0));
    let before = s.app.view().unwrap().score(&Catalog::built_in()).1;
    s.app.send(Job::Form(latency_optimizer::catalog::Form::Laptop));
    s.draw(vec![]);
    let after = s.app.view().unwrap().score(&Catalog::built_in()).1;
    assert!(after < before, "a laptop gets a shorter list: {after} vs {before}");
    let again = Core::new(Arc::new(s.sys.clone()), Arc::new(Catalog::built_in()));
    assert_eq!(again.view.form, latency_optimizer::catalog::Form::Laptop);
}

/// Like a program file, as far as the app checks before it looks at the hash.
const PROGRAM: &[u8] = b"MZ this is version 99";

#[test]
fn an_update_is_offered_checked_and_handed_over() {
    let mut s = Screen::just_opened(desktop(), vec2(1180.0, 1400.0), |sys| sys.release("99.0.0", PROGRAM, PROGRAM));
    s.app.send(Job::CheckUpdate);
    s.draw(vec![]);
    let before = s.sys.world();
    click_words(&mut s, "Update now");
    let opened = s.sys.opened();
    assert_eq!(opened.iter().filter(|o| o.starts_with("swap: ")).count(), 1, "{opened:?}");
    assert!(s.sys.world().reg == before.reg);
    // Only secure addresses, and never curl's own settings file.
    let asked: Vec<String> = s.sys.ran().into_iter().filter(|c| c.starts_with("curl.exe")).collect();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|c| c.starts_with("curl.exe -q ") && c.contains("--proto =https")), "{asked:?}");
}

#[test]
fn a_download_that_is_not_the_real_file_is_thrown_away() {
    for served in [b"MZ this is something bad".as_slice(), b"MZ this is version 98", b""] {
        let mut s = Screen::just_opened(desktop(), vec2(1180.0, 1400.0), |sys| sys.release("99.0.0", PROGRAM, served));
        s.app.send(Job::CheckUpdate);
        s.draw(vec![]);
        click_words(&mut s, "Update now");
        assert!(!s.sys.opened().iter().any(|o| o.starts_with("swap: ")));
        assert!(s.app.messages().iter().any(|m| m.contains("doesn't match")), "{:?}", s.app.messages());
        assert!(!s.sys.file_exists(r"C:\ProgramData\LatencyOptimizer\Update\new-version"));
    }
}

#[test]
fn checking_for_updates_says_what_it_found_and_can_be_turned_off() {
    let mut s = Screen::just_opened(desktop(), vec2(1180.0, 1400.0), |sys| sys.release("0.0.1", PROGRAM, PROGRAM));
    s.app.send(Job::CheckUpdate);
    s.draw(vec![]);
    assert!(s.app.messages()[0].starts_with("You have the newest version"), "{:?}", s.app.messages());
    assert!(!s.app.view().unwrap().settings.skip_update_check, "on unless you turn it off");
    s.app.send(Job::CheckOnStartup(false));
    s.draw(vec![]);
    assert!(s.app.view().unwrap().settings.skip_update_check);
    assert!(latency_optimizer::settings::Settings::load(&s.sys).skip_update_check, "and it's remembered");
}

#[test]
fn the_startup_check_follows_the_switch() {
    use latency_optimizer::app::{Event, start};
    use std::time::Duration;
    let cat = Arc::new(Catalog::built_in());
    let found = |online: bool, skip: bool| {
        let sys = Fake::new(&cat, desktop());
        sys.release("99.0.0", PROGRAM, PROGRAM);
        latency_optimizer::settings::Settings { skip_update_check: skip, ..Default::default() }.save(&sys).unwrap();
        let (_jobs, events) = start(Arc::new(sys.clone()), cat.clone(), online, || {});
        let mut wait = Duration::from_secs(20);
        while let Ok(e) = events.recv_timeout(wait) {
            match e {
                Event::Update(r) => return r.version == "99.0.0",
                Event::Idle if skip || !online => wait = Duration::from_millis(300),
                _ => {}
            }
        }
        assert!(!sys.ran().iter().any(|c| c.starts_with("curl")), "it's off, so it doesn't even ask");
        false
    };
    assert!(found(true, false));
    assert!(!found(true, true));
    assert!(!found(false, false));
}

#[test]
fn the_links_at_the_bottom_go_to_the_right_pages() {
    let mut s = Screen::new(desktop(), vec2(1180.0, 800.0));
    for (name, page) in [("GitHub", ""), ("Report issue", "/issues"), ("Discussions", "/discussions")] {
        click_words(&mut s, name);
        assert_eq!(
            s.sys.opened().last().unwrap(),
            &format!("https://github.com/NicholasBly/WindowsLatencyOptimizer{page}")
        );
    }
}
