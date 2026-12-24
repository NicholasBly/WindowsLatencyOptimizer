//! The pages with switches, plus the priority picker, timer tool, game list, power plans and the
//! list of blocked sites.

use super::changed::changed_pill;
use super::theme::{self, *};
use super::widgets::*;
use super::{App, Popup, Tab};
use crate::app::{Job, LIMIT_NVPSTATE, View};
use crate::catalog::{ActionKind, Form, Page, Proof, Restart, Risk, Tweak};
use crate::engine::{State, Status};
use crate::games;
use crate::hw::Vendor;
use crate::power::{self, Pick};
use crate::priority::{self, Choice, Turns};
use crate::timer;
use crate::watch::What;
use egui::{Align, Align2, CornerRadius, CursorIcon, Layout, Rect, RichText, Sense, StrokeKind, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

fn about(page: Page, card: Vendor) -> &'static str {
    match page {
        Page::Latency => {
            "How Windows shares out the CPU and keeps time. Win32PrioritySeparation is the one you'll feel the most."
        }
        Page::Input => {
            "Mouse and keyboard settings that live in Windows. The ones saved on the mouse itself are under Guided steps."
        }
        Page::Graphics => match card {
            Vendor::Amd => "Windows' side of your graphics card. AMD's own settings are at the bottom of this page.",
            Vendor::Intel => "Windows' side of your graphics card.",
            _ => "Windows' side of your graphics card. The driver's own options are on the NVIDIA profile page.",
        },
        Page::Gaming => "Game Mode, Game Bar and everything Xbox.",
        Page::Power => "Keeps your hardware awake so nothing has to wake up mid-game. Uses more power.",
        Page::Memory => {
            "Memory tweaks are safe with enough RAM. The security ones are a real trade, so read them first."
        }
        Page::Network => "These help most on a wired connection.",
        Page::Windows => "Less tracking and fewer programs running behind your game.",
        Page::Legacy => {
            "These are in the repo, but Windows 11 doesn't seem to read them. They do no harm. Turn one off to remove it."
        }
    }
}

/// Guided steps worth pointing to from each page.
fn related(page: Page) -> &'static [&'static str] {
    match page {
        Page::Latency => &["bios", "affinity", "process-lasso"],
        Page::Input => &["mouse", "controller"],
        Page::Graphics => &["amd-settings", "monitor", "after-driver"],
        Page::Gaming => &["process-lasso"],
        Page::Power => &["bios"],
        Page::Windows => &["shutup10", "wpd", "privacy-sexy", "winutil", "discord"],
        _ => &[],
    }
}

