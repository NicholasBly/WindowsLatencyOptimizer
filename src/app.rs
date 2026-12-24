//! The part between the window and the engine. The window sends [`Job`]s, a background thread does
//! them, and the window gets a fresh [`View`] back. That way nothing slow ever freezes the window.

use crate::backup::{self, Kind};
use crate::catalog::{ActionKind, Catalog, Facts, Form, Restart, Tweak};
use crate::driver::{self, Check, Stage};
use crate::engine::{self, State, Status};
use crate::games::{self, Game};
use crate::hw::Hardware;
use crate::lasso::{self, Lasso};
use crate::nvidia::{self, Drs, Value};
use crate::power::{self, Pick, Plan};
use crate::reg::{Data, Key, reg_file_bytes};
use crate::settings::Settings;
use crate::setup::{self, Item, Loaded};
use crate::sys::{Res, Sys};
use crate::timer::{self, Score};
use crate::update::{self, Release};
use crate::watch::{Change, Seen, Way, What};
use crate::{hosts, priority, tasks};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

pub const REPO: &str = "https://github.com/NicholasBly/WindowsLatencyOptimizer";
pub const ISSUES: &str = "https://github.com/NicholasBly/WindowsLatencyOptimizer/issues";
pub const DISCUSSIONS: &str = "https://github.com/NicholasBly/WindowsLatencyOptimizer/discussions";
pub const LIMIT_NVPSTATE: &str = "https://github.com/NicholasBly/limit-nvpstate/releases/latest";

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// Look at everything again.
    Look,
    Set(Vec<(String, bool)>),
    SetNvidia(Vec<(String, bool)>),
    ResetNvidia,
    ImportNip,
    ExportNip,
    Priority(u32),
    Plan(Pick),
    Hosts(Vec<(String, bool)>),
    AddGame {
        exe: String,
        cpu: bool,
    },
    PickGame,
    RemoveGame(String),
    FindTimer,
    /// Hold the timer with the app's own background copy, or stop.
    KeepTimer(Option<u32>),
    /// Let Process Lasso set the timer instead. 0 stops it.
    LassoTimer(u32),
    Backup(Kind),
    RestorePoint,
    Restore(String),
    DeleteBackup(String),
    /// Everything back to how Windows ships.
    UndoAll,
    /// The recommended tweaks somebody ticked: normal ones, NVIDIA ones, and the priority value.
    Apply {
        tweaks: Vec<String>,
        nvidia: Vec<String>,
        priority: Option<u32>,
        plan: Option<Pick>,
    },
    /// Undoes what a Windows update or another tool changed since last time.
    PutBack(Vec<What>),
    /// Fine with how these are now, so stop asking.
    KeepChanges(Vec<What>),
    /// Whether to look for a new version of the app every time it opens.
    CheckOnStartup(bool),
    CheckUpdate,
    InstallUpdate(Box<Release>),
    /// Saves everything that's turned on to a .reg file.
    ExportSetup,
    /// Picks such a file and shows what's in it.
    OpenSetup,
    /// Does what was ticked in there.
    LoadSetup(Vec<Item>),
    Form(Form),
    GuideDone(String, bool),
    Do(ActionKind),
    OpenFolder(String),
    Regedit(Key),
    CheckDriver,
    PickDdu,
    PickNvcleanstall,
    StartNvcleanstall,
    /// Whether Windows may download drivers by itself: `false` stops it for now, `true` puts it back
    /// to how it was.
    WindowsDrivers(bool),
    /// The new driver is in, but Windows should stay stopped from here on.
    KeepDriversBlocked,
    DriverStage(Stage),
    DriverTick(String, bool),
    SafeMode,
    CancelSafeMode,
    StartDdu {
        by_hand: bool,
    },
    Restart(RestartKind),
    /// The answer to "Make a backup first?", and what was waiting for it.
    Answer {
        registry: bool,
        point: bool,
        then: Vec<Job>,
    },
}

impl Job {
    /// Whether this changes settings on the PC.
    pub fn changes(&self) -> bool {
        self.is_big()
            || matches!(
                self,
                Job::Set(_)
                    | Job::SetNvidia(_)
                    | Job::Priority(_)
                    | Job::Plan(_)
                    | Job::Hosts(_)
                    | Job::AddGame { .. }
                    | Job::PickGame
                    | Job::RemoveGame(_)
                    | Job::KeepTimer(_)
                    | Job::LassoTimer(_)
                    | Job::Apply { .. }
                    | Job::PutBack(_)
                    | Job::LoadSetup(_)
                    | Job::WindowsDrivers(false)
            )
    }

    /// Whether a setting could be different afterwards. That's more than [`Job::changes`], because the driver
    /// steps put a few things in place without asking.
    fn touches(&self) -> bool {
        match self {
            Job::Answer { then, .. } => !then.is_empty(),
            Job::WindowsDrivers(_)
            | Job::KeepDriversBlocked
            | Job::DriverStage(_)
            | Job::CancelSafeMode
            | Job::StartDdu { .. } => true,
            other => other.changes(),
        }
    }

    fn touches_nvidia(&self) -> bool {
        match self {
            Job::Answer { then, .. } => then.iter().any(Job::touches_nvidia),
            Job::SetNvidia(_) | Job::Apply { .. } | Job::PutBack(_) | Job::LoadSetup(_) => true,
            other => other.is_big(),
        }
    }

