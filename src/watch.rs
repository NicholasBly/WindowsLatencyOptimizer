//! Remembers how every setting was when the app was last open, so it can tell what a Windows update, a
//! driver update or another tool changed since then.

use crate::app::View;
use crate::catalog::Catalog;
use crate::engine::{self, Line, Now, Saved, State, Status};
use crate::games::Game;
use crate::hw::Hardware;
use crate::nvidia::Value;
use crate::reg::Key;
use crate::sys::{Res, Sys};
use crate::{backup, power, priority, timer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Everything the app looks at, the way it was at one moment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    app: String,
    when: String,
    windows: String,
    driver: String,
    tweaks: BTreeMap<String, Was>,
    nvidia: BTreeMap<String, Was>,
    priority: Option<u32>,
    /// The power plan's id and name, but only when it's one of the app's own.
    plan: Option<(String, String)>,
    hosts: BTreeMap<String, bool>,
    games: Vec<Game>,
    /// The timer value held by the app's background copy, and by Process Lasso.
    timer: Option<u32>,
    lasso: Option<u32>,
}

/// One tweak.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Was {
    on: bool,
    lines: Vec<WasLine>,
}

/// One setting of a tweak.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct WasLine {
    what: String,
    key: Option<Key>,
    now: String,
    on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved: Option<Saved>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
}

/// What got changed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum What {
    Tweak(String),
    Nvidia(String),
    Priority,
    Plan,
    Hosts(String),
    Game(String),
    Timer,
    LassoTimer,
}

/// One setting that isn't what it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    pub what: String,
    pub before: String,
    pub now: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub what: What,
    pub title: String,
    pub diffs: Vec<Diff>,
}

/// How to put a tweak back.
pub enum Way {
    /// It was on, so turn it on. That also works when a new driver moved its registry key.
    TurnOn,
    /// It was off or only partly on, so put back exactly these.
    Settings(Vec<Saved>),
    /// The same for NVIDIA settings. `None` means the driver's default.
    Driver(Vec<(u32, Option<Value>)>),
}

fn file(sys: &dyn Sys) -> Res<String> {
    Ok(format!(r"{}\last-seen.json", sys.data_dir()?))
}

fn decided(l: &Line) -> Option<bool> {
    match l.state {
        Now::On => Some(true),
        Now::Off => Some(false),
        _ => None,
    }
}

/// `None` for tweaks that can't be read or don't fit this PC right now. Those keep their old entry, so
/// removing the graphics driver for a moment doesn't make the app forget everything about it.
fn was(state: &State, mut extra: impl FnMut(usize) -> (Option<Saved>, Option<Value>)) -> Option<Was> {
    if matches!(state.status, Status::Blocked(_) | Status::Unknown(_)) {
        return None;
    }
    let lines = state.lines.iter().enumerate().filter_map(|(i, l)| {
        let on = decided(l)?;
        let (saved, value) = extra(i);
        Some(WasLine { what: l.what.clone(), key: l.key.clone(), now: l.now.clone(), on, saved, value })
    });
    Some(Was { on: state.status.is_on(), lines: lines.collect() })
}

impl Was {
    /// The settings that flipped. Other values that moved around but mean the same are left out, because
    /// Windows changes some of those by itself.
    fn compare(&self, now: &Was, same_app: bool) -> Vec<Diff> {
        let mut diffs = Vec::new();
        for l in &now.lines {
            if let Some(old) = self.line(l).filter(|old| old.on != l.on) {
                diffs.push(Diff { what: l.what.clone(), before: old.now.clone(), now: l.now.clone() });
            }
        }
        // A new driver can bring back something that wasn't there, or start over under a new key. After an
        // app update it could also be the tweak itself that's different, so then it doesn't count.
        if diffs.is_empty() && self.on && !now.on && same_app {
            let before = if self.lines.is_empty() { "wasn't there" } else { "set by the tweak" };
            let off = now.lines.iter().filter(|l| !l.on);
            diffs.extend(off.map(|l| Diff { what: l.what.clone(), before: before.into(), now: l.now.clone() }));
        }
        diffs
    }

    fn line(&self, like: &WasLine) -> Option<&WasLine> {
        self.lines.iter().find(|l| l.what == like.what && l.key == like.key)
    }