impl App {
    pub(super) fn tweak_page(&mut self, ui: &mut Ui, v: &View, page: Page) {
        page_header(ui, page.title(), about(page, v.hw.card_maker()));
        match page {
            Page::Latency => self.priority_box(ui, v),
            Page::Power => self.plan_box(ui, v),
            Page::Legacy => self.legacy_button(ui, v),
            _ => {}
        }
        let cat = self.cat.clone();
        let mut sections: Vec<&str> = Vec::new();
        for t in cat.tweaks.iter().filter(|t| t.page == page) {
            if !sections.contains(&t.section.as_str()) {
                sections.push(&t.section);
            }
        }
        for section in sections {
            let rows: Vec<&Tweak> = cat.tweaks.iter().filter(|t| t.page == page && t.section == section).collect();
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong(section));
                });
                for t in rows {
                    self.tweak_row(ui, v, t);
                }
            });
            if page == Page::Latency && section == "Timers" {
                self.timer_box(ui, v);
            }
        }
        match page {
            Page::Latency => self.games_box(ui, v),
            Page::Windows => self.hosts_box(ui, v),
            _ => {}
        }
        let guides: Vec<_> = related(page)
            .iter()
            .filter_map(|id| cat.guides.iter().find(|g| g.id == *id))
            .filter(|g| g.needs.iter().all(|n| v.facts.has(n)))
            .collect();
        if !guides.is_empty() {
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong("Steps you do yourself"));
                });
                for g in guides {
                    self.guide_row(ui, v, g);
                }
            });
        }
    }

    pub(super) fn tweak_row(&mut self, ui: &mut Ui, v: &View, t: &Tweak) {
        let state =
            v.tweaks.get(&t.id).cloned().unwrap_or(State { status: Status::Unknown(String::new()), lines: vec![] });
        let open = self.open.contains(&t.id);
        let start = ui.cursor().min;
        row(ui, |ui| {
            split(
                ui,
                170.0,
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(strong(&t.title));
                        risk_label(ui, t.risk);
                        changed_pill(ui, v, &What::Tweak(t.id.clone()));
                        if t.is_extra() {
                            pill(ui, "Extra", FAINT).on_hover_text("Not in the repo. Added because it fits.");
                        }
                    });
                    ui.add(egui::Label::new(muted(&t.summary)).wrap());
                    if let Status::Partial { on, total } = state.status {
                        let text = format!("{on} of {total} settings are on. Click the switch to finish it.");
                        ui.add(egui::Label::new(RichText::new(text).font(body(13.0)).color(AMBER)).wrap());
                    }
                },
                |ui| {
                    self.switch(ui, v, t, &state.status);
                    ui.add_space(2.0);
                    if expander(ui, open, &t.title) {
                        toggle_set(&mut self.open, &t.id);
                    }
                },
            );
            let limiter = t.id == "gpu-pstates" && (state.status.is_on() || open || self.pending.contains_key(&t.id));
            if limiter {
                ui.add_space(10.0);
                self.limiter_note(ui, v);
            }
            if open {
                ui.add_space(12.0);
                self.details(ui, t, &state);
            }
        });
        let end = pos2(ui.max_rect().right(), ui.cursor().min.y);
        self.mark_found(ui, &t.id, Rect::from_min_max(start, end));
    }

    fn switch(&mut self, ui: &mut Ui, v: &View, t: &Tweak, status: &Status) {
        match status {
            Status::Already(why) => {
                ui.add_enabled_ui(false, |ui| eye_switch(ui, Eye::Open, false, &t.title)).response.on_hover_text(why);
                side_text(ui, "Already set", MUTED);
            }
            Status::Blocked(why) => {
                side_text(ui, short_reason(why), FAINT).on_hover_text(why);
            }
            Status::Unknown(why) => {
                side_text(ui, "Can't tell", AMBER).on_hover_text(why);
            }
            _ => {
                let waiting = self.pending.get(&t.id).copied();
                let eye = match waiting {
                    Some(true) => Eye::Open,
                    Some(false) => Eye::Closed,
                    None => eye_for(status),
                };
                let r = eye_switch(ui, eye, waiting.is_some(), &t.title);
                let default = if status.is_on() == t.default_on { " This is the Windows default." } else { "" };
                let hint = match status {
                    Status::On if !t.default_on => "On. Click to go back to the Windows default.".to_string(),
                    Status::On => format!("On.{default}"),
                    Status::Off => format!("Off.{default}"),
                    _ => "Partly on. Click to turn on the rest.".into(),
                };
                if r.on_hover_text(hint).clicked() && waiting.is_none() {
                    self.flip(v, t, *status != Status::On);
                }
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, t: &Tweak, state: &State) {
        egui::Frame::new().fill(SIDEBAR).corner_radius(RADIUS).inner_margin(14.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(key) = changes(ui, state, if t.default_on { "Turned off" } else { "Windows default" }) {
                self.send(Job::Regedit(key));
            }
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.add_space(8.0);
            if let Some(w) = t.warning_text() {
                let color = if t.risk == Risk::Expert { RED } else { AMBER };
                note_in(ui, icon::WARNING, w, color, TEXT);
            }
            for n in &t.notes {
                note(ui, icon::INFO, n);
            }
            if t.default_on {
                note(ui, icon::INFO, "Windows ships with this on.");
            }
            match t.restart {
                Restart::None => note(ui, icon::LIGHTNING, "Works right away."),
                Restart::Signout => note(ui, icon::POWER, "Kicks in after you sign out and back in."),
                Restart::Reboot => note(ui, icon::POWER, "Kicks in after a restart."),
            }
            let proof = match t.proof {
                Proof::Documented => "Documented by Microsoft or NVIDIA.",
                Proof::Confirmed => "Checked by testing or by looking at how Windows uses it.",
                Proof::Community => "A community tip. The effect is hard to measure.",
                Proof::None => "Windows 11 doesn't appear to read this.",
            };
            let from = if t.is_extra() { "Not in the repo.".to_string() } else { format!("From \"{}\".", t.from) };
            note(ui, icon::SEAL_CHECK, &format!("{proof} {from}"));
        });
    }

    /// The other half of the "disable P-States" tweak.
    fn limiter_note(&mut self, ui: &mut Ui, v: &View) {
        callout(ui, icon::THERMOMETER_COLD, BLUE, |ui| {
            ui.label(strong("Use limit-nvpstate with this"));
            let mut text = String::from(
                "With P-States off, your GPU never slows down, not even on the desktop. Nicholas's limit-nvpstate fork keeps it cool \
                 and quiet, and only lets it run at full speed while one of your games is in front. Add your games to its list and \
                 turn on File > Add To Startup.",
            );
            if v.hw.monitors.len() > 1 {
                text += " You have more than one monitor: if one goes black or shows stripes after a game, turn on Options > Reset \
                         Displays After Limiting.";
            }
            ui.add(egui::Label::new(muted(text)).wrap());
            if button(ui, icon::DOWNLOAD_SIMPLE, "Get limit-nvpstate", Look::Plain).clicked() {
                self.send(Job::Do(ActionKind::Open(LIMIT_NVPSTATE.into())));
            }
        });
    }

    fn legacy_button(&mut self, ui: &mut Ui, v: &View) {
        let on: Vec<(String, bool)> = self
            .cat
            .tweaks
            .iter()
            .filter(|t| t.page == Page::Legacy)
            .filter(|t| matches!(v.status(&t.id), Status::On | Status::Partial { .. }))
            .map(|t| (t.id.clone(), false))
            .collect();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!on.is_empty(), |ui| {
                if button(ui, icon::BROOM, "Remove all of these", Look::Plain).clicked() {
                    self.send(Job::Set(on.clone()));
                }
            });
            let text = match on.len() {
                0 => "None of them are on this PC.".to_string(),
                1 => "1 is on this PC.".into(),
                n => format!("{n} are on this PC."),
            };
            ui.label(muted(text));
        });
        ui.add_space(16.0);
    }

    // ───────────── Win32PrioritySeparation ─────────────

    fn priority_box(&mut self, ui: &mut Ui, v: &View) {
        let build = v.hw.build;
        let now = v.priority.unwrap_or(priority::DEFAULT);
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong(priority::NAME));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if now != priority::DEFAULT && link(ui, "Back to Windows default").clicked() {
                        self.send(Job::Priority(priority::DEFAULT));
                    }
                });
            });
            row(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let text = "Sets how long each program gets the CPU before it's the next one's turn, and how much extra your game \
                                gets. It changes instantly, so leave your game open, switch values and see what feels best.";
                ui.add(egui::Label::new(muted(text)).wrap());
                ui.add_space(2.0);

                let listed = priority::CHOICES.iter().any(|c| c.value == now && c.main);
                if !listed && !self.more_values {
                    // Never hide the value that's active.
                    self.more_values = priority::CHOICES.iter().any(|c| c.value == now);
                }
                let show: Vec<&Choice> = priority::CHOICES.iter().filter(|c| c.main || self.more_values).collect();
                let gap = 10.0;
                let columns = if ui.available_width() > 760.0 { 4 } else { 3 };
                let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
                for line in show.chunks(columns) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for c in line {
                            if tile(ui, c, build, width, c.value == now) {
                                self.send(Job::Priority(c.value));
                            }
                        }
                    });
                }
                if !priority::CHOICES.iter().any(|c| c.value == now) {
                    let text = format!("Right now it's {now:02X}: {}.", priority::decode(now).sentence());
                    ui.label(RichText::new(text).font(body(13.0)).color(EYE));
                }
                ui.horizontal(|ui| {
                    let label = if self.more_values { "Fewer values" } else { "More values" };
                    if button(ui, "", label, Look::Quiet).clicked() {
                        self.more_values = !self.more_values;
                    }
                    ui.add_space(8.0);
                    ui.label(muted("Your own, in hex"));
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.hex).font(mono(13.0)).desired_width(52.0).char_limit(4),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (button(ui, "", "Set", Look::Plain).clicked() || enter) && !self.hex.trim().is_empty() {
                        match priority::parse_hex(&self.hex) {
                            Ok(value) => {
                                self.hex_problem = None;
                                self.hex.clear();
                                self.send(Job::Priority(value));
                            }
                            Err(e) => self.hex_problem = Some(e),
                        }
                    }
                    if let Some(p) = &self.hex_problem {
                        ui.label(RichText::new(p).font(body(13.0)).color(RED));
                    }
                });
                let twins = priority::twins(now, build);
                if !twins.is_empty() && build >= 26100 {
                    let names: Vec<String> = twins.iter().map(|t| format!("{t:02X}")).collect();
                    let text = format!(
                        "On your version of Windows, {now:02X} works the same as {}. Since 24H2, Windows picks the turn length itself \
                             for all of those. To feel a real difference, compare 2A with 1A.",
                        join(&names)
                    );
                    note(ui, icon::INFO, &text);
                }
                note(ui, icon::LIGHTBULB, priority::advice(v.hw.strong_cpu()));
            });
        });
    }

    // ───────────── timer ─────────────

    /// Uses Process Lasso when it's there, after saying what's about to happen to its settings.
    pub(super) fn keep_timer(&mut self, v: &View, value: Option<u32>) {
        let lasso = match &v.lasso {
            Some(l) if v.timer_kept.is_none() => l,
            _ => return self.send(Job::KeepTimer(value)),
        };
        let open = if lasso.open {
            "\n\nProcess Lasso is open right now, maybe only as an icon by the clock. Exit it there first, or it will undo this."
        } else {
            ""
        };
        self.popup = Some(match value {
            Some(value) => Popup::Confirm {
                title: "Let Process Lasso hold the timer?".into(),
                text: format!(
                    "You already run Process Lasso, so nothing extra has to start with Windows. The app saves a copy of its settings \
                     file, then changes this one line in it:\n\nSetTimerResolutionAtStartup={value} ({})\n{}\n\nIt starts working \
                     after a restart. This needs Process Lasso Pro. The free version only does it during the trial, so pick the \
                     startup task if you have that one.{open}",
                    timer::label(value),
                    lasso.file
                ),
                yes: "Change Process Lasso",
                danger: false,
                other: Some(("Use a startup task", Job::KeepTimer(Some(value)))),
                job: Job::LassoTimer(value),
            },
            None => Popup::Confirm {
                title: "Stop holding the timer?".into(),
                text: format!(
                    "The app sets SetTimerResolutionAtStartup back to 0 in Process Lasso's settings file, which means off:\n\n{}\n\n\
                     The timer goes back to normal after a restart.{open}",
                    lasso.file
                ),
                yes: "Turn it off",
                danger: false,
                other: None,
                job: Job::LassoTimer(0),
            },
        });
    }

    fn timer_box(&mut self, ui: &mut Ui, v: &View) {
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Timer resolution"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((_, _, now)) = v.timer {
                        ui.label(muted(format!("Right now {}", timer::label(now))));
                    }
                });
            });
            row(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                split(
                    ui,
                    190.0,
                    |ui| {
                        ui.label(strong("Find the best value for your PC"));
                        let text = "Windows can check its clock every 0.5 ms, but on most PCs a slightly higher number is steadier. \
                                        This tries 0.500 to 0.520 and times a 1 ms wait at each one. Close your games first.";
                        ui.add(egui::Label::new(muted(text)).wrap());
                    },
                    |ui| {
                        ui.add_enabled_ui(self.busy.is_none(), |ui| {
                            if button(ui, icon::TIMER, "Find my best value", Look::Plain).clicked() {
                                self.send(Job::FindTimer);
                            }
                        });
                    },
                );
                if !self.scores.is_empty() {
                    ui.add_space(4.0);
                    timer_chart(ui, &self.scores, &mut self.timer_pick);
                    if let Some(best) = timer::best(&self.scores) {
                        let text = format!(
                            "{} is the best on your PC. A 1 ms wait takes {:.3} ms there.",
                            timer::label(best.resolution),
                            best.average
                        );
                        ui.label(theme::text(text));
                    }
                }
            });
            row(ui, |ui| {
                split(
                    ui,
                    250.0,
                    |ui| {
                        ui.label(strong("Keep it set, also after a restart"));
                        let by_lasso = v.timer_kept.is_none() && v.lasso.is_some();
                        let text = match (by_lasso, v.timer_set(), v.form) {
                            (true, Some(value), _) => {
                                format!("Process Lasso sets it to {} when Windows starts.", timer::label(value))
                            }
                            (true, None, _) => {
                                "You have Process Lasso, which can do this by itself. The app shows you what it \
                                                changes first."
                                    .into()
                            }
                            (false, _, Form::Laptop) => {
                                "A tiny copy of this app starts with Windows and holds the timer. It lets go \
                                                         while you're on battery."
                                    .into()
                            }
                            _ => {
                                "A tiny copy of this app starts with Windows and holds the timer. It does nothing else."
                                    .to_string()
                            }
                        };
                        ui.add(egui::Label::new(muted(text)).wrap());
                    },
                    |ui| {
                        let kept = v.timer_set();
                        let on = kept.is_some();
                        if eye_switch(ui, if on { Eye::Open } else { Eye::Closed }, false, "Keep the timer set")
                            .clicked()
                        {
                            self.keep_timer(v, (!on).then_some(self.timer_pick));
                        }
                        ui.add_space(8.0);
                        let mut ms = f64::from(self.timer_pick) / 10_000.0;
                        let drag =
                            egui::DragValue::new(&mut ms).range(0.5..=1.0).speed(0.001).fixed_decimals(3).suffix(" ms");
                        if ui.add(drag).on_hover_text("Drag it, or click to type").changed() {
                            self.timer_pick = (ms * 10_000.0).round() as u32;
                        }
                        if kept.is_some_and(|k| k != self.timer_pick) && button(ui, "", "Update", Look::Quiet).clicked()
                        {
                            self.keep_timer(v, Some(self.timer_pick));
                        }
                    },
                );
                let lasso_value = v.lasso.as_ref().map_or(0, |l| l.resolution);
                // Windows never goes slower than what a program asked for, so this means nothing asked.
                let not_there = v.timer.is_some_and(|(_, _, now)| now > lasso_value + 100);
                if v.timer_kept.is_none() && lasso_value > 0 && not_there {
                    ui.add_space(8.0);
                    callout(ui, icon::INFO, BLUE, |ui| {
                        let text = "Process Lasso isn't holding the timer right now. That's normal until you restart. If it stays like \
                                    this, you probably have the free version, which only does this during its trial.";
                        ui.add(egui::Label::new(theme::text(text)).wrap());
                        if button(ui, "", "Use a startup task instead", Look::Plain).clicked() {
                            self.send(Job::KeepTimer(Some(self.timer_pick)));
                        }
                    });
                }
                if v.timer_set().is_some() && !v.is_on("global-timer") {
                    ui.add_space(8.0);
                    callout(ui, icon::WARNING, AMBER, |ui| {
                        let text = "Your games won't notice this yet. Turn on \"Let one program set the timer for the whole PC\" above.";
                        ui.add(egui::Label::new(theme::text(text)).wrap());
                    });
                }
            });
        });
    }

    // ───────────── games ─────────────

    fn games_box(&mut self, ui: &mut Ui, v: &View) {
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Games that start with high priority"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if link(ui, "Pick a file").clicked() {
                        self.send(Job::PickGame);
                    }
                });
            });
            for g in &v.games {
                row(ui, |ui| {
                    split(
                        ui,
                        120.0,
                        |ui| {
                            ui.label(RichText::new(&g.exe).font(mono(13.0)).color(TEXT));
                            ui.label(muted(format!("Priority: {}", g.describe())));
                        },
                        |ui| {
                            if button(ui, icon::TRASH, "Remove", Look::Quiet).clicked() {
                                self.send(Job::RemoveGame(g.exe.clone()));
                            }
                        },
                    );
                });
            }
            row(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 9.0;
                let text = "Windows gives these more CPU time and faster disk access than everything else. It's the same as setting \
                                \"Always high\" in Process Lasso.";
                ui.add(egui::Label::new(muted(text)).wrap());
                ui.horizontal_wrapped(|ui| {
                    for p in &games::PRESETS {
                        let there = |f: &str| v.games.iter().any(|g| g.exe.eq_ignore_ascii_case(f));
                        if p.files.iter().all(|(f, _)| there(f)) {
                            continue;
                        }
                        if button(ui, icon::PLUS, p.title, Look::Plain).clicked() {
                            for (exe, cpu) in p.files {
                                self.send(Job::AddGame { exe: (*exe).into(), cpu: *cpu });
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(muted("Or type its file name"));
                    let hint = RichText::new("MyGame.exe").color(FAINT);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.game)
                            .hint_text(hint)
                            .font(mono(13.0))
                            .desired_width(230.0),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (button(ui, "", "Add", Look::Plain).clicked() || enter) && !self.game.trim().is_empty() {
                        let exe = std::mem::take(&mut self.game);
                        self.send(Job::AddGame { exe, cpu: true });
                    }
                });
                note(
                    ui,
                    icon::INFO,
                    "This is a Windows setting and doesn't touch the game's files, but every anti-cheat has its own rules.",
                );
            });
        });
    }

    // ───────────── power plan ─────────────

    fn plan_box(&mut self, ui: &mut Ui, v: &View) {
        let now = v.plan.as_ref();
        let picked = now.and_then(power::picked);
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Power plan"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(p) = now.filter(|_| picked.is_none()) {
                        ui.label(muted(format!("Right now \"{}\"", p.name)));
                    }
                });
            });
            let options = [
                (Pick::Balanced, "Balanced", "Windows default. Slows the CPU down when there's nothing to do.", ""),
                (
                    Pick::Tweaked,
                    "TweakedBitsum",
                    "Bitsum Highest Performance, tweaked by Nicholas. Every core stays awake and at full speed.",
                    if v.form == Form::Desktop { "Best for desktops" } else { "" },
                ),
                (
                    Pick::PluggedIn,
                    "Low latency when plugged in",
                    "Balanced on battery. Plugged in, all cores stay awake and USB and PCIe stop sleeping.",
                    if v.form == Form::Laptop { "Best for laptops" } else { "" },
                ),
            ];
            for (pick, name, text, best) in options {
                let on = picked == Some(pick);
                row(ui, |ui| {
                    split(
                        ui,
                        130.0,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.label(strong(name));
                                if !best.is_empty() {
                                    pill(ui, best, CYAN);
                                }
                            });
                            ui.add(egui::Label::new(muted(text)).wrap());
                        },
                        |ui| {
                            if on {
                                side_text(ui, &format!("{}  In use", icon::CHECK), CYAN);
                            } else if button(ui, "", "Use this", Look::Plain).clicked() {
                                if pick == Pick::Tweaked && v.form == Form::Laptop {
                                    self.popup = Some(Popup::Confirm {
                                            title: "Use TweakedBitsum on a laptop?".into(),
                                            text: "It keeps the CPU at full speed on battery too. Expect heat, fan noise and a \
                                                   battery that empties fast."
                                                .into(),
                                            yes: "Use it anyway",
                                            danger: false,
                                            other: None,
                                            job: Job::Plan(pick),
                                        });
                                } else {
                                    self.send(Job::Plan(pick));
                                }
                            }
                        },
                    );
                });
            }
        });
    }

    // ───────────── blocked sites ─────────────

    fn hosts_box(&mut self, ui: &mut Ui, v: &View) {
        let cat = self.cat.clone();
        let all = |block: bool| -> Vec<(String, bool)> {
            let done = if block { Status::On } else { Status::Off };
            cat.hosts.iter().filter(|g| v.hosts.get(&g.id) != Some(&done)).map(|g| (g.id.clone(), block)).collect()
        };
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Block tracking servers"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let any_on = v.hosts.values().any(|s| *s != Status::Off);
                    if any_on && link(ui, "Unblock all").clicked() {
                        self.send(Job::Hosts(all(false)));
                    }
                    if v.hosts.values().any(|s| *s != Status::On) {
                        ui.add_space(6.0);
                        if link(ui, "Block all").clicked() {
                            self.send(Job::Hosts(all(true)));
                        }
                    }
                });
            });
            row(ui, |ui| {
                let text = "Adds lines to Windows' hosts file so these addresses go nowhere. Windows Defender sometimes flags that \
                                file and puts the old one back. If you get that alert, this is why.";
                ui.add(egui::Label::new(muted(text)).wrap());
            });
            for g in &cat.hosts {
                let status = v.hosts.get(&g.id).cloned().unwrap_or(Status::Off);
                let id = format!("hosts-{}", g.id);
                let open = self.open.contains(&id);
                row(ui, |ui| {
                    split(
                        ui,
                        110.0,
                        |ui| {
                            ui.label(strong(&g.title));
                            if let Some(n) = &g.note {
                                ui.add(egui::Label::new(muted(n)).wrap());
                            }
                            if let Status::Partial { on, total } = status {
                                ui.label(
                                    RichText::new(format!("{on} of {total} blocked")).font(body(13.0)).color(AMBER),
                                );
                            }
                        },
                        |ui| {
                            if eye_switch(ui, eye_for(&status), false, &g.title).clicked() {
                                self.send(Job::Hosts(vec![(g.id.clone(), status != Status::On)]));
                            }
                            ui.add_space(2.0);
                            if expander(ui, open, &g.title) {
                                toggle_set(&mut self.open, &id);
                            }
                        },
                    );
                    if open {
                        ui.add_space(6.0);
                        for h in &g.hosts {
                            ui.label(code(h.as_str()));
                        }
                    }
                });
            }
        });
    }

    /// Where a tweak lives, so other pages can link to it.
    pub(super) fn tab_of(&self, id: &str) -> Option<Tab> {
        self.cat.tweak(id).map(|t| Tab::Tweaks(t.page))
    }
}