    /// These replace a lot at once and say "a backup is saved first" before you click, so they always
    /// save one, no matter what was answered earlier.
    pub fn is_big(&self) -> bool {
        matches!(self, Job::UndoAll | Job::ResetNvidia | Job::ImportNip | Job::Restore(_) | Job::SafeMode)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartKind {
    Normal,
    Bios,
    SignOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Good,
    Info,
    Bad,
}

#[derive(Clone, Debug)]
pub enum Event {
    View(Arc<View>),
    Busy {
        text: String,
        done: usize,
        total: usize,
    },
    Idle,
    Toast(Level, String),
    Scores(Vec<Score>),
    /// There's a newer version of the app.
    Update(Release),
    /// What's in a setup file that was just picked.
    Setup(Loaded),
    /// The PC is about to restart, so the window should close.
    Quit,
}

/// Everything the window shows.
#[derive(Clone, Debug)]
pub struct View {
    pub hw: Hardware,
    pub form: Form,
    pub facts: Facts,
    pub tweaks: BTreeMap<String, State>,
    /// NVIDIA switches, or why the driver can't be reached.
    pub nvidia: Result<BTreeMap<String, State>, String>,
    pub priority: Option<u32>,
    pub plan: Option<Plan>,
    pub hosts: BTreeMap<String, Status>,
    pub games: Vec<Game>,
    pub timer: Option<(u32, u32, u32)>,
    /// Held by the app's own background copy.
    pub timer_kept: Option<u32>,
    pub lasso: Option<Lasso>,
    /// "Make a backup first?" got its answer, so the rest goes straight through.
    pub asked: bool,
    pub backups: Vec<backup::Info>,
    pub settings: Settings,
    /// What something other than this app changed, since when, and which updates happened in between.
    pub changed: Vec<Change>,
    pub changed_since: String,
    pub updates: Vec<String>,
    /// What it takes for the changes made so far to kick in.
    pub restart: Restart,
    pub driver: Check,
    pub history: Vec<String>,
}

impl View {
    /// The timer value that's kept over restarts, by the app or by Process Lasso.
    pub fn timer_set(&self) -> Option<u32> {
        self.timer_kept.or(self.lasso.as_ref().map(|l| l.resolution).filter(|r| *r > 0))
    }

    pub fn status(&self, id: &str) -> Status {
        self.tweaks.get(id).map_or(Status::Unknown("Not checked yet".into()), |s| s.status.clone())
    }

    /// Whether the tweak is on. "This PC is already like that" counts.
    pub fn is_on(&self, id: &str) -> bool {
        self.tweaks.get(id).is_some_and(|s| s.status.is_on())
    }

    /// Recommended tweaks and how many of them are on, for the big number on the first page.
    pub fn score(&self, cat: &Catalog) -> (usize, usize) {
        let mut on = 0;
        let mut total = 0;
        for t in cat.tweaks.iter().filter(|t| t.recommended(self.form, &self.facts)) {
            match self.status(&t.id) {
                Status::Blocked(_) | Status::Unknown(_) => {}
                s => {
                    total += 1;
                    on += usize::from(s.is_on());
                }
            }
        }
        if let (Ok(nv), Some(gpu)) = (&self.nvidia, self.hw.nvidia()) {
            for t in cat.nvidia.iter().filter(|t| t.recommended(gpu, self.form)) {
                total += 1;
                on += usize::from(nv.get(&t.id).is_some_and(|s| s.status.is_on()));
            }
        }
        (on, total)
    }
}

pub struct Core {
    pub sys: Arc<dyn Sys>,
    pub cat: Arc<Catalog>,
    pub view: View,
    backed_up: bool,
    /// How everything was the last time it was fine.
    seen: Seen,
    /// The driver settings that aren't at NVIDIA's default.
    custom: BTreeMap<u32, Value>,
}

type Emit<'a> = &'a mut dyn FnMut(Event);

impl Core {
    pub fn new(sys: Arc<dyn Sys>, cat: Arc<Catalog>) -> Core {
        let hw = sys.scan();
        let mut settings = Settings::load(&*sys);
        let form = settings.form.unwrap_or(hw.detected_form());
        let stage = settings.driver.stage;
        driver::catch_up(&*sys, &mut settings.driver, hw.safe_mode);
        if settings.driver.stage != stage {
            if settings.driver.stage == Stage::GetReady {
                settings.wanted.remove(driver::HOLD);
            }
            let _ = settings.save(&*sys);
        }
        let view = View {
            facts: hw.facts(form),
            form,
            tweaks: BTreeMap::new(),
            nvidia: Err("Still looking".into()),
            priority: None,
            plan: None,
            hosts: BTreeMap::new(),
            games: vec![],
            timer: None,
            timer_kept: None,
            lasso: None,
            asked: false,
            backups: vec![],
            settings,
            changed: vec![],
            changed_since: String::new(),
            updates: vec![],
            restart: Restart::None,
            driver: Check::default(),
            history: vec![],
            hw,
        };
        // Finishing or cancelling a driver install just now is the app's own doing.
        let own = view.settings.driver.stage != stage || !view.settings.driver.held.is_empty();
        let mut core = Core { sys, cat, view, backed_up: false, seen: Seen::default(), custom: BTreeMap::new() };
        core.look();
        core.look_nvidia();
        core.seen = Seen::load(&*core.sys).unwrap_or_default();
        core.seen.add_wanted(&core.view);
        if own {
            core.seen.forget_tweak(driver::HOLD);
        }
        core.compare(&core.take_in());
        core
    }

    /// Reads the current state of everything except the NVIDIA driver, which is slower.
    fn look(&mut self) {
        self.look_settings();
        self.view.backups = backup::list(&*self.sys);
        self.view.history = history(&*self.sys);
    }

    fn look_settings(&mut self) {
        let (sys, hw) = (&*self.sys, &self.view.hw);
        self.view.tweaks = self
            .cat
            .tweaks
            .iter()
            .map(|t| {
                let state = match t.blocked(&self.view.facts) {
                    Some(why) => State { status: Status::Blocked(why.into()), lines: vec![] },
                    None => engine::detect(&engine::parts(t, sys, hw), sys),
                };
                (t.id.clone(), state)
            })
            .collect();
        self.view.priority = priority::read(sys);
        self.view.plan = power::active(sys);
        let text = hosts::read(sys);
        self.view.hosts = self.cat.hosts.iter().map(|g| (g.id.clone(), hosts::status(&text, g))).collect();
        self.view.games = games::list(sys);
        self.view.timer = sys.timer().ok();
        self.view.timer_kept = timer::kept(sys);
        self.view.lasso = lasso::find(sys);
    }

    fn take_in(&self) -> Seen {
        Seen::of(&*self.sys, &self.cat, &self.view, &self.custom)
    }

    fn look_nvidia(&mut self) {
        let Some(gpu) = self.view.hw.nvidia() else {
            self.view.nvidia = Err("No NVIDIA card found.".into());
            return;
        };
        self.custom.clear();
        self.view.nvidia = self.sys.nvidia().map(|drs| {
            let all = drs.all().unwrap_or_default();
            self.custom = all.into_iter().filter(|s| s.changed).map(|s| (s.id, s.value)).collect();
            self.cat.nvidia.iter().map(|t| (t.id.clone(), t.detect(&*drs, gpu))).collect()
        });
    }

    /// Finds what a Windows update, a driver update or another tool changed. Everything else becomes the new
    /// normal.
    fn compare(&mut self, now: &Seen) {
        let v = &self.view;
        let mut changed = self.seen.changes(now, &self.cat, v);
        // The driver install turns this one on and off by itself.
        if v.settings.driver.stage != Stage::GetReady || !v.settings.driver.held.is_empty() {
            changed.retain(|c| c.what != What::Tweak(driver::HOLD.into()));
        }
        self.view.changed_since = self.seen.when();
        self.view.updates = self.seen.updates(now);
        self.seen.catch_up(now, &changed);
        self.view.changed = changed;
        // Without this file the app only forgets what it saw, so it's not worth a warning.
        let _ = self.seen.save(&*self.sys);
    }

    /// Puts back what something else changed.
    fn put_back(&mut self, list: &[What], emit: Emit) -> Res<Option<String>> {
        let (sys, cat) = (self.sys.clone(), self.cat.clone());
        let now = self.take_in();
        let (mut worked, mut problems) = (0, Vec::new());
        let (mut on, mut nv_on, mut nv_some) = (Vec::new(), Vec::new(), Vec::new());
        for what in list {
            let mut step = |r: Res<()>, name: &str| match r {
                Ok(()) => worked += 1,
                Err(e) => problems.push(format!("{name}: {e}")),
            };
            match (what, self.seen.way(what, &now, &cat)) {
                (What::Tweak(id), Some(Way::TurnOn)) => on.push((id.clone(), true)),
                (What::Tweak(id), Some(Way::Settings(saved))) => {
                    let Some(t) = cat.tweak(id) else { continue };
                    let bad: Vec<String> = saved.iter().filter_map(|s| s.restore(&*sys).err()).collect();
                    step(if bad.is_empty() { Ok(()) } else { Err(bad.join(" ")) }, &t.title);
                    self.view.restart = self.view.restart.max(t.restart);
                    self.log(&format!("Back {}", t.title));
                }
                (What::Nvidia(id), Some(Way::TurnOn)) => nv_on.push((id.clone(), true)),
                (What::Nvidia(_), Some(Way::Driver(settings))) => nv_some.extend(settings),
                (What::Priority, _) => {
                    let value = self.seen.priority().unwrap_or(priority::DEFAULT);
                    step(self.set_priority(value), priority::NAME);
                }
                (What::Plan, _) => {
                    if let Some(plan) = self.seen.plan() {
                        // Something may have deleted it, and then the app can make its own one again.
                        let again = power::activate(&*sys, &plan)
                            .or_else(|e| power::picked(&plan).map_or(Err(e), |p| power::choose(&*sys, p)));
                        step(again, "Power plan");
                    }
                }
                (What::Hosts(id), _) => {
                    if let Some(g) = cat.hosts.iter().find(|g| g.id == *id) {
                        step(hosts::set(&*sys, g, self.seen.blocked(id)), &g.title);
                    }
                }
                (What::Game(exe), _) => {
                    let old = self.seen.game(exe).cloned();
                    step(old.map_or_else(|| games::remove(&*sys, exe), |g| games::put(&*sys, &g)), exe);
                }
                (What::Timer, _) => {
                    step(timer::keep(&*sys, self.seen.timer(), self.view.form == Form::Laptop), "Timer resolution");
                }
                (What::LassoTimer, _) => {
                    step(lasso::set(&*sys, self.seen.lasso().unwrap_or(0)), "Timer in Process Lasso")
                }
                (_, None) | (What::Tweak(_), Some(Way::Driver(_))) | (What::Nvidia(_), Some(Way::Settings(_))) => {}
            }
        }
        let (n, bad) = self.set_tweaks(&on, emit);
        worked += n;
        problems.extend(bad);
        match self.set_nvidia(&nv_on, emit) {
            Ok(n) => worked += n,
            Err(e) => problems.push(e),
        }
        if !nv_some.is_empty() {
            match set_driver(&*sys, &nv_some) {
                Ok(_) => worked += list.iter().filter(|w| matches!(w, What::Nvidia(_))).count() - nv_on.len(),
                Err(e) => problems.push(format!("NVIDIA profile: {e}")),
            }
            self.look_nvidia();
        }
        self.save_settings(emit);
        finish(worked, problems, Some(format!("Put back {worked}.")))
    }

    fn keep_changes(&mut self, list: &[What], emit: Emit) {
        let now = self.take_in();
        for what in list {
            self.seen.accept(what, &now);
            match what {
                What::Tweak(id) if !self.view.is_on(id) => {
                    self.view.settings.wanted.remove(id);
                }
                What::Nvidia(id) => {
                    self.view.settings.wanted_nvidia.remove(id);
                }
                What::Priority => {
                    self.view.settings.wanted_priority = self.view.priority.filter(|p| *p != priority::DEFAULT);
                }
                _ => {}
            }
        }
        self.save_settings(emit);
    }

    fn load_setup(&mut self, items: Vec<Item>, emit: Emit) -> Res<Option<String>> {
        let (sys, cat) = (self.sys.clone(), self.cat.clone());
        let (mut worked, mut problems) = (0, Vec::new());
        let (mut whole, mut driver) = (Vec::new(), Vec::new());
        let mut step = |r: Res<()>, name: &str| match r {
            Ok(()) => worked += 1,
            Err(e) => problems.push(format!("{name}: {e}")),
        };
        for item in items {
            match item {
                Item::Tweak { id, on, only, .. } if only.is_empty() => whole.push((id, on)),
                Item::Tweak { id, on, only, .. } => {
                    let Some(t) = cat.tweak(&id).filter(|_| self.view.status(&id).can_change()) else { continue };
                    let bad = engine::change_parts(t, &*sys, &self.view.hw, on, |what| only.iter().any(|o| o == what));
                    step(if bad.is_empty() { Ok(()) } else { Err(bad.join(" ")) }, &t.title);
                    self.view.restart = self.view.restart.max(t.restart);
                    self.log(&format!("Set  Part of {}", t.title));
                }
                Item::Nvidia { id, value, .. } => driver.push((id, Some(value))),
                Item::Priority { value } => step(self.set_priority(value), priority::NAME),
                Item::Plan { name } => {
                    let Some(pick) = setup::plan(&name) else { continue };
                    emit(Event::Busy { text: "Switching the power plan".into(), done: 0, total: 0 });
                    step(power::choose(&*sys, pick), "Power plan");
                }
                Item::Hosts { id } => {
                    let Some(g) = cat.hosts.iter().find(|g| g.id == id) else { continue };
                    step(hosts::set(&*sys, g, true), &g.title);
                }
                Item::Game(g) => match games::clean_name(&g.exe) {
                    Ok(exe) => step(games::put(&*sys, &Game { exe, ..g.clone() }), &g.exe),
                    Err(e) => step(Err(e), &g.exe),
                },
                Item::Timer { value } => {
                    let job =
                        if self.view.lasso.is_some() { Job::LassoTimer(value) } else { Job::KeepTimer(Some(value)) };
                    step(self.work(job, emit).map(drop), "Timer resolution");
                }
            }
        }
        let (n, bad) = self.set_tweaks(&whole, emit);
        worked += n;
        problems.extend(bad);
        let mut skipped = 0;
        if !driver.is_empty() {
            emit(Event::Busy { text: "Updating the NVIDIA profile".into(), done: 0, total: 0 });
            match set_driver(&*sys, &driver) {
                Ok(n) => {
                    worked += 1;
                    skipped = n;
                }
                Err(e) => problems.push(format!("NVIDIA profile: {e}")),
            }
            self.look_nvidia();
        }
        self.save_settings(emit);
        self.log("Loaded a setup");
        let mut text =
            if worked == 1 { "Done. 1 change made.".to_string() } else { format!("Done. {worked} changes made.") };
        if skipped > 0 {
            text += &format!(" Your NVIDIA driver doesn't know {skipped} of the profile settings.");
        }
        finish(worked, problems, Some(text))
    }

    fn save_settings(&self, emit: Emit) {
        if let Err(e) = self.view.settings.save(&*self.sys) {
            emit(Event::Toast(Level::Bad, format!("The app couldn't save its own settings. {e}")));
        }
    }

    fn log(&self, line: &str) {
        let Ok(dir) = self.sys.data_dir() else { return };
        let file = format!(r"{dir}\history.log");
        let (y, mo, d, h, mi, _) = self.sys.now();
        let mut lines = history(&*self.sys);
        lines.insert(0, format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}  {line}"));
        lines.truncate(500);
        lines.reverse();
        let _ = self.sys.write_file(&file, (lines.join("\r\n") + "\r\n").as_bytes());
    }

    /// Saves a backup before the first change after the app is opened.
    fn backup_first(&mut self, emit: Emit) -> Res<()> {
        if self.backed_up {
            return Ok(());
        }
        emit(Event::Busy { text: "Saving a backup first".into(), done: 0, total: 0 });
        backup::quick(&*self.sys, &self.cat, &self.view.hw, Kind::Auto, "Before the first change")
            .map_err(|e| format!("Nothing was changed, because the backup didn't work. {e}"))?;
        backup::trim_auto(&*self.sys);
        self.backed_up = true;
        Ok(())
    }

    fn make_restore_point(&self, emit: Emit) -> Res<()> {
        emit(Event::Busy { text: "Asking Windows for a restore point".into(), done: 0, total: 0 });
        backup::restore_point(&*self.sys).inspect_err(|_| {
            let _ = self.sys.open("SystemPropertiesProtection.exe", "");
        })
    }

    fn needs_restart(&mut self, how: Restart) {
        self.view.restart = self.view.restart.max(how);
    }

    /// Turns tweaks on or off. Returns how many worked and what went wrong with the rest.
    fn set_tweaks(&mut self, list: &[(String, bool)], emit: Emit) -> (usize, Vec<String>) {
        let cat = self.cat.clone();
        let todo: Vec<(&Tweak, bool)> = list.iter().filter_map(|(id, on)| Some((cat.tweak(id)?, *on))).collect();
        let (mut worked, mut problems) = (0, Vec::new());
        for (i, (t, on)) in todo.iter().enumerate() {
            emit(Event::Busy { text: t.title.clone(), done: i, total: todo.len() });
            if !self.view.status(&t.id).can_change() {
                continue;
            }
            let bad = engine::change(t, &*self.sys, &self.view.hw, *on);
            if bad.is_empty() {
                worked += 1;
                self.needs_restart(t.restart);
                self.log(&format!("{}  {}", if *on { "On " } else { "Off" }, t.title));
                // Windows' own defaults don't need watching.
                if *on && !t.default_on {
                    self.view.settings.wanted.insert(t.id.clone());
                } else {
                    self.view.settings.wanted.remove(&t.id);
                }
            } else {
                problems.push(format!("{}: {}", t.title, bad.join(" ")));
            }
        }
        (worked, problems)
    }

    fn set_nvidia(&mut self, list: &[(String, bool)], emit: Emit) -> Res<usize> {
        let cat = self.cat.clone();
        let todo: Vec<_> =
            list.iter().filter_map(|(id, on)| Some((cat.nvidia.iter().find(|t| t.id == *id)?, *on))).collect();
        if todo.is_empty() {
            return Ok(0);
        }
        emit(Event::Busy { text: "Updating the NVIDIA profile".into(), done: 0, total: 0 });
        let mut drs = self.sys.nvidia()?;
        for (t, on) in &todo {
            t.change(&mut *drs, *on)?;
        }
        drs.save()?;
        for (t, on) in &todo {
            self.log(&format!("{}  NVIDIA: {}", if *on { "On " } else { "Off" }, t.title));
            if *on {
                self.view.settings.wanted_nvidia.insert(t.id.clone());
            } else {
                self.view.settings.wanted_nvidia.remove(&t.id);
            }
        }
        self.look_nvidia();
        Ok(todo.len())
    }

    fn set_priority(&mut self, value: u32) -> Res<()> {
        priority::write(&*self.sys, value)?;
        self.view.settings.wanted_priority = (value != priority::DEFAULT).then_some(value);
        self.log(&format!("Set  {} to {value:02X}", priority::NAME));
        Ok(())
    }

    /// Runs one job and reports what happened.
    pub fn run(&mut self, job: Job, emit: Emit) {
        // Another tool could have changed something while the window was open. Looking right before doing
        // anything keeps that apart from what the app itself is about to change.
        let before = job.touches().then(|| {
            self.look_settings();
            if job.touches_nvidia() {
                self.look_nvidia();
            }
            let now = self.take_in();
            self.compare(&now);
            now
        });
        // Whatever doesn't go back stays on the list.
        let putting_back = matches!(&job, Job::PutBack(_))
            || matches!(&job, Job::Answer { then, .. } if then.iter().any(|j| matches!(j, Job::PutBack(_))));
        // These two decide about everything at once, so nothing is left to ask about.
        let all = matches!(&job, Job::UndoAll | Job::Restore(_));
        let all_nvidia = matches!(&job, Job::ResetNvidia | Job::ImportNip);
        let outcome = self.work(job, emit);
        match &outcome {
            Ok(Some(text)) => emit(Event::Toast(Level::Good, text.clone())),
            Ok(None) => {}
            Err(e) => emit(Event::Toast(Level::Bad, e.clone())),
        }
        self.look();
        let now = self.take_in();
        if let Some(before) = before.filter(|_| !putting_back) {
            self.seen.accept_own(&before, &now);
        }
        for c in std::mem::take(&mut self.view.changed) {
            if outcome.is_ok() && (all || all_nvidia && matches!(c.what, What::Nvidia(_))) {
                self.seen.accept(&c.what, &now);
            }
        }
        self.compare(&now);
        emit(Event::View(Arc::new(self.view.clone())));
        emit(Event::Idle);
    }

    fn work(&mut self, job: Job, emit: Emit) -> Res<Option<String>> {
        // Asked and answered in the window. From the command line nobody can be asked, so it just saves one.
        if job.changes() && (job.is_big() || !self.view.asked) {
            self.backup_first(emit)?;
        }
        let sys = self.sys.clone();
        match job {
            Job::Look => {
                // The graphics card has a new name and version after a driver install.
                self.view.hw = sys.scan();
                self.view.facts = self.view.hw.facts(self.view.form);
                self.look_nvidia();
                Ok(None)
            }
            Job::Set(list) => {
                let (worked, problems) = self.set_tweaks(&list, emit);
                self.save_settings(emit);
                finish(worked, problems, if list.len() == 1 { None } else { Some(format!("{worked} tweaks changed")) })
            }
            Job::SetNvidia(list) => {
                self.set_nvidia(&list, emit)?;
                self.save_settings(emit);
                Ok(None)
            }
            Job::ResetNvidia => {
                emit(Event::Busy { text: "Resetting the NVIDIA profile".into(), done: 0, total: 0 });
                let mut drs = sys.nvidia()?;
                reset_driver(&mut *drs)?;
                self.view.settings.wanted_nvidia.clear();
                self.save_settings(emit);
                self.log("Off  NVIDIA profile back to the driver's defaults");
                self.look_nvidia();
                Ok(Some("The global NVIDIA profile is back to NVIDIA's defaults.".into()))
            }
            Job::ImportNip => self.import_nip(emit),
            Job::ExportNip => {
                let Some(path) = sys.pick_file("Save the NVIDIA profile", "nip", Some("My NVIDIA profile.nip")) else {
                    return Ok(None);
                };
                let list: Vec<_> = sys.nvidia()?.all()?;
                sys.write_file(&path, nvidia::write_nip(&list).as_bytes())?;
                Ok(Some(format!("Saved to {path}")))
            }
            Job::Priority(value) => {
                self.set_priority(value)?;
                self.save_settings(emit);
                Ok(None)
            }
            Job::Plan(pick) => {
                emit(Event::Busy { text: "Switching the power plan".into(), done: 0, total: 0 });
                power::choose(&*sys, pick)?;
                let name = power::active(&*sys).map(|p| p.name).unwrap_or_default();
                self.log(&format!("Set  Power plan to {name}"));
                Ok(None)
            }
            Job::Hosts(list) => {
                for (i, (id, block)) in list.iter().enumerate() {
                    let cat = self.cat.clone();
                    let Some(group) = cat.hosts.iter().find(|g| g.id == *id) else { continue };
                    emit(Event::Busy { text: format!("Hosts file: {}", group.title), done: i, total: list.len() });
                    hosts::set(&*sys, group, *block)?;
                    self.log(&format!("{}  Block {}", if *block { "On " } else { "Off" }, group.title));
                }
                Ok(None)
            }
            Job::AddGame { exe, cpu } => {
                let exe = games::clean_name(&exe)?;
                games::add(&*sys, &exe, cpu)?;
                self.log(&format!("On   High priority for {exe}"));
                Ok(Some(format!("{exe} will start with high priority from now on.")))
            }
            Job::PickGame => {
                let Some(path) = sys.pick_file("Pick the game's .exe file", "exe", None) else { return Ok(None) };
                self.work(Job::AddGame { exe: path, cpu: true }, emit)
            }
            Job::RemoveGame(exe) => {
                games::remove(&*sys, &exe)?;
                self.log(&format!("Off  High priority for {exe}"));
                Ok(None)
            }
            Job::FindTimer => {
                let scores = timer::find(&*sys, |done, total| {
                    emit(Event::Busy { text: "Timing the clock. Leave the PC alone for a moment".into(), done, total });
                })?;
                emit(Event::Scores(scores));
                Ok(None)
            }
            Job::Answer { registry, point, then } => {
                let nothing = |e: String| format!("Nothing was changed. {e} You can also go on without one.");
                if registry {
                    self.backup_first(emit)?;
                }
                if point {
                    self.make_restore_point(emit).map_err(nothing)?;
                }
                self.view.asked = true;
                let mut said = Vec::new();
                for job in then {
                    match self.work(job, emit) {
                        Ok(text) => said.extend(text),
                        Err(e) => emit(Event::Toast(Level::Bad, e)),
                    }
                }
                if point {
                    said.insert(0, "Windows made a restore point.".into());
                }
                Ok((!said.is_empty()).then(|| said.join("\n")))
            }
            Job::LassoTimer(value) => {
                lasso::set(&*sys, value)?;
                if value == 0 {
                    self.log("Off  Process Lasso holds the timer");
                    self.needs_restart(Restart::Reboot);
                    return Ok(Some("Process Lasso leaves the timer alone from the next restart on.".into()));
                }
                // Two programs holding it would only confuse things: Windows goes with the lower value.
                timer::keep(&*sys, None, false)?;
                self.log(&format!("On   Process Lasso holds the timer at {}", timer::label(value)));
                self.needs_restart(Restart::Reboot);
                Ok(Some(format!("Process Lasso sets the timer to {} from the next restart on.", timer::label(value))))
            }
            Job::KeepTimer(value) => {
                emit(Event::Busy { text: "Setting up the timer".into(), done: 0, total: 0 });
                if value.is_some() && self.view.lasso.as_ref().is_some_and(|l| l.resolution > 0) {
                    lasso::set(&*sys, 0)?;
                }
                timer::keep(&*sys, value, self.view.form == Form::Laptop)?;
                match value {
                    Some(v) => {
                        self.log(&format!("On   Hold the timer at {}", timer::label(v)));
                        Ok(Some(format!("The timer now stays at {}, also after a restart.", timer::label(v))))
                    }
                    None => {
                        self.log("Off  Hold the timer");
                        Ok(None)
                    }
                }
            }
            Job::Backup(kind) => {
                let text = if kind == Kind::Full {
                    "Copying the whole registry. This one takes a while"
                } else {
                    "Saving a backup"
                };
                let made = if kind == Kind::Full {
                    backup::full(&*sys, &self.cat, &self.view.hw, |done, total| {
                        emit(Event::Busy { text: text.into(), done, total });
                    })?
                } else {
                    emit(Event::Busy { text: text.into(), done: 0, total: 0 });
                    backup::quick(&*sys, &self.cat, &self.view.hw, Kind::Quick, "Made by you")?
                };
                Ok(Some(format!("Backup saved with {} settings.", made.count)))
            }
            Job::RestorePoint => {
                self.make_restore_point(emit)?;
                Ok(Some("Windows made a restore point.".into()))
            }
            Job::Restore(folder) => {
                emit(Event::Busy { text: "Putting your settings back".into(), done: 0, total: 0 });
                let problems = backup::restore(&*sys, &self.view.hw, &folder)?;
                self.look();
                self.look_nvidia();
                self.forget_wanted();
                self.save_settings(emit);
                self.needs_restart(Restart::Reboot);
                self.log("Restored a backup");
                finish(1, problems, Some("Your settings are back to how they were in that backup.".into()))
            }
            Job::DeleteBackup(folder) => {
                backup::remove(&*sys, &folder)?;
                Ok(None)
            }
            Job::UndoAll => self.undo_all(emit),
            Job::Apply { tweaks, nvidia, priority, plan } => {
                let list: Vec<(String, bool)> = tweaks.into_iter().map(|id| (id, true)).collect();
                let (mut worked, mut problems) = self.set_tweaks(&list, emit);
                let list: Vec<(String, bool)> = nvidia.into_iter().map(|id| (id, true)).collect();
                match self.set_nvidia(&list, emit) {
                    Ok(n) => worked += n,
                    Err(e) => problems.push(format!("NVIDIA profile: {e}")),
                }
                if let Some(value) = priority {
                    match self.set_priority(value) {
                        Ok(()) => worked += 1,
                        Err(e) => problems.push(e),
                    }
                }
                if let Some(pick) = plan {
                    emit(Event::Busy { text: "Switching the power plan".into(), done: 0, total: 0 });
                    match power::choose(&*sys, pick) {
                        Ok(()) => worked += 1,
                        Err(e) => problems.push(format!("Power plan: {e}")),
                    }
                }
                self.save_settings(emit);
                finish(worked, problems, Some(format!("Done. {worked} changes made.")))
            }
            Job::PutBack(list) => self.put_back(&list, emit),
            Job::KeepChanges(list) => {
                self.keep_changes(&list, emit);
                Ok(None)
            }
            Job::CheckOnStartup(on) => {
                self.view.settings.skip_update_check = !on;
                self.save_settings(emit);
                Ok(None)
            }
            Job::CheckUpdate => {
                emit(Event::Busy { text: "Asking GitHub".into(), done: 0, total: 0 });
                let Some(release) = update::check(&*sys)? else {
                    return Ok(Some(format!("You have the newest version, {}.", update::CURRENT)));
                };
                emit(Event::Update(release));
                Ok(None)
            }
            Job::InstallUpdate(release) => {
                let text = format!("Downloading version {}", release.version);
                emit(Event::Busy { text, done: 0, total: 0 });
                update::install(&*sys, &release)?;
                self.log(&format!("Updating the app from {} to {}", update::CURRENT, release.version));
                emit(Event::Quit);
                Ok(None)
            }
            Job::ExportSetup => {
                // Fresh, in case another tool changed something while the window was open.
                self.look_settings();
                self.look_nvidia();
                let nvidia = if self.view.nvidia.is_ok() { sys.nvidia()?.all()? } else { vec![] };
                let (text, count) = setup::write(&*sys, &self.cat, &self.view, &nvidia)?;
                let name = "My Latency Optimizer setup.reg";
                let Some(path) = sys.pick_file("Export my setup", "reg", Some(name)) else { return Ok(None) };
                sys.write_file(&path, &reg_file_bytes(&text))?;
                let things = if count == 1 { "1 change".to_string() } else { format!("{count} changes") };
                Ok(Some(format!(
                    "Saved {things} to {path}\nKeep it on another drive or online if you're about to reinstall Windows."
                )))
            }
            Job::OpenSetup => {
                let Some(path) = sys.pick_file("Load a setup", "reg", None) else { return Ok(None) };
                let items = setup::read(&sys.read_file(&path)?)?;
                self.look_settings();
                self.look_nvidia();
                emit(Event::Setup(setup::compare(items, &self.cat, &self.view, &self.custom)));
                Ok(None)
            }
            Job::LoadSetup(items) => self.load_setup(items, emit),
            Job::Form(form) => {
                self.view.form = form;
                self.view.facts = self.view.hw.facts(form);
                self.view.settings.form = (form != self.view.hw.detected_form()).then_some(form);
                self.save_settings(emit);
                Ok(None)
            }
            Job::GuideDone(id, done) => {
                if done {
                    self.view.settings.guides_done.insert(id);
                } else {
                    self.view.settings.guides_done.remove(&id);
                }
                self.save_settings(emit);
                Ok(None)
            }
            Job::Do(action) => self.act(action, emit),
            Job::OpenFolder(path) => sys.open(&path, "").map(|()| None),
            Job::Regedit(key) => {
                // Regedit opens at the last key it showed, so this points it at the right one.
                let mut at = key;
                while !sys.key_exists(&at) {
                    let Some(up) = at.parent() else { break };
                    at = up;
                }
                let applet = Key::cu(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit");
                sys.set(&applet, "LastKey", &Data::Sz(format!(r"Computer\{}", at.long())))?;
                sys.open(&sys.expand(r"%SystemRoot%\regedit.exe"), "-m").map(|()| None)
            }
            Job::CheckDriver => {
                emit(Event::Busy { text: "Checking a few things".into(), done: 0, total: 0 });
                self.view.driver = driver::check(&*sys, &self.view.settings.driver);
                self.view.settings.driver.ddu.clone_from(&self.view.driver.ddu);
                self.view.settings.driver.nvcleanstall.clone_from(&self.view.driver.nvcleanstall);
                Ok(None)
            }
            Job::PickNvcleanstall => {
                let Some(path) = sys.pick_file("Pick NVCleanstall", "exe", None) else { return Ok(None) };
                if !driver::looks_like_nvcleanstall(&path) {
                    return Err(
                        "That's a different program. Pick the file whose name starts with \"NVCleanstall\".".into()
                    );
                }
                self.view.settings.driver.nvcleanstall = Some(path);
                self.save_settings(emit);
                self.view.driver = driver::check(&*sys, &self.view.settings.driver);
                Ok(None)
            }
            Job::StartNvcleanstall => {
                let gone = "NVCleanstall isn't where it was. Open it yourself, or pick it again.";
                let path = driver::check(&*sys, &self.view.settings.driver).nvcleanstall.ok_or(gone)?;
                sys.open(&path, "").map(|()| None)
            }
            Job::WindowsDrivers(allow) => {
                let mut job = self.view.settings.driver.clone();
                let result = if allow {
                    self.view.settings.wanted.remove(driver::HOLD);
                    self.log("Off  Windows may download drivers again");
                    driver::let_windows_look(&*sys, &mut job)
                } else {
                    self.log("On   Windows can't install its own driver for now");
                    driver::hold_windows_back(&*sys, &self.cat, &self.view.hw, &mut job)
                };
                self.view.settings.driver = job;
                self.save_settings(emit);
                result.map(|()| None)
            }
            Job::PickDdu => {
                let Some(path) = sys.pick_file("Pick Display Driver Uninstaller.exe", "exe", None) else {
                    return Ok(None);
                };
                if !driver::looks_like_ddu(&path) {
                    return Err(
                        "That's a different program. Pick the file named \"Display Driver Uninstaller.exe\".".into()
                    );
                }
                self.view.settings.driver.ddu = Some(path);
                self.save_settings(emit);
                self.view.driver = driver::check(&*sys, &self.view.settings.driver);
                Ok(None)
            }
            Job::KeepDriversBlocked => {
                self.view.settings.driver.held.clear();
                self.view.settings.wanted.insert(driver::HOLD.into());
                self.save_settings(emit);
                Ok(None)
            }
            Job::DriverStage(stage) => {
                if stage == Stage::GetReady {
                    // Done or starting over: only the install needed Windows to stay out of it.
                    driver::let_windows_look(&*sys, &mut self.view.settings.driver)?;
                }
                self.view.settings.driver.stage = stage;
                if stage == Stage::GetReady {
                    self.view.settings.driver.done.clear();
                }
                self.save_settings(emit);
                Ok(None)
            }
            Job::DriverTick(id, on) => {
                let done = &mut self.view.settings.driver.done;
                done.retain(|d| *d != id);
                if on {
                    done.push(id);
                }
                self.save_settings(emit);
                Ok(None)
            }
            Job::SafeMode => {
                emit(Event::Busy { text: "Setting up one Safe Mode start".into(), done: 0, total: 0 });
                self.view.driver = driver::check(&*sys, &self.view.settings.driver);
                if self.view.driver.update_pending {
                    return Err("Windows wants to finish an update first. Restart normally, then try again.".into());
                }
                // Keeps Windows from grabbing its own driver before you install the new one.
                let mut job = self.view.settings.driver.clone();
                let ready = driver::hold_windows_back(&*sys, &self.cat, &self.view.hw, &mut job)
                    .and_then(|()| driver::prepare_safe_mode(&*sys, &mut job, self.view.driver.bitlocker));
                self.view.settings.driver = job;
                self.save_settings(emit);
                ready?;
                self.log("Restarted into Safe Mode for DDU");
                self.restart(RestartKind::Normal, emit)
            }
            Job::CancelSafeMode => {
                let mut job = self.view.settings.driver.clone();
                driver::call_off(&*sys, &mut job);
                job.stage = Stage::GetReady;
                self.view.settings.driver = job;
                self.save_settings(emit);
                Ok(None)
            }
            Job::StartDdu { by_hand } => {
                let vendor = self.view.hw.main_gpu().map(|g| g.vendor).unwrap_or_default();
                let mut job = self.view.settings.driver.clone();
                driver::start_ddu(&*sys, &mut job, vendor, by_hand)?;
                self.view.settings.driver = job;
                self.save_settings(emit);
                self.log("Started DDU");
                Ok(None)
            }
            Job::Restart(kind) => self.restart(kind, emit),
        }
    }

    fn restart(&mut self, kind: RestartKind, emit: Emit) -> Res<Option<String>> {
        let args: &[&str] = match kind {
            RestartKind::Normal => &["/r", "/t", "0"],
            RestartKind::Bios => &["/r", "/fw", "/t", "0"],
            RestartKind::SignOut => &["/l"],
        };
        // Windows is known to refuse the BIOS option once and take it the second time.
        let first = self.sys.run_ok("shutdown.exe", args);
        let result =
            if kind == RestartKind::Bios { first.or_else(|_| self.sys.run_ok("shutdown.exe", args)) } else { first };
        result.map_err(|e| match kind {
            RestartKind::Bios => {
                format!("This PC can't restart straight into the BIOS. Tap Delete or F2 while it starts. ({e})")
            }
            _ => e,
        })?;
        emit(Event::Quit);
        Ok(None)
    }

    fn act(&mut self, action: ActionKind, emit: Emit) -> Res<Option<String>> {
        match action {
            ActionKind::Open(target) => self.sys.open(&target, "").map(|()| None),
            ActionKind::Run(parts) => {
                let (program, args) = parts.split_first().ok_or("Nothing to run.")?;
                self.sys.open(program, &args.join(" ")).map(|()| None)
            }
            ActionKind::Terminal(command) => self.sys.terminal(&command).map(|()| None),
            // The window handles these two, since the clipboard and the pages belong to it.
            ActionKind::Copy(_) => Ok(None),
            ActionKind::App(name) => match name.as_str() {
                "bios" => self.restart(RestartKind::Bios, emit),
                "nvcp" => self.open_nvidia_panel().map(|()| None),
                _ => Ok(None),
            },
        }
    }

    /// The control panel is a Store app with current drivers and a normal program with older ones.
    fn open_nvidia_panel(&self) -> Res<()> {
        let classic = self.sys.expand(r"%ProgramFiles%\NVIDIA Corporation\Control Panel Client\nvcplui.exe");
        if self.sys.file_exists(&classic) {
            return self.sys.open(&classic, "");
        }
        if engine::has_app(&*self.sys, "NVIDIACorp.NVIDIAControlPanel_") {
            let app = r"shell:AppsFolder\NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj!NVIDIACorp.NVIDIAControlPanel";
            return self.sys.open(app, "");
        }
        self.sys.open("ms-windows-store://pdp/?productid=9NF8H0H7WMLT", "")?;
        Err("NVIDIA Control Panel isn't installed. Its Microsoft Store page just opened, so you can get it there."
            .into())
    }

    fn import_nip(&mut self, emit: Emit) -> Res<Option<String>> {
        let sys = self.sys.clone();
        let Some(path) = sys.pick_file("Pick a .nip file", "nip", None) else { return Ok(None) };
        let nip = nvidia::read_nip(&sys.read_file(&path)?)?;
        emit(Event::Busy { text: "Importing the profile".into(), done: 0, total: 0 });
        let mut drs = sys.nvidia()?;
        let mut skipped = 0;
        for s in &nip.settings {
            // A profile from another driver can have settings this one doesn't know.
            if drs.set(s.id, &s.value).is_err() {
                skipped += 1;
            }
        }
        drs.save()?;
        self.look_nvidia();
        self.log(&format!("On   Imported {}", path.rsplit('\\').next().unwrap_or(&path)));
        let mut text = format!("Imported {} settings.", nip.settings.len() - skipped);
        if skipped > 0 {
            text += &format!(" Your driver doesn't know {skipped} of them.");
        }
        if !nip.skipped_profiles.is_empty() {
            text += " Per-game profiles in the file were left out.";
        }
        Ok(Some(text))
    }

    /// Anything a restored backup turned off isn't wanted anymore.
    fn forget_wanted(&mut self) {
        let v = &mut self.view;
        let on = |s: Option<&State>| s.is_some_and(|s| s.status.is_on());
        v.settings.wanted.retain(|id| on(v.tweaks.get(id)));
        if let Ok(nv) = &v.nvidia {
            v.settings.wanted_nvidia.retain(|id| on(nv.get(id)));
        }
        v.settings.wanted_priority = v.priority.filter(|p| *p != priority::DEFAULT);
    }

    fn undo_all(&mut self, emit: Emit) -> Res<Option<String>> {
        let sys = self.sys.clone();
        let cat = self.cat.clone();
        // Leave alone what's at the default already. For things Windows ships turned on, that's "on".
        let list: Vec<(String, bool)> = cat
            .tweaks
            .iter()
            .filter(|t| match self.view.status(&t.id) {
                Status::On => !t.default_on,
                Status::Off => t.default_on,
                Status::Partial { .. } => true,
                _ => false,
            })
            .map(|t| (t.id.clone(), t.default_on))
            .collect();
        let (mut worked, mut problems) = self.set_tweaks(&list, emit);
        let mut step = |r: Res<()>, name: &str| match r {
            Ok(()) => worked += 1,
            Err(e) => problems.push(format!("{name}: {e}")),
        };
        if self.view.priority != Some(priority::DEFAULT) {
            step(priority::write(&*sys, priority::DEFAULT), priority::NAME);
        }
        if self.view.timer_kept.is_some() {
            step(timer::keep(&*sys, None, false), "Timer");
        }
        if self.view.lasso.as_ref().is_some_and(|l| l.resolution > 0) {
            step(lasso::set(&*sys, 0), "Timer in Process Lasso");
        }
        for g in &self.view.games {
            step(games::remove(&*sys, &g.exe), &g.exe);
        }
        for g in cat.hosts.iter().filter(|g| self.view.hosts.get(&g.id) != Some(&Status::Off)) {
            step(hosts::set(&*sys, g, false), &g.title);
        }
        if self.view.plan.as_ref().is_some_and(|p| p.guid != power::BALANCED) {
            emit(Event::Busy { text: "Switching the power plan".into(), done: 0, total: 0 });
            step(power::choose(&*sys, Pick::Balanced), "Power plan");
        }
        let nv_on = |s: &State| matches!(s.status, Status::On | Status::Partial { .. });
        if self.view.nvidia.as_ref().is_ok_and(|nv| nv.values().any(nv_on)) {
            emit(Event::Busy { text: "Resetting the NVIDIA profile".into(), done: 0, total: 0 });
            step(sys.nvidia().and_then(|mut drs| reset_driver(&mut *drs)), "NVIDIA profile");
        }
        self.view.settings.wanted.clear();
        self.view.settings.wanted_nvidia.clear();
        self.view.settings.wanted_priority = None;
        // Windows' driver downloads are back to normal now, so there's nothing left to give back later.
        self.view.settings.driver.held.clear();
        self.save_settings(emit);
        self.log("Undid everything");
        self.look_nvidia();
        finish(worked, problems, Some(format!("Everything is back to the Windows defaults. {worked} things changed.")))
    }
}

fn reset_driver(drs: &mut dyn Drs) -> Res<()> {
    for s in drs.all()?.into_iter().filter(|s| s.changed) {
        drs.reset(s.id).map_err(|e| format!("{}: {e}", s.name))?;
    }
    drs.save()
}

/// Writes driver settings, where `None` means back to the default. Returns how many this driver doesn't know.
fn set_driver(sys: &dyn Sys, list: &[(u32, Option<Value>)]) -> Res<usize> {
    let mut drs = sys.nvidia()?;
    let mut skipped = 0;
    for (id, value) in list {
        match value {
            Some(v) => skipped += usize::from(drs.set(*id, v).is_err()),
            None => drs.reset(*id)?,
        }
    }
    drs.save()?;
    Ok(skipped)
}

/// Turns "3 worked, 1 didn't" into something readable.
fn finish(worked: usize, problems: Vec<String>, good: Option<String>) -> Res<Option<String>> {
    match (problems.len(), worked) {
        (0, _) => Ok(good),
        (1, 0) => Err(problems.into_iter().next().unwrap_or_default()),
        (n, _) => {
            let shown: Vec<String> = problems.into_iter().take(3).collect();
            let more = if n > 3 { format!("\nand {} more", n - 3) } else { String::new() };
            Err(format!("{worked} worked, {n} didn't:\n{}{more}", shown.join("\n")))
        }
    }
}

/// Newest first.
fn history(sys: &dyn Sys) -> Vec<String> {
    let Ok(dir) = sys.data_dir() else { return vec![] };
    let bytes = sys.read_file(&format!(r"{dir}\history.log")).unwrap_or_default();
    String::from_utf8_lossy(&bytes).lines().rev().filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// Starts the background thread. `wake` is called whenever there's something new to draw.
///
/// `online` says whether it may look for updates, if that's turned on.
pub fn start(
    sys: Arc<dyn Sys>,
    cat: Arc<Catalog>,
    online: bool,
    wake: impl Fn() + Clone + Send + 'static,
) -> (Sender<Job>, Receiver<Event>) {
    let (jobs, inbox) = channel::<Job>();
    let (outbox, events) = channel::<Event>();
    std::thread::spawn(move || {
        let (late, wake_late) = (outbox.clone(), wake.clone());
        let mut emit = |e: Event| {
            let _ = outbox.send(e);
            wake();
        };
        // If something goes badly wrong in here, say so instead of leaving a window that does nothing.
        let mut core = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Core::new(sys.clone(), cat))) {
            Ok(core) => core,
            Err(_) => {
                emit(Event::Toast(
                    Level::Bad,
                    "The app couldn't read this PC's settings. Try restarting the PC.".into(),
                ));
                return;
            }
        };
        emit(Event::View(Arc::new(core.view.clone())));
        emit(Event::Idle);
        // In a thread of its own, so a slow connection never holds up a click. If it doesn't work, it doesn't
        // say so: nobody asked.
        if online && !core.view.settings.skip_update_check && !core.view.hw.safe_mode {
            std::thread::spawn(move || {
                update::clean_up(&*sys);
                if let Ok(Some(release)) = update::check(&*sys) {
                    let _ = late.send(Event::Update(release));
                    wake_late();
                }
            });
        }
        while let Ok(job) = inbox.recv() {
            let safe = std::panic::AssertUnwindSafe(|| core.run(job, &mut emit));
            if std::panic::catch_unwind(safe).is_err() {
                emit(Event::Toast(
                    Level::Bad,
                    "That didn't work, and it's the app's fault. Nothing else was touched.".into(),
                ));
                emit(Event::Idle);
            }
        }
    });
    (jobs, events)
}

/// A plain-text summary for bug reports. Has no names, serial numbers or file paths in it.
pub fn report(core: &Core) -> String {
    use std::fmt::Write;
    let v = &core.view;
    let mut out = format!("Latency Optimizer {}\n\n", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "Windows   {} (build {}.{})", v.hw.windows, v.hw.build, v.hw.revision);
    let _ = writeln!(out, "Type      {:?}", v.form);
    let _ = writeln!(out, "CPU       {} ({} cores, {} threads)", v.hw.cpu, v.hw.cores, v.hw.threads);
    let _ = writeln!(out, "Memory    {} GB", v.hw.ram_gb);
    let _ = writeln!(out, "Board     {}", v.hw.board);
    for g in &v.hw.gpus {
        let _ = writeln!(out, "GPU       {} (driver {})", g.name, g.driver_label());
    }
    for n in &v.hw.nics {
        let _ = writeln!(out, "Network   {}", n.name);
    }
    for m in &v.hw.monitors {
        let _ = writeln!(out, "Monitor   {}x{} at {} Hz (up to {})", m.width, m.height, m.hz, m.max_hz);
    }
    let _ = writeln!(out, "\n{} = {}", priority::NAME, v.priority.map_or("not set".into(), |p| format!("0x{p:02X}")));
    let _ = writeln!(out, "Power plan = {}", v.plan.as_ref().map_or("unknown", |p| &p.name));
    let _ = writeln!(out, "Timer kept = {}\n", v.timer_kept.map_or("no".into(), timer::label));
    let word = |s: &Status| match s {
        Status::On => "on".to_string(),
        Status::Off => "off".into(),
        Status::Partial { on, total } => format!("{on} of {total}"),
        Status::Already(_) => "already".into(),
        Status::Blocked(why) | Status::Unknown(why) => format!("- ({why})"),
    };
    for t in &core.cat.tweaks {
        let _ = writeln!(out, "{:<24} {}", t.id, word(&v.status(&t.id)));
    }
    match &v.nvidia {
        Ok(nv) => {
            for (id, s) in nv {
                let _ = writeln!(out, "nvidia/{id:<17} {}", word(&s.status));
            }
        }
        Err(why) => {
            let _ = writeln!(out, "nvidia                   - ({why})");
        }
    }
    out
}

/// Refreshes the copy that scheduled tasks start, if there is one and it's older than this program.
pub fn update_installed_copy(sys: &dyn Sys) {
    if tasks::exists(sys, tasks::TIMER) && sys.file_exists(&tasks::installed_path(sys)) {
        let kept = timer::kept(sys);
        let before = sys.read_file(&tasks::installed_path(sys)).ok();
        if tasks::install_copy(sys).is_ok()
            && sys.read_file(&tasks::installed_path(sys)).ok() != before
            && kept.is_some()
        {
            let _ = tasks::start(sys, tasks::TIMER);
        }
    }
}
