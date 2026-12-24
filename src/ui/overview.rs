//! First page: the PC, how many tweaks are on, and one button to do the recommended ones.

use super::theme::{self, *};
use super::widgets::*;
use super::{App, Popup, Review, Tab};
use crate::app::{Job, View};
use crate::catalog::{ActionKind, Form, Page, Risk};
use crate::engine::Status;
use crate::hw::Vendor;
use crate::power::Pick;
use crate::priority;
use crate::setup::Loaded;
use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, RichText, ScrollArea, Sense, StrokeKind, Ui, vec2,
};
use egui_phosphor::regular as icon;

/// Where the tweaks come from.
const CREDITS: &str =
    "Credits for the tweaks: Savitarax, AlchemyTweaks, AlexanderTheDad, Blur Busters and Reddit. Thank you!";

impl App {
    pub(super) fn overview(&mut self, ui: &mut Ui, v: &View) {
        if !v.hw.is_windows_11() {
            callout(ui, icon::WARNING, AMBER, |ui| {
                ui.label(strong("This app is made for Windows 11"));
                ui.add(egui::Label::new(muted("You're on Windows 10. Most tweaks still work, but the defaults it goes back to are the Windows 11 ones.")).wrap());
            });
            ui.add_space(18.0);
        }
        self.your_pc(ui, v);
        self.tweak_map(ui, v);

        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("If something feels off"));
            });
            row(ui, |ui| {
                split(
                    ui,
                    190.0,
                    |ui| {
                        ui.label(strong("Undo everything"));
                        ui.add(egui::Label::new(muted("Puts every setting on these pages back to how Windows 11 ships. A backup is saved first.")).wrap());
                    },
                    |ui| {
                        if button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Undo everything", Look::Danger).clicked() {
                            self.popup = Some(undo_everything());
                        }
                    },
                );
            });
            row(ui, |ui| {
                split(
                    ui,
                    190.0,
                    |ui| {
                        ui.label(strong("Go back to an earlier day"));
                        ui.add(
                            egui::Label::new(muted(
                                "The app asks about a backup before your first change each time you open it. You can go back to any of them.",
                            ))
                            .wrap(),
                        );
                    },
                    |ui| {
                        if button(ui, icon::CLOCK_COUNTER_CLOCKWISE, "See backups", Look::Plain).clicked() {
                            self.go(Tab::Backup);
                        }
                    },
                );
            });
        });
        self.updates(ui, v);
        ui.add_space(4.0);
        let thanks = RichText::new(CREDITS).font(body(12.0)).color(FAINT);
        ui.add(egui::Label::new(thanks).wrap());
    }

    fn your_pc(&mut self, ui: &mut Ui, v: &View) {
        ui.horizontal(|ui| {
            ui.label(title("Your PC"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let options = [(Form::Desktop, icon::DESKTOP, "Desktop"), (Form::Laptop, icon::LAPTOP, "Laptop")];
                if let Some(form) = segments(ui, v.form, &options) {
                    self.send(Job::Form(form));
                }
            });
        });
        ui.add_space(10.0);
        let hw = &v.hw;
        // An icon, a line of text, and sometimes a problem with a link that fixes it.
        type Fix = (String, &'static str, &'static str);
        let mut facts: Vec<(&str, String, Option<Fix>)> = Vec::new();
        for g in &hw.gpus {
            let driver = if g.vendor == Vendor::Nvidia {
                format!("{}, driver {}", g.name, g.driver_label())
            } else {
                g.name.clone()
            };
            facts.push((icon::GRAPHICS_CARD, driver, None));
        }
        facts.push((icon::CPU, format!("{}, {} cores", hw.cpu, hw.cores), None));
        facts.push((icon::MEMORY, format!("{} GB memory", hw.ram_gb), None));
        facts.push((icon::WINDOWS_LOGO, format!("{}, build {}.{}", hw.windows, hw.build, hw.revision), None));
        for m in &hw.monitors {
            let slow = m.max_hz > m.hz + 1;
            let fix = slow.then(|| (format!("It can do {} Hz", m.max_hz), "Change it", "ms-settings:display-advanced"));
            // Virtual screens report 0 or 1.
            let speed = if m.hz > 1 { format!(" at {} Hz", m.hz) } else { String::new() };
            facts.push((icon::MONITOR, format!("{}, {} x {}{speed}", m.name, m.width, m.height), fix));
        }
        Frame::new()
            .fill(PANEL)
            .stroke(stroke(1.0, BORDER))
            .corner_radius(RADIUS)
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 7.0;
                for (sign, text, fix) in facts {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(sign).font(body(17.0)).color(BLUE));
                        ui.label(theme::text(text));
                        if let Some((note, label, target)) = fix {
                            ui.label(RichText::new(note).font(body(13.0)).color(AMBER));
                            if link(ui, label).clicked() {
                                self.send(Job::Do(ActionKind::Open(target.into())));
                            }
                        }
                    });
                }
                if v.form == Form::Laptop {
                    ui.add_space(2.0);
                    let text = if hw.on_battery {
                        "You're on battery. Tweaks that burn power are left out of the recommended list."
                    } else {
                        "Tweaks that drain the battery are left out of the recommended list."
                    };
                    ui.add(egui::Label::new(muted(text)).wrap());
                }
            });
        ui.add_space(22.0);
    }

    fn updates(&mut self, ui: &mut Ui, v: &View) {
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Updates"));
            });
            row(ui, |ui| {
                split(
                    ui,
                    200.0,
                    |ui| {
                        ui.label(strong("Check for updates on startup"));
                        let text =
                            "Asks GitHub if there's a newer version of this app. You decide if it gets installed.";
                        ui.add(egui::Label::new(muted(text)).wrap());
                    },
                    |ui| {
                        let on = !v.settings.skip_update_check;
                        let eye = if on { Eye::Open } else { Eye::Closed };
                        if eye_switch(ui, eye, false, "Check for updates on startup").clicked() {
                            self.send(Job::CheckOnStartup(!on));
                        }
                        ui.add_enabled_ui(self.busy.is_none(), |ui| {
                            if button(ui, "", "Check now", Look::Plain).clicked() {
                                self.send(Job::CheckUpdate);
                            }
                        });
                    },
                );
            });
        });
    }

    /// GitHub's contribution graph, with one square per tweak instead of one per day.
    fn tweak_map(&mut self, ui: &mut Ui, v: &View) {
        let (on, total) = v.score(&self.cat);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{on} of {total} recommended tweaks are on")).font(bold(19.0)));
                let form = if v.form == Form::Laptop { "laptop" } else { "desktop" };
                ui.label(muted(format!("Picked for your {form} and your graphics card.")));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, icon::CHECK, "Review and apply", Look::Primary).clicked() {
                    let review = self.review(v);
                    self.popup = Some(Popup::Review(review));
                }
                let export = button(ui, icon::EXPORT, "Export my setup", Look::Plain);
                if export.on_hover_text("Saves everything that's on to a .reg file, for a fresh Windows").clicked() {
                    self.send(Job::ExportSetup);
                }
            });
        });
        ui.add_space(10.0);

        let cat = self.cat.clone();
        let mut jump: Option<(String, Tab)> = None;
        Frame::new()
            .fill(PANEL)
            .stroke(stroke(1.0, BORDER))
            .corner_radius(RADIUS)
            .inner_margin(Margin::symmetric(18, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                let mut line = |ui: &mut Ui, tab: Tab, cells: Vec<(&str, &str, Status)>| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let name =
                            ui.allocate_ui_with_layout(vec2(146.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_min_width(146.0);
                                ui.add(
                                    egui::Label::new(RichText::new(tab.title()).font(body(13.0)).color(MUTED))
                                        .sense(Sense::click()),
                                )
                            });
                        if name.inner.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            jump = Some((String::new(), tab));
                        }
                        for (id, title, status) in cells {
                            if square(ui, title, &status) {
                                jump = Some((id.to_string(), tab));
                            }
                        }
                    });
                };
                for page in Page::ALL.into_iter().filter(|p| *p != Page::Legacy) {
                    let cells = cat.tweaks.iter().filter(|t| t.page == page);
                    line(
                        ui,
                        Tab::Tweaks(page),
                        cells.map(|t| (t.id.as_str(), t.title.as_str(), v.status(&t.id))).collect(),
                    );
                    if let (Page::Graphics, Ok(nv)) = (page, &v.nvidia) {
                        let mine = |t: &&crate::catalog::NvTweak| v.hw.nvidia().is_some_and(|g| t.fits_series(g));
                        let cells = cat.nvidia.iter().filter(mine);
                        let cells = cells
                            .filter_map(|t| Some((t.id.as_str(), t.title.as_str(), nv.get(&t.id)?.status.clone())));
                        line(ui, Tab::Nvidia, cells.collect());
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let small = |t: &str| RichText::new(t).font(body(12.0)).color(FAINT);
                        ui.label(small("On"));
                        for s in [Status::On, Status::Partial { on: 1, total: 2 }, Status::Off] {
                            let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            paint_square(ui, rect, &s, false);
                        }
                        ui.label(small("Off"));
                    });
                });
            });
        ui.add_space(24.0);
        if let Some((id, tab)) = jump {
            if id.is_empty() {
                self.go(tab);
            } else {
                self.show_tweak(&ui.ctx().clone(), &id, tab);
            }
        }
    }
}

