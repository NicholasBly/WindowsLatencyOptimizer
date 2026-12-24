//! Backups, restoring them, and undoing everything.

use super::overview::undo_everything;
use super::theme::*;
use super::widgets::*;
use super::{App, Popup};
use crate::app::{Job, View};
use crate::backup::Kind;
use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;

impl App {
    pub(super) fn backup_page(&mut self, ui: &mut Ui, v: &View) {
        page_header(
            ui,
            "Backup & undo",
            "The app asks about a backup before your first change each time you open it. Make your own any time.",
        );
        let idle = self.busy.is_none();
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Make a backup"));
            });
            let choices = [
                (
                    "Everything this app can change",
                    "Registry values, services, tasks, boot settings, the hosts file, your power plan and the NVIDIA profile. Also saved \
                     as a .reg file you can double-click without the app.",
                    icon::FLOPPY_DISK,
                    "Back up",
                    Look::Primary,
                    Job::Backup(Kind::Quick),
                ),
                (
                    "The whole registry",
                    "Every key on this PC, in two .reg files. These get big, so check that you have a few GB free.",
                    icon::DATABASE,
                    "Full backup",
                    Look::Plain,
                    Job::Backup(Kind::Full),
                ),
                (
                    "Windows restore point",
                    "Lets you roll Windows back even if it won't start, from the blue recovery screen.",
                    icon::WINDOWS_LOGO,
                    "Make one",
                    Look::Plain,
                    Job::RestorePoint,
                ),
            ];
            for (name, text, sign, label, look, job) in choices {
                row(ui, |ui| {
                    split(
                        ui,
                        150.0,
                        |ui| {
                            ui.label(strong(name));
                            ui.add(egui::Label::new(muted(text)).wrap());
                        },
                        |ui| {
                            ui.add_enabled_ui(idle, |ui| {
                                if button(ui, sign, label, look).clicked() {
                                    self.send(job);
                                }
                            });
                        },
                    );
                });
            }
        });

        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Move to a fresh Windows"));
            });
            let choices = [
                (
                    "Export my setup",
                    "Saves everything that's turned on to one .reg file: tweaks, NVIDIA profile, game priorities, power plan and timer.",
                    icon::EXPORT,
                    "Export",
                    Job::ExportSetup,
                ),
                (
                    "Load a setup",
                    "After reinstalling Windows, pick that file here. You see the whole list before anything changes. Double-clicking the \
                     file works without the app too, but only for the registry part.",
                    icon::FOLDER_OPEN,
                    "Load",
                    Job::OpenSetup,
                ),
            ];
            for (name, text, sign, label, job) in choices {
                row(ui, |ui| {
                    split(
                        ui,
                        150.0,
                        |ui| {
                            ui.label(strong(name));
                            ui.add(egui::Label::new(muted(text)).wrap());
                        },
                        |ui| {
                            ui.add_enabled_ui(idle, |ui| {
                                if button(ui, sign, label, Look::Plain).clicked() {
                                    self.send(job);
                                }
                            });
                        },
                    );
                });
            }
        });

        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Your backups"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !v.backups.is_empty() && link(ui, "Open the folder").clicked() {
                        let folder = v.backups[0].folder.rsplit_once('\\').map(|(f, _)| f.to_string());
                        if let Some(f) = folder {
                            self.send(Job::OpenFolder(f));
                        }
                    }
                });
            });
            if v.backups.is_empty() {
                row(ui, |ui| ui.label(muted("None yet. The app asks if you want one before your first change.")));
            }
            for b in &v.backups {
                row(ui, |ui| {
                    split(
                        ui,
                        200.0,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.label(strong(&b.when));
                                if b.kind == Kind::Full {
                                    pill(ui, "Full", CYAN);
                                }
                            });
                            ui.label(muted(format!("{}, {} settings", b.note, b.count)));
                        },
                        |ui| {
                            if button(ui, icon::TRASH, "", Look::Quiet).on_hover_text("Delete this backup").clicked() {
                                self.popup = Some(Popup::Confirm {
                                    title: "Delete this backup?".into(),
                                    text: format!("The one from {}. This can't be undone.", b.when),
                                    yes: "Delete it",
                                    danger: true,
                                    other: None,
                                    job: Job::DeleteBackup(b.folder.clone()),
                                });
                            }
                            if button(ui, icon::FOLDER_OPEN, "", Look::Quiet).on_hover_text("Show the files").clicked()
                            {
                                self.send(Job::OpenFolder(b.folder.clone()));
                            }
                            if button(ui, "", "Restore", Look::Plain).clicked() {
                                self.popup = Some(Popup::Confirm {
                                    title: "Restore this backup?".into(),
                                    text: format!(
                                        "Every setting this app can change goes back to how it was on {}. Your files and programs aren't \
                                         touched.",
                                        b.when
                                    ),
                                    yes: "Restore it",
                                    danger: false,
                                    other: None,
                                    job: Job::Restore(b.folder.clone()),
                                });
                            }
                        },
                    );
                });
            }
        });

        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Start over"));
            });
            row(ui, |ui| {
                split(
                    ui,
                    190.0,
                    |ui| {
                        ui.label(strong("Back to the Windows defaults"));
                        let text = "For when you don't want your old settings back, just a normal Windows. Also undoes tweaks you made by \
                                    hand or with other tools, as long as this app knows them.";
                        ui.add(egui::Label::new(muted(text)).wrap());
                    },
                    |ui| {
                        if button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Undo everything", Look::Danger).clicked() {
                            self.popup = Some(undo_everything());
                        }
                    },
                );
            });
        });

        if !v.history.is_empty() {
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong("What this app changed"));
                });
                row(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for line in v.history.iter().take(60) {
                        ui.label(RichText::new(line).font(mono(12.0)).color(MUTED));
                    }
                });
            });
        }
    }
}

/// "Make a backup first?" `Some(None)` means cancel, otherwise it's what to save: the settings, a restore
/// point, both, or nothing.
pub(super) fn question(ui: &mut Ui, registry: &mut bool, point: &mut bool) -> Option<Option<(bool, bool)>> {
    let mut answer = None;
    ui.set_width(480.0);
    ui.label(RichText::new("Make a backup first?").font(heading(18.0)));
    ui.add_space(6.0);
    let text = "This is your first change since you opened the app. After this it won't ask again, and every switch works right away.";
    ui.add(egui::Label::new(RichText::new(text).font(body(14.0)).color(mix(MUTED, TEXT, 0.4))).wrap());
    ui.add_space(14.0);
    let choices = [
        (&mut *registry, "Registry backup", "Every setting this app can change. Restore it from Backup & undo."),
        (&mut *point, "Windows restore point", "Can bring Windows back even if it won't start. Can take a minute."),
    ];
    for (on, name, text) in choices {
        let r = ui.horizontal_top(|ui| {
            let clicked = tick(ui, *on, name).clicked();
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(strong(name));
                ui.add(egui::Label::new(muted(text)).wrap());
            });
            clicked
        });
        // The words work too, not just the little square.
        if r.inner || r.response.interact(egui::Sense::click()).clicked() {
            *on = !*on;
        }
        ui.add_space(10.0);
    }
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_enabled_ui(*registry || *point, |ui| {
            if button(ui, "", "Yes, back up first", Look::Primary).clicked() {
                answer = Some(Some((*registry, *point)));
            }
        });
        if button(ui, "", "No, skip it", Look::Plain).clicked() {
            answer = Some(Some((false, false)));
        }
        if button(ui, "", "Cancel", Look::Quiet).clicked() {
            answer = Some(None);
        }
    });
    answer
}