    /// Assumes a tweak was fully on, for one that was turned on before the app kept this list.
    fn all_on(state: &State) -> Option<Was> {
        let mut was = was(state, |_| (None, None))?;
        was.on = true;
        for l in &mut was.lines {
            if let Some(line) = state.lines.iter().find(|s| s.what == l.what && s.key == l.key) {
                l.now.clone_from(&line.on);
            }
            l.on = true;
        }
        Some(was)
    }
}

impl Seen {
    /// Takes everything in. `v` has to be fresh. `custom` has the driver settings somebody changed.
    pub fn of(sys: &dyn Sys, cat: &Catalog, v: &View, custom: &BTreeMap<u32, Value>) -> Seen {
        let hw = &v.hw;
        let tweaks = cat.tweaks.iter().filter_map(|t| {
            let parts = engine::parts(t, sys, hw);
            let state = v.tweaks.get(&t.id).filter(|s| s.lines.len() == parts.len())?;
            Some((t.id.clone(), was(state, |i| (parts[i].save(sys), None))?))
        });
        let nvidia = v.nvidia.as_ref().ok().into_iter().flat_map(|nv| {
            cat.nvidia.iter().filter_map(|t| {
                let value = |i: usize| t.set.get(i).and_then(|s| custom.get(&s.id)).cloned();
                Some((t.id.clone(), was(nv.get(&t.id)?, |i| (None, value(i)))?))
            })
        });
        Seen {
            app: env!("CARGO_PKG_VERSION").into(),
            when: backup::stamp(sys),
            windows: format!("{}.{}", hw.build, hw.revision),
            driver: driver(hw),
            tweaks: tweaks.collect(),
            nvidia: nvidia.collect(),
            priority: Some(v.priority.unwrap_or(priority::DEFAULT)),
            plan: v
                .plan
                .as_ref()
                .filter(|p| matches!(power::picked(p), Some(power::Pick::Tweaked | power::Pick::PluggedIn)))
                .map(|p| (p.guid.clone(), p.name.clone())),
            hosts: v.hosts.iter().map(|(id, s)| (id.clone(), *s == Status::On)).collect(),
            games: v.games.clone(),
            timer: v.timer_kept,
            lasso: v.lasso.as_ref().map(|l| l.resolution).filter(|r| *r > 0),
        }
    }

    /// `None` the first time, or when the file is damaged.
    pub fn load(sys: &dyn Sys) -> Option<Seen> {
        serde_json::from_slice(&sys.read_file(&file(sys).ok()?).ok()?).ok()
    }

    pub fn save(&self, sys: &dyn Sys) -> Res<()> {
        sys.write_file(&file(sys)?, serde_json::to_string(self).map_err(|e| e.to_string())?.as_bytes())
    }

    /// Version 0.1.0 only kept a list of tweaks that were turned on. Adds those as "was on".
    pub fn add_wanted(&mut self, v: &View) {
        let missing = |list: &BTreeMap<String, Was>, id: &String| !list.contains_key(id);
        for id in v.settings.wanted.iter().filter(|id| missing(&self.tweaks, id)).cloned().collect::<Vec<_>>() {
            if let Some(w) = v.tweaks.get(&id).and_then(Was::all_on) {
                self.tweaks.insert(id, w);
            }
        }
        for id in v.settings.wanted_nvidia.iter().filter(|id| missing(&self.nvidia, id)).cloned().collect::<Vec<_>>() {
            if let Some(w) = v.nvidia.as_ref().ok().and_then(|nv| nv.get(&id)).and_then(Was::all_on) {
                self.nvidia.insert(id, w);
            }
        }
        self.priority = self.priority.or(v.settings.wanted_priority);
    }

    pub fn forget_tweak(&mut self, id: &str) {
        self.tweaks.remove(id);
    }

    /// When this was, like `23 Dec 2026, 07:10`.
    pub fn when(&self) -> String {
        backup::readable(&self.when)
    }

    /// Updates that happened in between and probably did it.
    pub fn updates(&self, now: &Seen) -> Vec<String> {
        let mut out = Vec::new();
        if !self.windows.is_empty() && self.windows != now.windows {
            out.push(format!("Windows was updated from {} to {}.", self.windows, now.windows));
        }
        if !self.driver.is_empty() && !now.driver.is_empty() && self.driver != now.driver {
            out.push(format!("The graphics driver went from {} to {}.", self.driver, now.driver));
        }
        out
    }