fn paint_square(ui: &Ui, rect: egui::Rect, status: &Status, hot: bool) {
    let (fill, edge) = match status {
        Status::On | Status::Already(_) => (CYAN, EYE),
        Status::Partial { .. } => (mix(FUR, CYAN, 0.38), mix(FUR, CYAN, 0.6)),
        Status::Off => (CONTROL, EDGE),
        Status::Blocked(_) | Status::Unknown(_) => (Color32::TRANSPARENT, LINE),
    };
    if hot && status.is_on() {
        glow(ui, rect.center(), 18.0, EYE.gamma_multiply(0.35));
    }
    let edge = if hot { TEXT } else { edge.gamma_multiply(0.7) };
    ui.painter().rect(rect, CornerRadius::same(4), fill, stroke(1.0, edge), StrokeKind::Inside);
}

fn square(ui: &mut Ui, name: &str, status: &Status) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    paint_square(ui, rect, status, r.hovered() || r.has_focus());
    let state = match status {
        Status::On => "On".to_string(),
        Status::Off => "Off".into(),
        Status::Partial { on, total } => format!("{on} of {total} settings on"),
        Status::Already(why) | Status::Blocked(why) | Status::Unknown(why) => why.clone(),
    };
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.set_max_width(280.0);
            ui.label(strong(name));
            ui.label(muted(state));
        })
        .clicked()
}

