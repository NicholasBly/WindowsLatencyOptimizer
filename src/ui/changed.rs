//! The banners on top: a new version of the app, and what a Windows update or another tool changed.

use super::theme::*;
use super::widgets::*;
use super::{App, Tab};
use crate::app::{Job, View};
use crate::catalog::{ActionKind, Page};
use crate::driver::Stage;
use crate::update;
use crate::watch::{Change, What};
use egui::{CursorIcon, RichText, Sense, Ui};
use egui_phosphor::regular as icon;

/// More than this and the list starts folded.
const FEW: usize = 6;

fn count(n: usize) -> String {
    if n == 1 { "1 setting changed outside this app".into() } else { format!("{n} settings changed outside this app") }
}

impl App {
    /// "There's a new version."
    pub(super) fn update_banner(&mut self, ui: &mut Ui, v: &View) {
        // Not in the middle of a driver install. That continues after a restart and needs this same program.
        if v.hw.safe_mode || v.settings.driver.stage != Stage::GetReady {
            return;
        }
        let Some(release) = self.update.clone() else { return };
        callout(ui, icon::ARROW_CIRCLE_UP, BLUE, |ui| {
            ui.label(strong(format!("Version {} is out", release.version)));
            let text = format!(
                "You have {}. The app closes, a PowerShell window swaps the file, and it opens again. Your settings stay.",
                update::CURRENT
            );
            ui.add(egui::Label::new(muted(text)).wrap());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(self.busy.is_none(), |ui| {
                    if button(ui, icon::DOWNLOAD_SIMPLE, "Update now", Look::Primary).clicked() {
                        self.send(Job::InstallUpdate(Box::new(release.clone())));
                    }
                });
                if button(ui, "", "What's new", Look::Plain).clicked() {
                    self.send(Job::Do(ActionKind::Open(release.page.clone())));
                }
                if button(ui, "", "Later", Look::Quiet)
                    .on_hover_text("Asks again the next time you open the app")
                    .clicked()
                {
                    self.update = None;
                }
            });
        });
        ui.add_space(18.0);
    }

    /// The whole story on the first page, one line on the others.
    pub(super) fn changed_banner(&mut self, ui: &mut Ui, v: &View) {
        // A driver install resets a lot on purpose, and its last step already lists what to turn back on.
        if v.changed.is_empty() || v.hw.safe_mode || v.settings.driver.stage != Stage::GetReady {
            return;
        }
        if self.tab == Tab::Overview {
            self.changed_list(ui, v);
        } else {
            callout(ui, icon::ARROWS_CLOCKWISE, AMBER, |ui| {
                ui.horizontal(|ui| {
                    ui.label(strong(count(v.changed.len())));
                    if link(ui, "See what changed").clicked() {
                        self.go(Tab::Overview);
                    }
                });
            });
        }
        ui.add_space(18.0);
    }

    fn changed_list(&mut self, ui: &mut Ui, v: &View) {
        callout(ui, icon::ARROWS_CLOCKWISE, AMBER, |ui| {
            let n = v.changed.len();
            ui.label(strong(count(n)));
            let since = if v.changed_since.is_empty() { String::new() } else { format!("Since {}. ", v.changed_since) };
            let why = if v.updates.is_empty() {
                "Windows updates, driver updates and other tweak tools do this.".to_string()
            } else {
                v.updates.join(" ")
            };
            ui.add(egui::Label::new(muted(since + &why)).wrap());
            ui.add_space(6.0);

            let shown = if self.all_changes || n <= FEW { n } else { FEW - 1 };
            for c in &v.changed[..shown] {
                self.changed_row(ui, c);
            }
            if shown < n && link(ui, &format!("Show {} more", n - shown)).clicked() {
                self.all_changes = true;
            }

            ui.add_space(8.0);
            let ticked: Vec<What> =
                v.changed.iter().map(|c| c.what.clone()).filter(|w| !self.left_alone.contains(w)).collect();
            let some = ticked.len() < n;
            ui.horizontal(|ui| {
                let put = match (some, n) {
                    (true, _) => format!("Put back {} of {n}", ticked.len()),
                    (_, 1) => "Put it back".into(),
                    _ => "Put them back".into(),
                };
                ui.add_enabled_ui(!ticked.is_empty(), |ui| {
                    if button(ui, "", &put, Look::Primary).clicked() {
                        self.send(Job::PutBack(ticked.clone()));
                    }
                    let keep =
                        if some { format!("Keep {} as they are now", ticked.len()) } else { "Keep the changes".into() };
                    if button(ui, "", &keep, Look::Plain).clicked() {
                        self.send(Job::KeepChanges(ticked.clone()));
                    }
                });
            });
        });
    }

    fn changed_row(&mut self, ui: &mut Ui, c: &Change) {
        ui.horizontal_top(|ui| {
            let on = !self.left_alone.contains(&c.what);
            if tick(ui, on, &c.title).clicked() {
                if on {
                    self.left_alone.insert(c.what.clone());
                } else {
                    self.left_alone.remove(&c.what);
                }
            }
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let name = ui.add(egui::Label::new(strong(&c.title)).sense(Sense::click()));
                if name.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Show it on its page").clicked() {
                    self.show_changed(ui, c);
                }
                for d in c.diffs.iter().take(3) {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(muted(&d.what));
                        ui.label(RichText::new(&d.before).font(body(13.0)).color(FAINT));
                        ui.label(RichText::new(icon::ARROW_RIGHT).font(body(12.0)).color(FAINT));
                        ui.label(RichText::new(&d.now).font(body(13.0)).color(AMBER));
                    });
                }
                if c.diffs.len() > 3 {
                    ui.label(muted(format!("and {} more", c.diffs.len() - 3)));
                }
            });
        });
        ui.add_space(4.0);
    }

    fn show_changed(&mut self, ui: &Ui, c: &Change) {
        let ctx = ui.ctx().clone();
        match &c.what {
            What::Tweak(id) => {
                if let Some(page) = self.cat.tweak(id).map(|t| t.page) {
                    self.open.insert(id.clone());
                    self.show_tweak(&ctx, id, Tab::Tweaks(page));
                }
            }
            What::Nvidia(id) => {
                self.open.insert(id.clone());
                self.show_tweak(&ctx, id, Tab::Nvidia);
            }
            What::Priority | What::Timer | What::LassoTimer | What::Game(_) => self.go(Tab::Tweaks(Page::Latency)),
            What::Plan => self.go(Tab::Tweaks(Page::Power)),
            What::Hosts(_) => self.go(Tab::Tweaks(Page::Windows)),
        }
    }
}

/// The little label next to a switch that something else flipped.
pub(super) fn changed_pill(ui: &mut Ui, v: &View, what: &What) {
    if let Some(c) = v.changed.iter().find(|c| c.what == *what) {
        let text: Vec<String> = c.diffs.iter().map(|d| format!("{}: {} to {}", d.what, d.before, d.now)).collect();
        pill(ui, "Changed", AMBER).on_hover_text(format!("Not by this app. {}", text.join(", ")));
    }
}
