//! The NVIDIA driver profile page.

use super::changed::changed_pill;
use super::theme::*;
use super::tweaks::{note, toggle_set};
use super::widgets::*;
use super::{App, Popup};
use crate::app::{Job, View};
use crate::catalog::NvTweak;
use crate::engine::{State, Status};
use crate::hw::Series;
use crate::watch::What;
use egui::{Align, Layout, Rect, RichText, Ui, pos2};
use egui_phosphor::regular as icon;

impl App {
    pub(super) fn nvidia_page(&mut self, ui: &mut Ui, v: &View) {
        page_header(
            ui,
            "NVIDIA profile",
            "The driver's global settings, the same ones NVIDIA Profile Inspector changes. You don't need Profile Inspector for this.",
        );
        let (Some(gpu), Ok(nv)) = (v.hw.nvidia(), &v.nvidia) else {
            let why = v.nvidia.as_ref().err().cloned().unwrap_or_else(|| "No NVIDIA card found.".into());
            callout(ui, icon::GRAPHICS_CARD, BLUE, |ui| {
                ui.label(strong(why));
                let text = "This page needs an NVIDIA card with its driver installed. Everything else in the app works without one.";
                ui.add(egui::Label::new(muted(text)).wrap());
            });
            return;
        };

        let cat = self.cat.clone();
        let best: Vec<&NvTweak> = cat.nvidia.iter().filter(|t| t.recommended(gpu, v.form)).collect();
        let missing: Vec<(String, bool)> = best
            .iter()
            .filter(|t| !nv.get(&t.id).is_some_and(|s| s.status.is_on()))
            .map(|t| (t.id.clone(), true))
            .collect();
        list(ui, |ui| {
            head(ui, |ui| {
                ui.label(strong(&gpu.name));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(muted(format!("Driver {}", gpu.driver_label())));
                });
            });
            row(ui, |ui| {
                split(
                    ui,
                    220.0,
                    |ui| {
                        let done = best.len() - missing.len();
                        ui.label(strong(format!("{done} of {} recommended settings are on", best.len())));
                        ui.add(
                            egui::Label::new(muted(advice(gpu.series(), v.form == crate::catalog::Form::Laptop)))
                                .wrap(),
                        );
                    },
                    |ui| {
                        ui.add_enabled_ui(!missing.is_empty(), |ui| {
                            if button(ui, icon::CHECK, "Apply best for my card", Look::Primary).clicked() {
                                self.pending.extend(missing.iter().cloned());
                                self.send(Job::SetNvidia(missing.clone()));
                            }
                        });
                    },
                );
            });
            row(ui, |ui| {
                ui.horizontal(|ui| {
                        if button(ui, icon::DOWNLOAD_SIMPLE, "Import a .nip file", Look::Plain).clicked() {
                            self.send(Job::ImportNip);
                        }
                        if button(ui, icon::FLOPPY_DISK, "Save as .nip", Look::Plain).clicked() {
                            self.send(Job::ExportNip);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Reset to NVIDIA defaults", Look::Danger).clicked() {
                                self.popup = Some(Popup::Confirm {
                                    title: "Reset the global profile?".into(),
                                    text: "Every global setting goes back to what NVIDIA ships, including ones you changed in NVIDIA \
                                           Control Panel. Per-game settings stay. A backup is saved first."
                                        .into(),
                                    yes: "Reset it",
                                    danger: true,
                                    other: None,
                                    job: Job::ResetNvidia,
                                });
                            }
                        });
                    });
            });
        });

        let mut sections: Vec<&str> = Vec::new();
        // Switches for other card series would only be confusing here.
        let shown = |t: &&NvTweak| t.fits_series(gpu);
        for t in cat.nvidia.iter().filter(shown) {
            if !sections.contains(&t.section.as_str()) {
                sections.push(&t.section);
            }
        }
        for section in sections {
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong(section));
                });
                for t in cat.nvidia.iter().filter(shown).filter(|t| t.section == section) {
                    self.nvidia_row(ui, v, t);
                }
            });
        }
        if let Some(g) = cat.guides.iter().find(|g| g.id == "nvcp") {
            list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong("Steps you do yourself"));
                });
                self.guide_row(ui, v, g);
            });
        }
    }

    pub(super) fn nvidia_row(&mut self, ui: &mut Ui, v: &View, t: &NvTweak) {
        let unknown = State { status: Status::Unknown("The driver didn't answer.".into()), lines: vec![] };
        let state = v.nvidia.as_ref().ok().and_then(|nv| nv.get(&t.id)).cloned().unwrap_or(unknown);
        let open_id = format!("nvidia-{}", t.id);
        let open = self.open.contains(&open_id);
        let start = ui.cursor().min;
        row(ui, |ui| {
            split(
                ui,
                170.0,
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(strong(&t.title));
                        changed_pill(ui, v, &What::Nvidia(t.id.clone()));
                    });
                    ui.add(egui::Label::new(muted(&t.summary)).wrap());
                    if let Status::Partial { on, total } = state.status {
                        let text = format!("{on} of {total} settings are on. Click the switch to finish it.");
                        ui.add(egui::Label::new(RichText::new(text).font(body(13.0)).color(AMBER)).wrap());
                    }
                },
                |ui| {
                    match &state.status {
                        Status::Blocked(why) | Status::Unknown(why) => {
                            ui.add(egui::Label::new(RichText::new(why).font(body(12.5)).color(FAINT)).wrap());
                        }
                        status => {
                            let waiting = self.pending.get(&t.id).copied();
                            let eye = match waiting {
                                Some(true) => Eye::Open,
                                Some(false) => Eye::Closed,
                                None => eye_for(status),
                            };
                            if eye_switch(ui, eye, waiting.is_some(), &t.title).clicked() && waiting.is_none() {
                                let on = *status != Status::On;
                                self.pending.insert(t.id.clone(), on);
                                self.send(Job::SetNvidia(vec![(t.id.clone(), on)]));
                            }
                        }
                    }
                    ui.add_space(2.0);
                    if expander(ui, open, &t.title) {
                        toggle_set(&mut self.open, &open_id);
                    }
                },
            );
            if open {
                ui.add_space(12.0);
                egui::Frame::new().fill(SIDEBAR).corner_radius(RADIUS).inner_margin(14.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    changes(ui, &state, "NVIDIA default");
                    ui.add_space(8.0);
                    for n in &t.notes {
                        note(ui, icon::INFO, n);
                    }
                    note(ui, icon::LIGHTNING, "Works the next time a game starts.");
                });
            }
        });
        let end = pos2(ui.max_rect().right(), ui.cursor().min.y);
        self.mark_found(ui, &t.id, Rect::from_min_max(start, end));
    }
}

/// Why these settings fit this card.
fn advice(series: Series, laptop: bool) -> String {
    let dlss = match series {
        Series::Rtx20 | Series::Rtx30 => {
            format!("Your {} card runs DLSS preset K best. The newer presets cost it too many frames.", series.label())
        }
        Series::Rtx40 | Series::Rtx50 => {
            format!(
                "Your {} card can run the newest DLSS presets, so NVIDIA picks one for each quality mode.",
                series.label()
            )
        }
        _ => "Your card has no DLSS, so those switches are hidden.".to_string(),
    };
    let power = if laptop { " Maximum performance mode is left out to save battery." } else { "" };
    dlss + power
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advice_matches_the_card() {
        assert!(advice(Series::Rtx30, false).contains("preset K"));
        assert!(advice(Series::Rtx50, true).contains("battery"));
        assert!(advice(Series::Gtx10, false).contains("no DLSS"));
    }
}
