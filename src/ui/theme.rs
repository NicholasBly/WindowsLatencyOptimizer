//! Colors and type. The palette is picked from the NB cat logo, the shapes and typefaces from GitHub.

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, Stroke, TextStyle,
    Theme, Vec2,
};
use std::sync::Arc;

/// Behind everything: the dark of the logo's background.
pub const INK: Color32 = Color32::from_rgb(0x0C, 0x12, 0x22);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x09, 0x0E, 0x1B);
pub const PANEL: Color32 = Color32::from_rgb(0x0E, 0x17, 0x2A);
pub const HEADER: Color32 = Color32::from_rgb(0x11, 0x1E, 0x35);
pub const HOVER: Color32 = Color32::from_rgb(0x12, 0x20, 0x38);
pub const CONTROL: Color32 = Color32::from_rgb(0x16, 0x26, 0x40);
/// The cat's fur.
pub const FUR: Color32 = Color32::from_rgb(0x0B, 0x2D, 0x46);
pub const BORDER: Color32 = Color32::from_rgb(0x1D, 0x33, 0x50);
pub const LINE: Color32 = Color32::from_rgb(0x17, 0x27, 0x40);
pub const EDGE: Color32 = Color32::from_rgb(0x2B, 0x4E, 0x70);

/// The letters go from this…
pub const CYAN: Color32 = Color32::from_rgb(0x28, 0xCF, 0xF9);
/// …to this.
pub const BLUE: Color32 = Color32::from_rgb(0x5F, 0x96, 0xD9);
/// The glow of the eyes.
pub const EYE: Color32 = Color32::from_rgb(0x69, 0xF6, 0xFF);
pub const EYE_CORE: Color32 = Color32::from_rgb(0xE4, 0xFC, 0xFC);

pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xF1, 0xF9);
pub const MUTED: Color32 = Color32::from_rgb(0x94, 0xAC, 0xC2);
pub const FAINT: Color32 = Color32::from_rgb(0x6C, 0x86, 0xA0);
pub const AMBER: Color32 = Color32::from_rgb(0xF2, 0xB8, 0x4B);
pub const RED: Color32 = Color32::from_rgb(0xFF, 0x7B, 0x82);

pub const RADIUS: CornerRadius = CornerRadius::same(6);

/// Mixes two colors. 0 is all `a`, 1 is all `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Takes a plain `f32`, so number literals never have to be guessed at.
pub fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke { width, color }
}

fn family(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, family("semibold"))
}

pub fn heading(size: f32) -> FontId {
    FontId::new(size, family("heading"))
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn text(t: impl Into<String>) -> RichText {
    RichText::new(t).font(body(14.0)).color(TEXT)
}

pub fn muted(t: impl Into<String>) -> RichText {
    RichText::new(t).font(body(13.0)).color(MUTED)
}

pub fn strong(t: impl Into<String>) -> RichText {
    RichText::new(t).font(bold(14.0)).color(TEXT)
}

pub fn title(t: impl Into<String>) -> RichText {
    RichText::new(t).font(heading(25.0)).color(TEXT)
}

pub fn code(t: impl Into<String>) -> RichText {
    RichText::new(t).font(mono(12.0)).color(MUTED)
}

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    let mut add = |name: &str, data: &'static [u8]| {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(data)));
    };
    // GitHub's own typefaces.
    add("mona", include_bytes!("../../assets/fonts/MonaSans-Regular.ttf"));
    add("mona-semibold", include_bytes!("../../assets/fonts/MonaSans-SemiBold.ttf"));
    add("mona-mono", include_bytes!("../../assets/fonts/MonaSansMono-Regular.ttf"));
    add("hubot", include_bytes!("../../assets/fonts/HubotSans-Bold.ttf"));
    fonts.font_data.insert("icons".into(), Arc::new(egui_phosphor::Variant::Regular.font_data()));
    let mut set = |f: FontFamily, list: &[&str]| {
        fonts.families.insert(f, list.iter().map(|s| (*s).to_string()).collect());
    };
    set(FontFamily::Proportional, &["mona", "icons"]);
    set(FontFamily::Monospace, &["mona-mono", "icons"]);
    set(family("semibold"), &["mona-semibold", "icons"]);
    set(family("heading"), &["hubot", "icons"]);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Dark);

    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, heading(25.0)),
            (TextStyle::Body, body(14.0)),
            (TextStyle::Button, bold(13.0)),
            (TextStyle::Small, body(12.0)),
            (TextStyle::Monospace, mono(12.5)),
        ]
        .into();
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.menu_margin = Margin::same(8);
        s.spacing.scroll.bar_width = 8.0;
        s.spacing.scroll.floating = true;
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.25;

        let v = &mut s.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(TEXT);
        v.panel_fill = INK;
        v.window_fill = PANEL;
        v.window_stroke = stroke(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = RADIUS;
        v.extreme_bg_color = SIDEBAR;
        v.faint_bg_color = HEADER;
        v.hyperlink_color = CYAN;
        v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x28, 0xCF, 0xF9, 70);
        v.selection.stroke = stroke(1.0, EYE);
        v.warn_fg_color = AMBER;
        v.error_fg_color = RED;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = RADIUS;
            w.fg_stroke = stroke(1.0, TEXT);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = stroke(1.0, BORDER);
        v.widgets.inactive.bg_fill = CONTROL;
        v.widgets.inactive.weak_bg_fill = CONTROL;
        v.widgets.inactive.bg_stroke = stroke(1.0, EDGE);
        v.widgets.hovered.bg_fill = mix(CONTROL, BLUE, 0.2);
        v.widgets.hovered.weak_bg_fill = mix(CONTROL, BLUE, 0.2);
        v.widgets.hovered.bg_stroke = stroke(1.0, BLUE);
        v.widgets.active.bg_fill = mix(CONTROL, BLUE, 0.35);
        v.widgets.active.weak_bg_fill = mix(CONTROL, BLUE, 0.35);
        v.widgets.active.bg_stroke = stroke(1.0, CYAN);
    });
}
