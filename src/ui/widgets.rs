//! The pieces every page is built from.

use super::theme::{self, *};
use crate::engine::{Now, State, Status};
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Mesh, Pos2, Rect, Response, RichText,
    Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};
use egui_phosphor::regular as icon;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Primary,
    Plain,
    Danger,
    /// Just text until you point at it.
    Quiet,
}

/// A GitHub-style button, optionally with an icon in front.
pub fn button(ui: &mut Ui, icon: &str, label: &str, look: Look) -> Response {
    let enabled = ui.is_enabled();
    let galley =
        |ui: &Ui, t: &str, font: egui::FontId| ui.painter().layout_no_wrap(t.to_string(), font, Color32::PLACEHOLDER);
    let text = galley(ui, label, bold(13.0));
    let sign = (!icon.is_empty()).then(|| galley(ui, icon, body(16.0)));
    let gap = if sign.is_some() && !label.is_empty() { 7.0 } else { 0.0 };
    let pad = if look == Look::Quiet { 8.0 } else { 13.0 };
    let width = sign.as_ref().map_or(0.0, |s| s.size().x) + gap + text.size().x + pad * 2.0;
    let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    if !ui.is_rect_visible(rect) {
        return r;
    }
    let hot = enabled && (r.hovered() || r.has_focus());
    let down = enabled && r.is_pointer_button_down_on();
    let p = ui.painter();
    let (fill, edge, ink) = match look {
        Look::Primary => {
            let t = if down {
                0.25
            } else if hot {
                0.0
            } else {
                0.12
            };
            (mix(CYAN, BLUE, t), Color32::TRANSPARENT, Color32::from_rgb(0x03, 0x14, 0x22))
        }
        Look::Plain => {
            let t = if down {
                0.35
            } else if hot {
                0.2
            } else {
                0.0
            };
            (mix(CONTROL, BLUE, t), if hot { BLUE } else { EDGE }, TEXT)
        }
        Look::Danger => {
            let t = if down {
                0.35
            } else if hot {
                0.22
            } else {
                0.0
            };
            (mix(CONTROL, RED, t), if hot { RED } else { EDGE }, RED)
        }
        Look::Quiet => {
            (if hot { HOVER } else { Color32::TRANSPARENT }, Color32::TRANSPARENT, if hot { EYE } else { CYAN })
        }
    };
    // Greyed out, every button is a plain one: dark text on a dimmed bright button can't be read.
    // The dimming itself comes from egui.
    let (fill, edge, ink) = match (enabled, look) {
        (true, _) => (fill, edge, ink),
        (false, Look::Quiet) => (Color32::TRANSPARENT, Color32::TRANSPARENT, TEXT),
        (false, _) => (CONTROL, EDGE, TEXT),
    };
    p.rect(rect, RADIUS, fill, stroke(1.0, edge), StrokeKind::Inside);
    focus_ring(ui, &r, rect);
    let mut x = rect.left() + pad;
    if let Some(s) = sign {
        p.galley(pos2(x, rect.center().y - s.size().y / 2.0), s.clone(), ink);
        x += s.size().x + gap;
    }
    p.galley(pos2(x, rect.center().y - text.size().y / 2.0), text, ink);
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

/// Shows which control the keyboard is on.
fn focus_ring(ui: &Ui, r: &Response, rect: Rect) {
    if r.has_focus() {
        ui.painter().rect_stroke(rect.expand(3.0), CornerRadius::same(9), stroke(1.5, EYE), StrokeKind::Inside);
    }
}

pub fn link(ui: &mut Ui, label: &str) -> Response {
    let r = ui.add(egui::Label::new(RichText::new(label).font(body(13.0)).color(CYAN)).sense(Sense::click()));
    if r.hovered() || r.has_focus() {
        let y = r.rect.bottom() - 1.0;
        ui.painter().hline(r.rect.x_range(), y, stroke(1.0, CYAN));
    }
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// Where a switch is, for drawing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Eye {
    Closed,
    /// Some of the settings are on.
    Half,
    Open,
}

/// The app's switch: one of the logo cat's eyes, inside a stretched version of the logo's hexagon.
/// Off, the eye is shut. On, it slides over, opens and glows.
pub fn eye_switch(ui: &mut Ui, eye: Eye, busy: bool, name: &str) -> Response {
    let enabled = ui.is_enabled();
    let (rect, r) = ui.allocate_exact_size(vec2(50.0, 26.0), Sense::click());
    let on = eye != Eye::Closed;
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, on, name));
    if !ui.is_rect_visible(rect) {
        return r;
    }
    let target = match eye {
        Eye::Closed => 0.0,
        Eye::Half => 0.5,
        Eye::Open => 1.0,
    };
    let t = ui.ctx().animate_value_with_time(r.id, target, 0.14);
    let hot = enabled && r.hovered();
    // egui dims it some more.
    let dim = if enabled { 1.0 } else { 0.7 };
    let c = rect.center();
    let p = ui.painter();

    // The hexagon.
    let (w, h) = (rect.width() / 2.0 - 1.0, rect.height() / 2.0 - 2.0);
    let slant = h * 0.62;
    let hexagon = vec![
        c + vec2(-w, 0.0),
        c + vec2(-w + slant, -h),
        c + vec2(w - slant, -h),
        c + vec2(w, 0.0),
        c + vec2(w - slant, h),
        c + vec2(-w + slant, h),
    ];
    let fill = mix(SIDEBAR, FUR, t).gamma_multiply(dim);
    let edge = if hot { mix(BLUE, EYE, t) } else { mix(EDGE, CYAN, t) }.gamma_multiply(dim);
    p.add(Shape::convex_polygon(hexagon, fill, stroke(1.5, edge)));

    // The eye. Its inner corner points down and in, like in the logo.
    let at = pos2(c.x + (t - 0.5) * 18.0, c.y);
    let open = 1.5 + 3.8 * t;
    if t > 0.05 {
        glow(ui, at, 15.0, EYE.gamma_multiply(0.42 * t * dim));
    }
    let color = mix(MUTED, EYE, t).gamma_multiply(dim);
    p.add(Shape::convex_polygon(almond(at, 8.5, open), color, Stroke::NONE));
    if t > 0.3 {
        p.add(Shape::convex_polygon(
            almond(at + vec2(0.3, -0.2), 4.6, open * 0.62),
            EYE_CORE.gamma_multiply(dim),
            Stroke::NONE,
        ));
    }
    if busy {
        let a = ui.input(|i| i.time) as f32 * 5.0;
        for k in 0..3 {
            let v = Vec2::angled(a + k as f32 * 0.5) * 11.0;
            p.circle_filled(c + v * vec2(1.9, 0.9), 1.4, EYE);
        }
        ui.ctx().request_repaint();
    }
    focus_ring(ui, &r, rect);
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

