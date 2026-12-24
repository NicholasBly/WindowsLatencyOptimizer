//! The clean driver install, one step at a time.

use super::theme::{self, *};
use super::tweaks::note;
use super::widgets::*;
use super::{App, Popup, Tab};
use crate::app::{Job, RestartKind, View};
use crate::catalog::ActionKind;
use crate::driver::{self, DDU_PAGE, Stage};
use crate::hw::Vendor;
use egui::{Align, Align2, Color32, Layout, RichText, Sense, Ui, ViewportCommand, WindowLevel, pos2, vec2};
use egui_phosphor::regular as icon;

const STEPS: [&str; 4] = ["Get ready", "Clean in Safe Mode", "Install", "Finish"];

impl App {
    pub(super) fn driver_page(&mut self, ui: &mut Ui, v: &View) {
        page_header(
            ui,
            "Clean driver install",
            "Removes every trace of your old graphics driver with DDU, then installs a new one without the extras. The app handles the \
             restarts and remembers where you were.",
        );
        if !self.checked_driver {
            self.checked_driver = true;
            self.send(Job::CheckDriver);
        }
        let stage = v.settings.driver.stage;
        let at = match stage {
            _ if v.hw.safe_mode => 1,
            Stage::GetReady | Stage::GoingToSafeMode => 0,
            Stage::Cleaning => 1,
            Stage::Install => 2,
            Stage::Finish => 3,
        };
        stepper(ui, at);
        ui.add_space(20.0);
        match at {
            0 => self.get_ready(ui, v),
            1 => self.clean(ui, v),
            2 => self.install(ui, v),
            _ => self.finish(ui, v),
        }
    }