pub(super) fn undo_everything() -> Popup {
    Popup::Confirm {
        title: "Undo everything?".into(),
        text: "Every switch goes back to the Windows 11 default, along with Win32PrioritySeparation, the timer, game priorities, \
               blocked sites, the power plan and the global NVIDIA profile. That includes changes you made with other tools. A \
               backup is saved first."
            .into(),
        yes: "Undo everything",
        danger: true,
        other: None,
        job: Job::UndoAll,
    }
}

/// A row with a tick box, for the lists you go through before something big.
fn tick_row(ui: &mut Ui, on: &mut bool, title: &str, note: &str, risk: Risk) {
    row(ui, |ui| {
        let r = ui
            .horizontal_top(|ui| {
                if tick(ui, *on, title).clicked() {
                    *on = !*on;
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        ui.label(strong(title));
                        match risk {
                            Risk::Safe => {}
                            Risk::Care => {
                                dot(ui, AMBER, "Read first");
                            }
                            Risk::Expert => {
                                dot(ui, RED, "Expert only");
                            }
                        }
                    });
                    ui.add(egui::Label::new(muted(note)).wrap());
                });
            })
            .response;
        // The whole row works as a tick box, not just the little square.
        let r = r.interact(Sense::click());
        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *on = !*on;
        }
    });
}