/// A leaf shape: pointed at both ends, tilted a little.
fn almond(at: Pos2, half_width: f32, half_height: f32) -> Vec<Pos2> {
    const STEPS: i32 = 9;
    let tilt = 0.22;
    let point = |u: f32, side: f32| {
        // u goes from -1 to 1 along the eye.
        let y = side * half_height * (1.0 - u * u).max(0.0).powf(0.85);
        at + vec2(u * half_width, y - u * half_width * tilt)
    };
    let top = (0..=STEPS).map(|i| point(i as f32 / STEPS as f32 * 2.0 - 1.0, -1.0));
    let bottom = (1..STEPS).rev().map(|i| point(i as f32 / STEPS as f32 * 2.0 - 1.0, 1.0));
    top.chain(bottom).collect()
}

/// A soft round light.
pub fn glow(ui: &Ui, at: Pos2, radius: f32, color: Color32) {
    const SPOKES: u32 = 20;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(at, color);
    for i in 0..SPOKES {
        let a = i as f32 / SPOKES as f32 * std::f32::consts::TAU;
        mesh.colored_vertex(at + Vec2::angled(a) * radius, Color32::TRANSPARENT);
        mesh.add_triangle(0, i + 1, (i + 1) % SPOKES + 1);
    }
    ui.painter().add(Shape::mesh(mesh));
}