    fn get_ready(&mut self, ui: &mut Ui, v: &View) {
        let source = driver::source(v.hw.card_maker());
        let check = &v.driver;
        let nvidia = source.is_nvcleanstall();
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Before you start"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if link(ui, "Check again").clicked() {
                        self.send(Job::CheckDriver);
                    }
                });
            });
            let ddu = check.ddu.is_some();
            check_row(
                ui,
                Some(ddu),
                if ddu { "DDU is on this PC" } else { "Get DDU" },
                if let Some(path) = &check.ddu {
                    path
                } else {
                    "Download Display Driver Uninstaller, run the file once so it unpacks, and leave it in Downloads or on your Desktop."
                },
                |ui| {
                    if ddu {
                        return;
                    }
                    if button(ui, icon::ARROW_SQUARE_OUT, "Get DDU", Look::Plain).clicked() {
                        self.send(Job::Do(ActionKind::Open(DDU_PAGE.into())));
                    }
                    if button(ui, "", "I have it", Look::Quiet).on_hover_text("Pick the file yourself").clicked() {
                        self.send(Job::PickDdu);
                    }
                },
            );
            if let Some(path) = &check.nvcleanstall
                && nvidia
            {
                check_row(ui, Some(true), "NVCleanstall is on this PC", path, |_| {});
            } else {
                check_row(ui, None, source.button, source.why, |ui| {
                    if button(ui, icon::ARROW_SQUARE_OUT, source.button, Look::Plain).clicked() {
                        self.send(Job::Do(ActionKind::Open(source.page.into())));
                    }
                    if nvidia
                        && button(ui, "", "I have it", Look::Quiet).on_hover_text("Pick the file yourself").clicked()
                    {
                        self.send(Job::PickNvcleanstall);
                    }
                });
            }
            check_row(
                ui,
                None,
                "Windows won't sneak in its own driver",
                "Right before the restart, the app stops Windows from downloading drivers, and DDU does the same. When you're done here, \
                 it goes back to how it was.",
                |_| {},
            );
            check_row(
                ui,
                None,
                "Know your Windows password",
                "Safe Mode may not take your PIN or fingerprint. With a Microsoft account, it's that account's password.",
                |_| {},
            );
            if check.update_pending {
                check_row(
                    ui,
                    Some(false),
                    "Windows is waiting to finish an update",
                    "Restart normally first. Finishing an update in Safe Mode can go wrong.",
                    |ui| {
                        if button(ui, "", "Restart now", Look::Plain).clicked() {
                            self.send(Job::Restart(RestartKind::Normal));
                        }
                    },
                );
            }
            if check.bitlocker {
                check_row(
                    ui,
                    None,
                    "BitLocker is on",
                    "The app pauses it for two restarts so Safe Mode doesn't ask for your recovery key. It turns itself back on.",
                    |_| {},
                );
            }
        });
        ui.horizontal(|ui| {
            let ready = check.ddu.is_some() && !check.update_pending && self.busy.is_none();
            ui.add_enabled_ui(ready, |ui| {
                if button(ui, icon::ARROWS_CLOCKWISE, "Restart into Safe Mode", Look::Primary).clicked() {
                    self.popup = Some(Popup::Confirm {
                        title: "Restart into Safe Mode?".into(),
                        text: "Save your work first. The PC restarts right away. Sign in, and this app opens by itself. Your screen will \
                               look big and blurry in there, which is normal. Safe Mode only happens once: any restart after that is a \
                               normal one. A backup is saved first."
                            .into(),
                        yes: "Restart into Safe Mode",
                        danger: false,
                        other: None,
                        job: Job::SafeMode,
                    });
                }
            });
            if button(ui, "", "I'm already clean, skip to the install", Look::Quiet).clicked() {
                self.send(Job::DriverStage(Stage::Install));
            }
        });
        if v.settings.driver.stage == Stage::GoingToSafeMode {
            ui.add_space(12.0);
            callout(ui, icon::INFO, BLUE, |ui| {
                ui.label(theme::text("Your next restart goes to Safe Mode."));
                if button(ui, "", "Never mind, cancel that", Look::Plain).clicked() {
                    self.send(Job::CancelSafeMode);
                }
            });
        }
    }

    fn clean(&mut self, ui: &mut Ui, v: &View) {
        let started = v.settings.driver.stage == Stage::Cleaning;
        if started {
            callout(ui, icon::HOURGLASS_MEDIUM, CYAN, |ui| {
                ui.label(strong("DDU is working"));
                let text = "It has no window of its own. The screen may go black for a moment. When it's done, the PC restarts by itself and \
                            this app opens on the next step.";
                ui.add(egui::Label::new(muted(text)).wrap());
                progress(ui, None);
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(muted("Nothing happening?"));
                if button(ui, "", "Open DDU's window", Look::Plain).clicked() {
                    self.send(Job::StartDdu { by_hand: true });
                }
                if button(ui, "", "Restart to normal Windows", Look::Plain).clicked() {
                    self.send(Job::Restart(RestartKind::Normal));
                }
            });
            return;
        }
        let gpu = v.hw.main_gpu();
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("You're in Safe Mode"));
            });
            row(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                let name = gpu.map_or("your graphics card", |g| &g.name);
                let text = format!(
                    "One click cleans the driver for {name}. DDU also tells Windows not to install its own driver, then restarts the PC."
                );
                ui.add(egui::Label::new(theme::text(text)).wrap());
                ui.horizontal(|ui| {
                    let known = gpu.is_some_and(|g| g.vendor != Vendor::Other);
                    ui.add_enabled_ui(known && self.busy.is_none(), |ui| {
                        if button(ui, icon::BROOM, "Clean and restart", Look::Primary).clicked() {
                            self.send(Job::StartDdu { by_hand: false });
                        }
                    });
                    if button(ui, "", "Open DDU myself", Look::Plain).clicked() {
                        self.send(Job::StartDdu { by_hand: true });
                    }
                });
                note(
                    ui,
                    icon::INFO,
                    "In DDU's own window: pick GPU, pick your brand, tick the option that stops Windows Update from downloading drivers, \
                     then click \"Clean and restart\".",
                );
            });
        });
        if button(ui, "", "Go back to normal Windows without changing anything", Look::Quiet).clicked() {
            self.send(Job::Restart(RestartKind::Normal));
        }
    }

    fn install(&mut self, ui: &mut Ui, v: &View) {
        let source = driver::source(v.hw.card_maker());
        let blocked = v.is_on(driver::HOLD);
        list(ui, |ui| {
            check_row(
                ui,
                Some(blocked),
                if blocked {
                    "Windows can't install its own driver"
                } else {
                    "Windows could install its own driver first"
                },
                if blocked {
                    "Its driver downloads are off while you do this. It's safe to go online."
                } else {
                    "It downloads one by itself when a card has none. Stop it until yours is in."
                },
                |ui| {
                    if !blocked && button(ui, "", "Stop it for now", Look::Plain).clicked() {
                        self.send(Job::WindowsDrivers(false));
                    }
                },
            );
        });
        ui.horizontal(|ui| {
            let nvidia = source.is_nvcleanstall();
            if nvidia && v.driver.nvcleanstall.is_some() {
                let open = button(ui, icon::PLAY, "Open NVCleanstall", Look::Primary);
                if open.on_hover_text(v.driver.nvcleanstall.as_deref().unwrap_or_default()).clicked() {
                    self.send(Job::StartNvcleanstall);
                }
            } else {
                if button(ui, icon::ARROW_SQUARE_OUT, source.button, Look::Plain).clicked() {
                    self.send(Job::Do(ActionKind::Open(source.page.into())));
                }
                if nvidia && button(ui, "", "I have it", Look::Quiet).on_hover_text("Pick the file yourself").clicked()
                {
                    self.send(Job::PickNvcleanstall);
                }
            }
            ui.add_space(8.0);
            if eye_switch(ui, if self.on_top { Eye::Open } else { Eye::Closed }, false, "Keep this window on top")
                .clicked()
            {
                self.on_top = !self.on_top;
                let level = if self.on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
                ui.ctx().send_viewport_cmd(ViewportCommand::WindowLevel(level));
            }
            ui.label(theme::text("Keep this window on top while I click through it"));
        });
        ui.add_space(12.0);
        for (screen, ticks) in driver::install_steps(v.form, &v.hw) {
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong(screen));
                });
                for t in ticks {
                    let on = v.settings.driver.done.iter().any(|d| d == t.id);
                    row(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            let clicked = tick(ui, on, t.text).clicked();
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(strong(t.text));
                                if !t.hint.is_empty() {
                                    ui.add(egui::Label::new(muted(t.hint)).wrap());
                                }
                            });
                            if clicked {
                                self.send(Job::DriverTick(t.id.into(), !on));
                            }
                        });
                    });
                }
            });
        }
        ui.horizontal(|ui| {
            if button(ui, icon::CHECK, "The new driver is installed", Look::Primary).clicked() {
                if self.on_top {
                    self.on_top = false;
                    ui.ctx().send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
                }
                self.send(Job::DriverStage(Stage::Finish));
                self.send(Job::Look);
            }
            if button(ui, "", "Start over", Look::Quiet).clicked() {
                self.send(Job::DriverStage(Stage::GetReady));
            }
        });
    }

    fn finish(&mut self, ui: &mut Ui, v: &View) {
        // What a new driver wipes, limited to things that suit this PC.
        let cat = self.cat.clone();
        let tweaks: Vec<String> = ["gpu-pstates", "gpu-msi", "gpu-irq", "nvidia-telemetry"]
            .iter()
            .filter_map(|id| cat.tweak(id))
            .filter(|t| t.recommended(v.form, &v.facts) || v.settings.wanted.contains(&t.id))
            .filter(|t| v.status(&t.id).can_change() && !v.is_on(&t.id))
            .map(|t| t.id.clone())
            .collect();
        let nvidia: Vec<String> = match (&v.nvidia, v.hw.nvidia()) {
            (Ok(nv), Some(gpu)) => cat
                .nvidia
                .iter()
                .filter(|t| t.recommended(gpu, v.form) && nv.get(&t.id).is_some_and(|s| !s.status.is_on()))
                .map(|t| t.id.clone())
                .collect(),
            _ => vec![],
        };
        let left = tweaks.len() + nvidia.len();
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong("Last thing"));
            });
            row(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                if left > 0 {
                    ui.label(theme::text(
                        "A new driver starts from zero, so these graphics tweaks need to go back on:",
                    ));
                    for id in &tweaks {
                        let title = cat.tweak(id).map_or("", |t| &t.title);
                        if link(ui, title).clicked()
                            && let Some(tab) = self.tab_of(id)
                        {
                            let ctx = ui.ctx().clone();
                            self.show_tweak(&ctx, id, tab);
                        }
                    }
                    if !nvidia.is_empty() && link(ui, &format!("NVIDIA profile, {} settings", nvidia.len())).clicked() {
                        self.go(Tab::Nvidia);
                    }
                    ui.horizontal(|ui| {
                        if button(ui, icon::CHECK, "Apply all of these", Look::Primary).clicked() {
                            self.send(Job::Apply {
                                tweaks: tweaks.clone(),
                                nvidia: nvidia.clone(),
                                priority: None,
                                plan: None,
                            });
                        }
                    });
                } else {
                    ui.label(
                        RichText::new("All your graphics tweaks are back on. Restart once more and you're done.")
                            .font(body(15.0))
                            .color(TEXT),
                    );
                    ui.horizontal(|ui| {
                        if button(ui, icon::POWER, "Restart now", Look::Primary).clicked() {
                            self.send(Job::DriverStage(Stage::GetReady));
                            self.send(Job::Restart(RestartKind::Normal));
                        }
                    });
                }
            });
        });
        if !v.settings.driver.held.is_empty() {
            list(ui, |ui| {
                check_row(
                    ui,
                    None,
                    "Windows may download drivers again after this",
                    "The app stopped that for the install and puts it back when you click Done or Restart. Keep it off if Windows has \
                     swapped your graphics driver before.",
                    |ui| {
                        if button(ui, "", "Keep it off", Look::Plain).clicked() {
                            self.send(Job::KeepDriversBlocked);
                        }
                    },
                );
            });
        }
        if button(ui, "", "Done", Look::Quiet).clicked() {
            self.send(Job::DriverStage(Stage::GetReady));
            self.go(Tab::Overview);
        }
    }
}