    /// What's different now, in the order of the pages.
    pub fn changes(&self, now: &Seen, cat: &Catalog, v: &View) -> Vec<Change> {
        let same_app = self.app == now.app;
        let mut out = Vec::new();
        let mut add = |what: What, title: &str, diffs: Vec<Diff>| {
            if !diffs.is_empty() {
                out.push(Change { what, title: title.into(), diffs });
            }
        };
        let one = |what: &str, before: String, now: String| vec![Diff { what: what.into(), before, now }];

        if let (Some(a), Some(b)) = (self.priority, now.priority)
            && a != b
        {
            let hex = |v: u32| format!("{v:02X}");
            add(What::Priority, priority::NAME, one("Value", hex(a), hex(b)));
        }
        for t in &cat.tweaks {
            if let (Some(a), Some(b)) = (self.tweaks.get(&t.id), now.tweaks.get(&t.id)) {
                // Something you turned on here that only shows up as on after a restart.
                if b.on && v.settings.wanted.contains(&t.id) {
                    continue;
                }
                add(What::Tweak(t.id.clone()), &t.title, a.compare(b, same_app));
            }
        }
        for t in &cat.nvidia {
            if let (Some(a), Some(b)) = (self.nvidia.get(&t.id), now.nvidia.get(&t.id)) {
                add(What::Nvidia(t.id.clone()), &t.title, a.compare(b, same_app));
            }
        }
        if self.timer.is_some() && now.timer != self.timer {
            let label = |t: Option<u32>| t.map_or("off".into(), timer::label);
            add(What::Timer, "Timer resolution", one("Kept at", label(self.timer), label(now.timer)));
        }
        if self.lasso.is_some() && v.lasso.is_some() && now.lasso != self.lasso {
            let label = |t: Option<u32>| t.map_or("off".into(), timer::label);
            add(
                What::LassoTimer,
                "Timer resolution in Process Lasso",
                one("Set to", label(self.lasso), label(now.lasso)),
            );
        }
        // Process Lasso switches plans by itself while you play, so then it says nothing.
        if let (Some(old), None, None) = (&self.plan, &now.plan, &v.lasso) {
            let current = v.plan.as_ref().map(|p| p.name.clone()).unwrap_or_default();
            add(What::Plan, "Power plan", one("Active plan", old.1.clone(), current));
        }
        for g in &cat.hosts {
            if let (Some(a), Some(b)) = (self.hosts.get(&g.id), now.hosts.get(&g.id))
                && a != b
            {
                let word = |on: bool| if on { "blocked".to_string() } else { "not blocked".into() };
                add(What::Hosts(g.id.clone()), &g.title, one("Hosts file", word(*a), word(*b)));
            }
        }
        let find = |list: &[Game], exe: &str| list.iter().find(|g| g.exe.eq_ignore_ascii_case(exe)).cloned();
        let mut names: Vec<&String> = self.games.iter().chain(&now.games).map(|g| &g.exe).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup_by_key(|n| n.to_lowercase());
        for exe in names {
            let (a, b) = (find(&self.games, exe), find(&now.games, exe));
            let level = |g: &Option<Game>| g.as_ref().map(|g| (g.cpu, g.io));
            if level(&a) != level(&b) {
                let word = |g: Option<Game>| g.map_or("normal".into(), |g| g.describe());
                add(What::Game(exe.clone()), exe, one("Priority", word(a), word(b)));
            }
        }
        out
    }

    /// Brings one thing up to date.
    pub fn accept(&mut self, what: &What, now: &Seen) {
        fn copy<T: Clone>(to: &mut BTreeMap<String, T>, from: &BTreeMap<String, T>, id: &str) {
            if let Some(v) = from.get(id) {
                to.insert(id.into(), v.clone());
            }
        }
        match what {
            What::Tweak(id) => copy(&mut self.tweaks, &now.tweaks, id),
            What::Nvidia(id) => copy(&mut self.nvidia, &now.nvidia, id),
            What::Priority => self.priority = now.priority,
            What::Plan => self.plan.clone_from(&now.plan),
            What::Hosts(id) => copy(&mut self.hosts, &now.hosts, id),
            What::Game(exe) => {
                self.games.retain(|g| !g.exe.eq_ignore_ascii_case(exe));
                self.games.extend(now.games.iter().filter(|g| g.exe.eq_ignore_ascii_case(exe)).cloned());
            }
            What::Timer => self.timer = now.timer,
            What::LassoTimer => self.lasso = now.lasso,
        }
    }