pub(super) fn toggle_set(set: &mut std::collections::HashSet<String>, id: &str) {
    if !set.remove(id) {
        set.insert(id.to_string());
    }
}

pub(super) fn risk_label(ui: &mut Ui, risk: Risk) {
    match risk {
        Risk::Safe => {}
        Risk::Care => {
            dot(ui, AMBER, "Read first")
                .on_hover_text("Fine for most people, but it can change how something works. Open the details.");
        }
        Risk::Expert => {
            dot(ui, RED, "Expert only").on_hover_text("Trades safety or stability for speed. Never turned on for you.");
        }
    }
}

/// A line of small text with an icon in front.
pub(super) fn note(ui: &mut Ui, sign: &str, text: &str) {
    note_in(ui, sign, text, BLUE, MUTED);
}

fn note_in(ui: &mut Ui, sign: &str, text: &str, sign_color: egui::Color32, text_color: egui::Color32) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.label(RichText::new(sign).font(body(14.0)).color(sign_color));
        ui.add(egui::Label::new(RichText::new(text).font(body(12.5)).color(text_color)).wrap());
    });
}

fn short_reason(why: &str) -> &str {
    match why {
        "Needs an NVIDIA graphics card" => "NVIDIA only",
        "Your version of Windows doesn't have this" => "Newer Windows only",
        "Microsoft Office isn't installed" => "Office not found",
        "Discord isn't installed" => "Discord not found",
        "No Ethernet adapter found" => "No Ethernet",
        _ => "Not on this PC",
    }
}