pub fn eye_for(status: &Status) -> Eye {
    match status {
        Status::On | Status::Already(_) => Eye::Open,
        Status::Partial { .. } => Eye::Half,
        _ => Eye::Closed,
    }
}

/// Text on the right side of a row, as tall as a switch so the two line up.
pub fn side_text(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), body(13.0), color);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x, 26.0), Sense::hover());
    ui.painter().galley(pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, color);
    r
}

/// GitHub's language dot, used for how careful to be.
pub fn dot(ui: &mut Ui, color: Color32, label: &str) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (rect, _) = ui.allocate_exact_size(vec2(9.0, 16.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        ui.label(RichText::new(label).font(body(12.0)).color(color));
    })
    .response
}

/// A small outlined label.
pub fn pill(ui: &mut Ui, label: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), bold(11.5), color);
    let (rect, r) = ui.allocate_exact_size(galley.size() + vec2(14.0, 5.0), Sense::hover());
    ui.painter().rect_stroke(rect, CornerRadius::same(10), stroke(1.0, color.gamma_multiply(0.6)), StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    r
}

/// A bordered list, like the file list on a repo page. Start it with a [`head`], then add [`row`]s.
pub fn list(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    Frame::new().fill(PANEL).stroke(stroke(1.0, BORDER)).corner_radius(RADIUS).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        content(ui);
    });
    ui.add_space(20.0);
}

/// The bar at the top of a [`list`].
pub fn head(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let top = CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
    Frame::new().fill(HEADER).corner_radius(top).inner_margin(Margin::symmetric(16, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(content);
    });
}

/// One line of a [`list`], with a thin line above it.
pub fn row<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y + 0.5, stroke(1.0, BORDER));
    Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// Text on the left that wraps, controls on the right that don't.
pub fn split(ui: &mut Ui, right_width: f32, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let width = (ui.available_width() - right_width - 16.0).max(120.0);
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 3.0;
            // Lines the first line of text up with the middle of the switch or button.
            ui.add_space(4.0);
            left(ui);
        });
        ui.with_layout(Layout::right_to_left(Align::Min), right);
    });
}

/// A colored strip with a message, for things worth stopping at.
pub fn callout(ui: &mut Ui, sign: &str, color: Color32, content: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(mix(PANEL, color, 0.08))
        .stroke(stroke(1.0, mix(BORDER, color, 0.45)))
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(14, 11))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(sign).font(body(18.0)).color(color));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    content(ui);
                });
            });
        });
}

/// Two or more choices where one is picked.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, current: T, options: &[(T, &str, &str)]) -> Option<T> {
    let texts: Vec<_> = options
        .iter()
        .map(|(value, sign, label)| {
            let color = if *value == current { TEXT } else { MUTED };
            ui.painter().layout_no_wrap(format!("{sign}  {label}"), bold(13.0), color)
        })
        .collect();
    let widths: Vec<f32> = texts.iter().map(|t| t.size().x + 24.0).collect();
    let (whole, r) = ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 6.0, 34.0), Sense::hover());
    ui.painter().rect(whole, RADIUS, SIDEBAR, stroke(1.0, EDGE), StrokeKind::Inside);
    let mut picked = None;
    let mut x = whole.left() + 3.0;
    for (((value, _, label), text), width) in options.iter().zip(texts).zip(widths) {
        let rect = Rect::from_min_size(pos2(x, whole.top() + 3.0), vec2(width, whole.height() - 6.0));
        x += width;
        let on = *value == current;
        let r = ui.interact(rect, r.id.with(*label), Sense::click());
        r.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, on, *label));
        if on || r.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(4), if on { CONTROL } else { HOVER });
        }
        focus_ring(ui, &r, rect);
        ui.painter().galley(rect.center() - text.size() / 2.0, text, TEXT);
        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
            picked = Some(*value);
        }
    }
    picked
}

