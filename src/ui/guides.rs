//! Things a program can't do for you, as steps with buttons that open the right place.

use super::App;
use super::theme::{self, *};
use super::tweaks::{note, toggle_set};
use super::widgets::*;
use crate::app::{Job, View};
use crate::catalog::{ActionKind, Guide};
use egui::{Align, Color32, Layout, Rect, RichText, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

fn sign(name: &str) -> &'static str {
    match name {
        "cpu" => icon::CPU,
        "monitor" => icon::MONITOR,
        "mouse" => icon::MOUSE,
        "gamepad" => icon::GAME_CONTROLLER,
        "gpu" => icon::GRAPHICS_CARD,
        "circuitry" => icon::CIRCUITRY,
        "sliders" => icon::SLIDERS,
        "discord" => icon::DISCORD_LOGO,
        "broom" => icon::BROOM,
        "shield" => icon::SHIELD_CHECK,
        "gauge" => icon::GAUGE,
        "eye-slash" => icon::EYE_SLASH,
        "download" => icon::DOWNLOAD_SIMPLE,
        "refresh" => icon::ARROWS_CLOCKWISE,
        "chart" => icon::CHART_BAR,
        "windows" => icon::WINDOWS_LOGO,
        _ => icon::LIST_CHECKS,
    }
}

impl App {
    pub(super) fn guides_page(&mut self, ui: &mut Ui, v: &View) {
        page_header(
            ui,
            "Guided steps",
            "These need your hands: hardware menus, other programs, and settings Windows doesn't let apps change. Each one opens the \
             right place and tells you what to click.",
        );
        let cat = self.cat.clone();
        let mut groups: Vec<&str> = Vec::new();
        for g in &cat.guides {
            if !groups.contains(&g.group.as_str()) {
                groups.push(&g.group);
            }
        }
        for group in groups {
            let guides: Vec<&Guide> =
                cat.guides.iter().filter(|g| g.group == group && g.needs.iter().all(|n| v.facts.has(n))).collect();
            if guides.is_empty() {
                continue;
            }
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong(group));
                });
                for g in guides {
                    self.guide_row(ui, v, g);
                }
            });
        }
    }

    pub(super) fn guide_row(&mut self, ui: &mut Ui, v: &View, g: &Guide) {
        let id = format!("guide-{}", g.id);
        let open = self.open.contains(&id);
        let done = v.settings.guides_done.contains(&g.id);
        let start = ui.cursor().min;
        row(ui, |ui| {
            split(
                ui,
                130.0,
                |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.label(RichText::new(sign(&g.icon)).font(body(20.0)).color(if done { FAINT } else { CYAN }));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(if done { strong(&g.title).color(MUTED) } else { strong(&g.title) });
                            ui.add(egui::Label::new(muted(&g.why)).wrap());
                        });
                    });
                },
                |ui| {
                    if button(ui, "", if open { "Hide" } else { "Show me" }, Look::Quiet).clicked() {
                        toggle_set(&mut self.open, &id);
                    }
                    if done {
                        side_text(ui, &format!("{} Done", icon::CHECK), CYAN);
                    }
                },
            );
            if open {
                ui.add_space(10.0);
                self.guide_body(ui, g, done);
            }
        });
        let end = pos2(ui.max_rect().right(), ui.cursor().min.y);
        self.mark_found(ui, &id, Rect::from_min_max(start, end));
    }

    fn guide_body(&mut self, ui: &mut Ui, g: &Guide, done: bool) {
        ui.spacing_mut().item_spacing.y = 8.0;
        if let Some(w) = &g.warn {
            callout(ui, icon::WARNING, AMBER, |ui| {
                ui.add(egui::Label::new(theme::text(w)).wrap());
            });
            ui.add_space(4.0);
        }
        steps(ui, &g.steps);
        for t in &g.tables {
            ui.add_space(4.0);
            ui.label(strong(&t.title));
            egui::Frame::new().stroke(stroke(1.0, BORDER)).fill(SIDEBAR).corner_radius(RADIUS).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, [name, value]) in t.rows.iter().enumerate() {
                    if i > 0 {
                        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), stroke(1.0, LINE));
                    }
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            let half = ui.available_width() * 0.56;
                            ui.allocate_ui_with_layout(vec2(half, 0.0), Layout::top_down(Align::Min), |ui| {
                                ui.set_width(half);
                                ui.add(egui::Label::new(theme::text(name).size(13.0)).wrap());
                            });
                            ui.add(
                                egui::Label::new(RichText::new(value).font(bold(13.0)).color(value_color(value)))
                                    .wrap(),
                            );
                        });
                    });
                }
            });
            if let Some(n) = &t.note {
                note(ui, icon::INFO, n);
            }
        }
        for n in &g.notes {
            note(ui, icon::INFO, n);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (i, a) in g.actions.iter().enumerate() {
                let sign = match &a.what {
                    ActionKind::Open(link) if link.starts_with("https") => icon::ARROW_SQUARE_OUT,
                    ActionKind::Terminal(_) => icon::TERMINAL_WINDOW,
                    ActionKind::Copy(_) => icon::COPY,
                    _ => "",
                };
                let r = button(ui, sign, &a.label, if i == 0 { Look::Primary } else { Look::Plain });
                let r = match &a.what {
                    ActionKind::Terminal(command) => {
                        r.on_hover_text(format!("Runs this in PowerShell as administrator:\n{command}"))
                    }
                    ActionKind::Open(link) if link.starts_with("https") => r.on_hover_text(link),
                    _ => r,
                };
                if r.clicked() {
                    let ctx = ui.ctx().clone();
                    self.act(&ctx, &a.what);
                }
            }
            let label = if done { "Not done after all" } else { "Mark as done" };
            if button(ui, if done { "" } else { icon::CHECK }, label, Look::Quiet).clicked() {
                self.send(Job::GuideDone(g.id.clone(), !done));
            }
        });
    }
}

fn value_color(value: &str) -> Color32 {
    if value.starts_with("Disabled") || value.starts_with("Auto") { MUTED } else { CYAN }
}

/// Numbered steps with the numbers in a column of their own.
pub(super) fn steps(ui: &mut Ui, list: &[String]) {
    for (i, s) in list.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.allocate_ui_with_layout(vec2(18.0, 0.0), Layout::top_down(Align::Max), |ui| {
                ui.set_width(18.0);
                ui.label(RichText::new((i + 1).to_string()).font(bold(14.0)).color(BLUE));
            });
            ui.add(egui::Label::new(theme::text(s)).wrap());
        });
    }
}