fn join(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// One Win32PrioritySeparation value. The two bars show whose turn is how long.
fn tile(ui: &mut Ui, c: &Choice, build: u32, width: f32, on: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(width, 126.0), Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, format!("{:02X}, {}", c.value, c.title))
    });
    let hot = r.hovered() || r.has_focus();
    let p = ui.painter();
    let (fill, edge) = match (on, hot) {
        (true, _) => (FUR, CYAN),
        (_, true) => (HOVER, BLUE),
        _ => (HEADER, BORDER),
    };
    p.rect(rect, RADIUS, fill, stroke(if on { 1.5 } else { 1.0 }, edge), StrokeKind::Inside);
    let left = rect.left() + 13.0;
    let value = p.text(
        pos2(left, rect.top() + 10.0),
        Align2::LEFT_TOP,
        format!("{:02X}", c.value),
        mono(21.0),
        if on { EYE } else { TEXT },
    );
    if on {
        p.text(pos2(rect.right() - 12.0, value.center().y), Align2::RIGHT_CENTER, icon::CHECK_CIRCLE, body(18.0), EYE);
    }
    let wrap = width - 26.0;
    let name = p.layout(c.title.into(), bold(12.5), TEXT, wrap);
    p.galley(pos2(left, rect.top() + 39.0), name, TEXT);

    let turns = priority::decode(c.value).turns(build);
    let top = rect.top() + 82.0;
    let bar = |y: f32, label: &str, ms: f32, longest: f32, color| {
        p.text(pos2(left, y), Align2::LEFT_CENTER, label, body(11.0), MUTED);
        let start = left + 40.0;
        let room = rect.right() - 13.0 - 44.0 - start;
        let size = vec2((room * ms / longest).max(2.0), 6.0);
        p.rect_filled(Rect::from_min_size(pos2(start, y - 3.0), size), CornerRadius::same(3), color);
        p.text(pos2(rect.right() - 13.0, y), Align2::RIGHT_CENTER, format!("{ms:.0} ms"), body(11.0), MUTED);
    };
    match turns {
        Turns::Split { front, back } => {
            bar(top, "Game", front, 190.0, CYAN);
            bar(top + 18.0, "Rest", back, 190.0, BLUE);
        }
        Turns::Same(ms) => {
            let longest = if build >= 26100 { 36.0 } else { 190.0 };
            bar(top, "Game", ms, longest, CYAN);
            bar(top + 18.0, "Rest", ms, longest, BLUE);
        }
        Turns::Auto => {
            let text = p.layout("Windows decides, 2 to 31 ms".into(), body(11.5), MUTED, wrap);
            p.galley(pos2(left, top - 8.0), text, MUTED);
        }
    }
    r.on_hover_text(c.text).on_hover_cursor(CursorIcon::PointingHand).clicked() && !on
}