/// A square tick box. The usual one is hard to see on a dark background.
pub fn tick(ui: &mut Ui, on: bool, name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, name));
    let edge = if on || r.hovered() { CYAN } else { FAINT };
    let fill = if on { CYAN } else { SIDEBAR };
    ui.painter().rect(rect, CornerRadius::same(4), fill, stroke(1.5, edge), StrokeKind::Inside);
    if on {
        let ink = Color32::from_rgb(0x03, 0x14, 0x22);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::CHECK, bold(13.0), ink);
    }
    focus_ring(ui, &r, rect);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// An arrow that turns when its row is open. Returns true when clicked.
pub fn expander(ui: &mut Ui, open: bool, name: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, true, format!("Details for {name}")));
    if r.hovered() {
        ui.painter().rect_filled(rect, RADIUS, CONTROL);
    }
    let sign = if open { icon::CARET_UP } else { icon::CARET_DOWN };
    let color = if r.hovered() { TEXT } else { FAINT };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, sign, body(15.0), color);
    focus_ring(ui, &r, rect);
    r.on_hover_text("Show exactly what this changes").on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// The "now / with the tweak / Windows default" table. Returns a registry key if one was clicked.
pub fn changes(ui: &mut Ui, state: &State, last_column: &str) -> Option<crate::reg::Key> {
    let mut clicked = None;
    let lines: Vec<_> = state.lines.iter().filter(|l| !(l.on.is_empty() && l.off.is_empty())).collect();
    if lines.is_empty() {
        return None;
    }
    let width = ui.available_width();
    let columns = [0.40, 0.20, 0.20, 0.20].map(|f| f * width);
    let cells = |ui: &mut Ui, texts: [RichText; 4]| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (t, w) in texts.into_iter().zip(columns) {
                ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    ui.add_space(1.0);
                    ui.add(egui::Label::new(t).wrap());
                });
            }
        });
    };
    let head = |t: &str| RichText::new(t).font(bold(12.0)).color(MUTED);
    ui.spacing_mut().item_spacing.y = 4.0;
    cells(ui, [head("Setting"), head("Right now"), head("With the tweak"), head(last_column)]);
    let mut key = None;
    for l in lines {
        if l.key != key {
            key.clone_from(&l.key);
            if let Some(k) = &l.key {
                ui.add_space(3.0);
                let label = RichText::new(k.to_string()).font(mono(11.5)).color(FAINT);
                let r = ui.add(egui::Label::new(label).wrap().sense(Sense::click()));
                if r.on_hover_text("Open in Registry Editor").on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    clicked = Some(k.clone());
                }
            }
        }
        let now = match l.state {
            Now::On => EYE,
            Now::Unknown => AMBER,
            _ => TEXT,
        };
        let cell = |t: &str, c: Color32| RichText::new(t).font(mono(12.0)).color(c);
        cells(ui, [cell(&l.what, TEXT), cell(&l.now, now), cell(&l.on, MUTED), cell(&l.off, MUTED)]);
    }
    clicked
}

/// A thin progress line. `None` just moves back and forth.
pub fn progress(ui: &mut Ui, part: Option<f32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    let round = CornerRadius::same(2);
    ui.painter().rect_filled(rect, round, SIDEBAR);
    let bar = match part {
        Some(f) => Rect::from_min_size(rect.min, vec2(rect.width() * f.clamp(0.02, 1.0), rect.height())),
        None => {
            let t = (ui.input(|i| i.time) as f32 * 1.6).sin() * 0.5 + 0.5;
            ui.ctx().request_repaint();
            let w = rect.width() * 0.25;
            Rect::from_min_size(pos2(rect.left() + (rect.width() - w) * t, rect.top()), vec2(w, rect.height()))
        }
    };
    ui.painter().rect_filled(bar, round, CYAN);
}

pub fn space(ui: &mut Ui, amount: f32) {
    ui.add_space(amount);
}

/// Page title with a line of explanation under it.
pub fn page_header(ui: &mut Ui, title: &str, text: &str) {
    ui.label(theme::title(title));
    ui.add(egui::Label::new(RichText::new(text).font(body(14.0)).color(MUTED)).wrap());
    ui.add_space(16.0);
}