    /// Brings everything up to date that isn't in `open`, the list that's still waiting for an answer.
    pub fn catch_up(&mut self, now: &Seen, open: &[Change]) {
        let mut fresh = now.clone();
        // What can't be read right now keeps its old entry.
        for (id, w) in &self.tweaks {
            fresh.tweaks.entry(id.clone()).or_insert_with(|| w.clone());
        }
        for (id, w) in &self.nvidia {
            fresh.nvidia.entry(id.clone()).or_insert_with(|| w.clone());
        }
        for c in open {
            fresh.accept(&c.what, self);
        }
        if !open.is_empty() {
            // The banner says since when and what got updated, so those stay until it's dealt with.
            (fresh.when, fresh.windows, fresh.driver) = (self.when.clone(), self.windows.clone(), self.driver.clone());
            fresh.app.clone_from(&self.app);
        }
        *self = fresh;
    }

    /// Everything the app itself just changed isn't news.
    pub fn accept_own(&mut self, before: &Seen, after: &Seen) {
        let differs = |a: &BTreeMap<String, Was>, b: &BTreeMap<String, Was>| -> Vec<String> {
            b.iter().filter(|(id, w)| a.get(*id) != Some(w)).map(|(id, _)| id.clone()).collect()
        };
        let mut own: Vec<What> = differs(&before.tweaks, &after.tweaks).into_iter().map(What::Tweak).collect();
        own.extend(differs(&before.nvidia, &after.nvidia).into_iter().map(What::Nvidia));
        own.extend(
            after
                .hosts
                .iter()
                .filter(|(id, b)| before.hosts.get(*id) != Some(b))
                .map(|(id, _)| What::Hosts(id.clone())),
        );
        let games = before.games.iter().chain(&after.games);
        own.extend(
            games.filter(|g| !(before.games.contains(g) && after.games.contains(g))).map(|g| What::Game(g.exe.clone())),
        );
        for (what, changed) in [
            (What::Priority, before.priority != after.priority),
            (What::Plan, before.plan != after.plan),
            (What::Timer, before.timer != after.timer),
            (What::LassoTimer, before.lasso != after.lasso),
        ] {
            own.extend(changed.then_some(what));
        }
        for what in &own {
            self.accept(what, after);
        }
    }

    // ───────────── putting things back ─────────────

    pub fn way(&self, what: &What, now: &Seen, cat: &Catalog) -> Option<Way> {
        let flipped = |was: &Was, now: &Was| -> Vec<WasLine> {
            now.lines.iter().filter_map(|l| was.line(l).filter(|o| o.on != l.on).cloned()).collect()
        };
        match what {
            What::Tweak(id) => {
                let was = self.tweaks.get(id)?;
                if was.on {
                    return Some(Way::TurnOn);
                }
                let list = flipped(was, now.tweaks.get(id)?);
                Some(Way::Settings(list.into_iter().filter_map(|l| l.saved).collect()))
            }
            What::Nvidia(id) => {
                let was = self.nvidia.get(id)?;
                if was.on {
                    return Some(Way::TurnOn);
                }
                let sets = &cat.nvidia.iter().find(|t| t.id == *id)?.set;
                let list = flipped(was, now.nvidia.get(id)?);
                let number = |l: &WasLine| sets.iter().find(|s| s.name == l.what).map(|s| s.id);
                Some(Way::Driver(list.into_iter().filter_map(|l| Some((number(&l)?, l.value))).collect()))
            }
            _ => None,
        }
    }

    pub fn priority(&self) -> Option<u32> {
        self.priority
    }

    pub fn plan(&self) -> Option<power::Plan> {
        self.plan.clone().map(|(guid, name)| power::Plan { guid, name })
    }

    pub fn blocked(&self, group: &str) -> bool {
        self.hosts.get(group).copied().unwrap_or(false)
    }

    pub fn game(&self, exe: &str) -> Option<&Game> {
        self.games.iter().find(|g| g.exe.eq_ignore_ascii_case(exe))
    }

    pub fn timer(&self) -> Option<u32> {
        self.timer
    }

    pub fn lasso(&self) -> Option<u32> {
        self.lasso
    }
}

fn driver(hw: &Hardware) -> String {
    hw.nvidia().filter(|g| g.driver_number() > 0.0).map(|g| g.driver_label()).unwrap_or_default()
}