/// How far off a 1 ms wait is at each timer value. Shorter is better. Click a bar to pick it.
fn timer_chart(ui: &mut Ui, scores: &[timer::Score], pick: &mut u32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 118.0), Sense::hover());
    let p = ui.painter().clone();
    let best = timer::best(scores).map(|b| b.resolution);
    let worst = scores.iter().map(timer::Score::rank).fold(0.05, f64::max);
    let base = rect.bottom() - 20.0;
    let step = rect.width() / scores.len() as f32;
    let room = base - rect.top() - 16.0;
    for (i, s) in scores.iter().enumerate() {
        let x = rect.left() + step * i as f32;
        let height = (s.rank() / worst) as f32 * room;
        let bar = Rect::from_min_max(pos2(x + 3.0, base - height.max(2.0)), pos2(x + step - 3.0, base));
        let whole = Rect::from_min_max(pos2(x, rect.top()), pos2(x + step, rect.bottom()));
        let r = ui.interact(whole, ui.id().with(("timer", s.resolution)), Sense::click());
        let color = if best == Some(s.resolution) { CYAN } else { mix(CONTROL, BLUE, 0.45) };
        p.rect_filled(bar, CornerRadius::same(3), if r.hovered() { EYE } else { color });
        if *pick == s.resolution {
            p.circle_filled(pos2(x + step / 2.0, bar.top() - 8.0), 3.0, EYE);
        }
        if i % 5 == 0 || best == Some(s.resolution) {
            let color = if best == Some(s.resolution) { TEXT } else { FAINT };
            let text = format!("{:.3}", f64::from(s.resolution) / 10_000.0);
            p.text(pos2(x + step / 2.0, base + 11.0), Align2::CENTER_CENTER, text, body(11.0), color);
        }
        let tip = format!(
            "{}\nA 1 ms wait takes {:.3} ms, give or take {:.3}",
            timer::label(s.resolution),
            s.average,
            s.jitter
        );
        if r.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *pick = s.resolution;
        }
    }
    p.hline(rect.x_range(), base + 1.0, stroke(1.0, BORDER));
    ui.label(RichText::new("How far off a 1 ms wait is. Shorter bars are better.").font(body(12.0)).color(FAINT));
}