/// The four steps with a line through them.
fn stepper(ui: &mut Ui, at: usize) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let p = ui.painter();
    let step = rect.width() / STEPS.len() as f32;
    for (i, name) in STEPS.iter().enumerate() {
        let x = rect.left() + step * i as f32 + 14.0;
        let y = rect.top() + 14.0;
        if i + 1 < STEPS.len() {
            let color = if i < at { CYAN } else { EDGE };
            p.hline((x + 18.0)..=(x + step - 18.0), y, stroke(1.5, color));
        }
        let (fill, edge, ink) = match i.cmp(&at) {
            std::cmp::Ordering::Less => (CYAN, CYAN, Color32::from_rgb(0x03, 0x14, 0x22)),
            std::cmp::Ordering::Equal => (FUR, CYAN, EYE),
            std::cmp::Ordering::Greater => (SIDEBAR, EDGE, FAINT),
        };
        if i == at {
            glow(ui, pos2(x, y), 24.0, EYE.gamma_multiply(0.28));
        }
        p.circle(pos2(x, y), 13.0, fill, stroke(1.5, edge));
        let label = if i < at { icon::CHECK.to_string() } else { (i + 1).to_string() };
        p.text(pos2(x, y), Align2::CENTER_CENTER, label, bold(13.0), ink);
        let color = if i == at { TEXT } else { MUTED };
        p.text(
            pos2(rect.left() + step * i as f32, rect.top() + 32.0),
            Align2::LEFT_TOP,
            name,
            if i == at { bold(13.0) } else { body(13.0) },
            color,
        );
    }
}

/// A line with a green light, a red one, or none when only you can know.
fn check_row(ui: &mut Ui, good: Option<bool>, name: &str, text: &str, right: impl FnOnce(&mut Ui)) {
    row(ui, |ui| {
        split(
            ui,
            180.0,
            |ui| {
                ui.horizontal_top(|ui| {
                    let (sign, color) = match good {
                        Some(true) => (icon::CHECK_CIRCLE, CYAN),
                        Some(false) => (icon::WARNING_CIRCLE, AMBER),
                        None => (icon::CIRCLE, FAINT),
                    };
                    ui.label(RichText::new(sign).font(body(19.0)).color(color));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(strong(name));
                        ui.add(egui::Label::new(muted(text)).wrap());
                    });
                });
            },
            right,
        );
    });
}