/// What's in a setup file. Answers like [`review_window`].
pub(super) fn setup_window(ui: &mut Ui, loaded: &mut Loaded, height: f32) -> Option<Option<Job>> {
    let mut answer = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    Frame::new().inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 14 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Load a setup").font(heading(20.0)));
        ui.add_space(4.0);
        let same = match loaded.same {
            0 => String::new(),
            1 => " 1 more is already like that on this PC.".into(),
            n => format!(" {n} more are already like that on this PC."),
        };
        let text = if loaded.rows.is_empty() {
            "There's nothing left to do. This PC already has everything in the file that it can have.".to_string()
        } else {
            format!("This is what the file changes. Untick anything you don't want.{same}")
        };
        ui.add(egui::Label::new(muted(text)).wrap());
    });
    ScrollArea::vertical().max_height(height - 160.0).auto_shrink([false, true]).show(ui, |ui| {
        for r in &mut loaded.rows {
            tick_row(ui, &mut r.on, &r.title, &r.note, r.risk);
        }
        if !loaded.not_here.is_empty() {
            row(ui, |ui| {
                ui.label(strong("Left out, because this PC doesn't have them or the app doesn't know them"));
                ui.add(egui::Label::new(muted(loaded.not_here.join(", "))).wrap());
            });
        }
    });
    let count = loaded.rows.iter().filter(|r| r.on).count();
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), stroke(1.0, BORDER));
    Frame::new().inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if count == 1 { "Apply 1 change".to_string() } else { format!("Apply {count} changes") };
            if loaded.rows.is_empty() {
                if button(ui, "", "Close", Look::Primary).clicked() {
                    answer = Some(None);
                }
                return;
            }
            ui.add_enabled_ui(count > 0, |ui| {
                if button(ui, icon::CHECK, &label, Look::Primary).clicked() {
                    let items = loaded.rows.iter().filter(|r| r.on).flat_map(|r| r.items.clone()).collect();
                    answer = Some(Some(Job::LoadSetup(items)));
                }
            });
            if button(ui, "", "Cancel", Look::Plain).clicked() {
                answer = Some(None);
            }
        });
    });
    answer
}

/// The list of what's about to change. `Some(None)` means cancel, `Some(Some(job))` means go.
pub(super) fn review_window(ui: &mut Ui, v: &View, review: &mut Review, height: f32) -> Option<Option<Job>> {
    let mut answer = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    Frame::new().inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 14 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Review and apply").font(heading(20.0)));
        ui.add_space(4.0);
        ui.label(muted("Untick anything you don't want. Every one of these can be undone later."));
    });
    ScrollArea::vertical().max_height(height - 160.0).auto_shrink([false, false]).show(ui, |ui| {
        let heading_row = |ui: &mut Ui, text: &str| {
            Frame::new().fill(HEADER).inner_margin(Margin::symmetric(22, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(strong(text));
            });
        };

        heading_row(ui, "Good for your PC");
        let mut any = false;
        if v.priority.unwrap_or(priority::DEFAULT) == priority::DEFAULT {
            let note = "Nicholas's favorite. You can try the other values on the Latency page.";
            tick_row(ui, &mut review.priority_on, "Win32PrioritySeparation 16", note, Risk::Safe);
            any = true;
        }
        if review.plan.is_some() {
            let (name, note) = match review.plan {
                Some(Pick::PluggedIn) => ("Low latency power plan while plugged in", "Works like Balanced on battery."),
                _ => (
                    "TweakedBitsum power plan",
                    "Keeps every CPU core awake and at full speed. Uses more power at idle.",
                ),
            };
            tick_row(ui, &mut review.plan_on, name, note, Risk::Safe);
            any = true;
        }
        for i in &mut review.good {
            let title = if i.nvidia { format!("NVIDIA: {}", i.title) } else { i.title.clone() };
            tick_row(ui, &mut i.on, &title, &i.note, i.risk);
            any = true;
        }
        if !any {
            row(ui, |ui| ui.label(muted("Everything recommended is already on. Nice.")));
        }
        if !review.strong.is_empty() {
            heading_row(ui, "Your call");
            for i in &mut review.strong {
                tick_row(ui, &mut i.on, &i.title, &i.note, i.risk);
            }
        }
    });

    let plan = review.plan.filter(|_| review.plan_on);
    let ids = |nvidia: bool| -> Vec<String> {
        review.good.iter().chain(&review.strong).filter(|i| i.on && i.nvidia == nvidia).map(|i| i.id.clone()).collect()
    };
    let (tweaks, nvidia) = (ids(false), ids(true));
    let count = tweaks.len() + nvidia.len() + usize::from(plan.is_some()) + usize::from(review.priority_on);
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), stroke(1.0, BORDER));
    Frame::new().inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if count == 1 { "Apply 1 change".to_string() } else { format!("Apply {count} changes") };
                ui.add_enabled_ui(count > 0, |ui| {
                    if button(ui, icon::CHECK, &label, Look::Primary).clicked() {
                        answer = Some(Some(Job::Apply {
                            tweaks,
                            nvidia,
                            priority: review.priority_on.then_some(0x16),
                            plan,
                        }));
                    }
                });
                if button(ui, "", "Cancel", Look::Plain).clicked() {
                    answer = Some(None);
                }
            });
        });
    });
    answer
}
