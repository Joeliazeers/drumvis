//! Practice-room dark theme: coated-head white for the strike line and text,
//! cymbal bronze as the single accent, lane colours for the drums.

use crate::egui;
use crate::egui::{Color32, FontFamily, FontId, RichText, Stroke};
use crate::model::Lane;
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(21, 24, 29);
pub const PANEL: Color32 = Color32::from_rgb(28, 32, 39);
pub const LANE_A: Color32 = Color32::from_rgb(26, 30, 36);
pub const LANE_B: Color32 = Color32::from_rgb(31, 36, 43);
pub const LABEL_BG: Color32 = Color32::from_rgb(24, 27, 33);
pub const WIDGET: Color32 = Color32::from_rgb(42, 48, 58);
pub const WIDGET_HOVER: Color32 = Color32::from_rgb(53, 60, 72);
pub const BORDER: Color32 = Color32::from_rgb(46, 53, 64);
pub const TEXT: Color32 = Color32::from_rgb(230, 226, 218);
pub const TEXT_DIM: Color32 = Color32::from_rgb(156, 164, 176);
pub const BAR_LINE: Color32 = Color32::from_rgb(78, 87, 100);
pub const BEAT_LINE: Color32 = Color32::from_rgb(44, 50, 60);
pub const SUB_LINE: Color32 = Color32::from_rgb(35, 40, 48);
/// Coated drum-head white: playhead / strike column.
pub const HEAD: Color32 = Color32::from_rgb(239, 235, 227);
/// Cymbal bronze.
pub const ACCENT: Color32 = Color32::from_rgb(211, 160, 78);
pub const ON_ACCENT: Color32 = Color32::from_rgb(28, 21, 9);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(92, 72, 42);
pub const LOOP_FILL: Color32 = Color32::from_rgba_premultiplied(34, 27, 14, 70);
pub const OK: Color32 = Color32::from_rgb(132, 196, 150);
pub const WARN: Color32 = Color32::from_rgb(226, 192, 118);
pub const ERROR: Color32 = Color32::from_rgb(232, 138, 132);

/// Font family for numbers read while playing (bar, time, BPM): condensed bold, tabular digits.
pub const NUM_FAMILY: &str = "num";

pub fn num(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(NUM_FAMILY.into()))
}

/// One colour per lane; neighbours are kept distinguishable.
pub fn lane_color(lane: Lane) -> Color32 {
    match lane {
        Lane::Crash => Color32::from_rgb(232, 204, 128),
        Lane::Ride => Color32::from_rgb(196, 170, 128),
        Lane::HiHat => Color32::from_rgb(112, 196, 210),
        Lane::Tom1 => Color32::from_rgb(220, 152, 110),
        Lane::Tom2 => Color32::from_rgb(200, 128, 102),
        Lane::Snare => Color32::from_rgb(236, 128, 128),
        Lane::FloorTom => Color32::from_rgb(178, 116, 96),
        Lane::Kick => Color32::from_rgb(138, 160, 236),
        Lane::HiHatPedal => Color32::from_rgb(110, 154, 164),
    }
}

/// Load system fonts when present (Ubuntu Regular for text, DejaVu Sans Condensed Bold for
/// numbers); egui's bundled fonts remain as fallback.
fn install_fonts(ctx: &egui::Context) {
    let read = |paths: &[&str]| paths.iter().find_map(|p| std::fs::read(p).ok());
    let mut fonts = egui::FontDefinitions::default();
    if let Some(b) = read(&[
        "/usr/share/fonts/truetype/ubuntu/Ubuntu[wdth,wght].ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    ]) {
        fonts.font_data.insert("body".into(), Arc::new(egui::FontData::from_owned(b)));
        if let Some(f) = fonts.families.get_mut(&FontFamily::Proportional) {
            f.insert(0, "body".into());
        }
    }
    let mut num_stack = vec![];
    if let Some(b) = read(&[
        "/usr/share/fonts/truetype/dejavu/DejaVuSansCondensed-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    ]) {
        fonts.font_data.insert(NUM_FAMILY.into(), Arc::new(egui::FontData::from_owned(b)));
        num_stack.push(NUM_FAMILY.to_string());
    }
    num_stack.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name(NUM_FAMILY.into()), num_stack);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.extreme_bg_color = BG;
    v.faint_bg_color = LANE_B;
    v.override_text_color = Some(TEXT);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_DIM);
    v.widgets.inactive.bg_fill = WIDGET;
    v.widgets.inactive.weak_bg_fill = WIDGET;
    v.widgets.hovered.bg_fill = WIDGET_HOVER;
    v.widgets.hovered.weak_bg_fill = WIDGET_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, TEXT_DIM);
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(6);
    }
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.slider_trailing_fill = true;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        use egui::TextStyle;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 5.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.slider_width = 120.0;
        s.spacing.menu_margin = egui::Margin::same(10);
    });
}

/// On/off toggle drawn as a pill: bronze fill when on, plain button when off.
pub fn pill(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let text = if *on { RichText::new(label).color(ON_ACCENT).strong() } else { RichText::new(label).color(TEXT_DIM) };
    let mut b = egui::Button::new(text).corner_radius(14.0).min_size(egui::vec2(0.0, 28.0));
    if *on {
        b = b.fill(ACCENT);
    }
    let r = ui.add(b);
    if r.clicked() {
        *on = !*on;
    }
    r
}

/// Small status light followed by text.
pub fn status_dot(ui: &mut egui::Ui, color: Color32, text: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (r, p) = ui.allocate_painter(egui::vec2(8.0, 8.0), egui::Sense::hover());
        p.circle_filled(r.rect.center(), 4.0, color);
        ui.label(RichText::new(text).color(TEXT_DIM));
    })
    .response
}

/// Muted group heading inside a toolbar row.
pub fn group_label(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(RichText::new(text).color(TEXT_DIM))
}
