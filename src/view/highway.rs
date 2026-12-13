//! The note highway: one horizontal lane per drum, fixed playhead, notes scroll left.

/// Playhead position as a fraction of the lane area width.
pub const PLAYHEAD_FRAC: f32 = 0.2;

use super::icons::{self, Icons};
use super::theme::{self, lane_color};
use crate::egui;
use crate::model::{bar_len_beats, Articulation, Lane, Note};
use crate::egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke};

/// Screen x of `beat` given the current position.
pub fn beat_to_x(beat: f64, pos_beat: f64, left: f32, width: f32, beats_visible: f64) -> f32 {
    left + width * PLAYHEAD_FRAC + ((beat - pos_beat) / beats_visible.max(0.25)) as f32 * width
}

/// A bar for drawing: start beat, meter and 0-based index.
#[derive(Debug, Clone, Copy)]
pub struct BarMark {
    pub start: f64,
    pub num: u8,
    pub den: u8,
    pub index: usize,
}

pub struct HighwayInput<'a> {
    pub lanes: &'a [Lane],
    /// Sorted by beat.
    pub notes: &'a [Note],
    pub bars: &'a [BarMark],
    pub pos_beat: f64,
    pub beats_visible: f64,
    pub loop_beats: Option<(f64, f64)>,
    /// How long (in beats) a just-played note stays highlighted.
    pub flash_beats: f64,
    /// Message shown when there are no lanes.
    pub empty_hint: &'a str,
    pub overlay: Option<&'a str>,
    /// Drum icons drawn inside notes and next to lane labels (if loaded).
    pub icons: Option<&'a Icons>,
}

const LABEL_W: f32 = 132.0;
const LABEL_ICON: f32 = 20.0;
/// Largest note radius (px); big enough to read from behind the kit.
const MAX_NOTE_R: f32 = 22.0;
const HEADER_H: f32 = 28.0;

/// Centre of the lane area for a highway drawn in `full` (used to place the empty-state buttons).
pub fn content_center(full: Rect) -> Pos2 {
    Rect::from_min_max(pos2(full.left() + LABEL_W, full.top() + HEADER_H), full.max).center()
}

/// Draw the highway into the available space. Returns the response (for zoom/scroll).
pub fn draw(ui: &mut egui::Ui, inp: &HighwayInput) -> egui::Response {
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let full = resp.rect;
    painter.rect_filled(full, 0.0, theme::BG);

    let area = Rect::from_min_max(pos2(full.left() + LABEL_W, full.top() + HEADER_H), full.max);
    let rows = inp.lanes.len().max(1);
    let lane_h = (area.height() / rows as f32).clamp(18.0, 120.0);
    let lanes_h = lane_h * rows as f32;
    let top = area.top() + ((area.height() - lanes_h) / 2.0).max(0.0);
    let lanes_rect = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), lanes_h));
    let x_of = |b: f64| beat_to_x(b, inp.pos_beat, area.left(), area.width(), inp.beats_visible);
    let first_vis = inp.pos_beat - inp.beats_visible * PLAYHEAD_FRAC as f64 - 1.0;
    let last_vis = inp.pos_beat + inp.beats_visible * (1.0 - PLAYHEAD_FRAC as f64) + 1.0;
    let px = x_of(inp.pos_beat);
    // Size notes so neighbouring 8th notes (half a beat apart) never touch.
    let px_per_beat = area.width() / inp.beats_visible.max(0.25) as f32;
    let base_r = (lane_h * 0.32).min(px_per_beat * 0.18).clamp(3.5, MAX_NOTE_R);

    // How strongly each lane was just hit (drives the target ring and the label).
    let mut lane_hit = vec![0.0_f32; inp.lanes.len()];
    let from = inp.notes.partition_point(|n| n.beat < inp.pos_beat - inp.flash_beats);
    for n in &inp.notes[from..] {
        if n.beat > inp.pos_beat {
            break;
        }
        if let Some(row) = inp.lanes.iter().position(|l| *l == n.lane) {
            let f = 1.0 - ((inp.pos_beat - n.beat) / inp.flash_beats.max(1e-6)) as f32;
            lane_hit[row] = lane_hit[row].max(f.clamp(0.0, 1.0));
        }
    }

    // Lane backgrounds + labels.
    painter.rect_filled(Rect::from_min_max(full.min, pos2(full.left() + LABEL_W, full.bottom())), 0.0, theme::LABEL_BG);
    for (i, lane) in inp.lanes.iter().enumerate() {
        let y = top + i as f32 * lane_h;
        let c = lane_color(*lane);
        let hit = lane_hit[i];
        let row = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), lane_h));
        painter.rect_filled(row, 0.0, if i % 2 == 0 { theme::LANE_A } else { theme::LANE_B });
        let label = Rect::from_min_size(pos2(full.left(), y), vec2(LABEL_W, lane_h));
        if hit > 0.0 {
            painter.rect_filled(label, 0.0, c.gamma_multiply(0.14 * hit));
        }
        painter.rect_filled(Rect::from_min_size(label.min, vec2(4.0, lane_h)), 0.0, c.gamma_multiply(0.55 + 0.45 * hit));
        let cy = y + lane_h / 2.0;
        let text_c = lerp_color(theme::TEXT_DIM, theme::TEXT, hit);
        if let Some(ic) = inp.icons {
            ic.paint(&painter, *lane, pos2(full.left() + 16.0 + LABEL_ICON / 2.0, cy), LABEL_ICON, lerp_color(c.gamma_multiply(0.85), c, hit));
        }
        painter.text(pos2(full.left() + 24.0 + LABEL_ICON, cy), Align2::LEFT_CENTER, lane.label(), FontId::proportional(14.0), text_c);
    }
    if inp.lanes.is_empty() {
        painter.rect_filled(lanes_rect, 0.0, theme::LANE_A);
    }

    let clip = painter.with_clip_rect(Rect::from_min_max(pos2(area.left(), full.top()), full.max));

    // Loop region.
    if let Some((a, b)) = inp.loop_beats {
        let r = Rect::from_x_y_ranges(x_of(a).max(area.left())..=x_of(b).min(area.right()), full.top()..=full.bottom());
        if r.width() > 0.0 {
            clip.rect_filled(r, 0.0, theme::LOOP_FILL);
            for x in [x_of(a), x_of(b)] {
                clip.line_segment([pos2(x, full.top()), pos2(x, full.bottom())], Stroke::new(1.5_f32, theme::ACCENT.gamma_multiply(0.7)));
            }
        }
    }

    // Grid: bars, beats, subdivisions.
    for bar in inp.bars.iter().filter(|b| b.start + bar_len_beats(b.num, b.den) >= first_vis && b.start <= last_vis) {
        let step = 4.0 / bar.den.max(1) as f64;
        for j in 0..bar.num.max(1) as usize {
            let beat = bar.start + j as f64 * step;
            let x = x_of(beat);
            if j > 0 {
                clip.line_segment([pos2(x, lanes_rect.top()), pos2(x, lanes_rect.bottom())], Stroke::new(1.0_f32, theme::BEAT_LINE));
                clip.line_segment([pos2(x, full.top() + HEADER_H - 6.0), pos2(x, full.top() + HEADER_H)], Stroke::new(1.0_f32, theme::BAR_LINE));
            }
            let xs = x_of(beat + step / 2.0);
            clip.line_segment([pos2(xs, lanes_rect.top()), pos2(xs, lanes_rect.bottom())], Stroke::new(1.0_f32, theme::SUB_LINE));
        }
        let x = x_of(bar.start);
        clip.line_segment([pos2(x, full.top() + 4.0), pos2(x, lanes_rect.bottom())], Stroke::new(1.5_f32, theme::BAR_LINE));
        clip.text(pos2(x + 6.0, full.top() + 5.0), Align2::LEFT_TOP, format!("{}", bar.index + 1), theme::num(15.0), theme::TEXT_DIM);
    }

    // Strike column: a soft band at the playhead with one target ring per lane.
    let band_w = (base_r * 2.8).max(14.0);
    clip.rect_filled(
        Rect::from_x_y_ranges(px - band_w / 2.0..=px + band_w / 2.0, lanes_rect.top()..=lanes_rect.bottom()),
        0.0,
        theme::HEAD.gamma_multiply(0.05),
    );
    for (i, lane) in inp.lanes.iter().enumerate() {
        let c = lane_color(*lane);
        let y = top + i as f32 * lane_h + lane_h / 2.0;
        let hit = lane_hit[i];
        if hit > 0.0 {
            clip.circle_filled(pos2(px, y), base_r + 5.0, c.gamma_multiply(0.28 * hit));
        }
        clip.circle_stroke(pos2(px, y), base_r + 4.0, Stroke::new(1.5_f32 + 1.5 * hit, c.gamma_multiply(0.35 + 0.65 * hit)));
    }

    // Notes.
    let start = inp.notes.partition_point(|n| n.beat < first_vis);
    for n in &inp.notes[start..] {
        if n.beat > last_vis {
            break;
        }
        let Some(row) = inp.lanes.iter().position(|l| *l == n.lane) else { continue };
        let y = top + row as f32 * lane_h + lane_h / 2.0;
        let x = x_of(n.beat);
        let since = inp.pos_beat - n.beat;
        let flash = if since >= 0.0 && since < inp.flash_beats { 1.0 - (since / inp.flash_beats) as f32 } else { 0.0 };
        draw_note(&clip, pos2(x, y), base_r, n, flash, since > inp.flash_beats, inp.icons);
    }

    // Past area dimming + playhead (strike line) with end caps.
    clip.rect_filled(Rect::from_min_max(pos2(area.left(), full.top()), pos2(px - band_w / 2.0, full.bottom())), 0.0, Color32::from_black_alpha(80));
    painter.line_segment([pos2(px, full.top()), pos2(px, full.bottom())], Stroke::new(2.0_f32, theme::HEAD.gamma_multiply(0.9)));
    let cap = 6.0;
    painter.add(egui::Shape::convex_polygon(
        vec![pos2(px - cap, full.top()), pos2(px + cap, full.top()), pos2(px, full.top() + cap * 1.2)],
        theme::HEAD,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![pos2(px - cap, full.bottom()), pos2(px, full.bottom() - cap * 1.2), pos2(px + cap, full.bottom())],
        theme::HEAD,
        Stroke::NONE,
    ));

    // Empty state: a card above the grid so lines never run through the text
    // (the caller places the open buttons in its lower half, see `content_center`).
    if inp.lanes.is_empty() && inp.overlay.is_none() {
        let mut lines = inp.empty_hint.splitn(2, '\n');
        let title = lines.next().unwrap_or_default();
        let sub = painter.layout(lines.next().unwrap_or_default().to_string(), FontId::proportional(14.0), theme::TEXT_DIM, 460.0);
        let c = area.center();
        let card = Rect::from_center_size(pos2(c.x, c.y), vec2(sub.size().x.max(360.0) + 64.0, 150.0 + sub.size().y));
        painter.rect_filled(card, 12.0, theme::PANEL);
        painter.rect_stroke(card, 12.0, Stroke::new(1.0_f32, theme::BORDER), egui::StrokeKind::Inside);
        painter.text(pos2(c.x, card.top() + 34.0), Align2::CENTER_CENTER, title, FontId::proportional(22.0), theme::TEXT);
        painter.galley(pos2(c.x - sub.size().x / 2.0, card.top() + 56.0), sub, theme::TEXT_DIM);
    }

    if let Some(text) = inp.overlay {
        let galley = painter.layout_no_wrap(text.to_string(), theme::num(34.0), theme::TEXT);
        let r = Rect::from_center_size(full.center(), galley.size() + vec2(48.0, 28.0));
        painter.rect_filled(r, 10.0, Color32::from_rgba_unmultiplied(21, 24, 29, 235));
        painter.rect_stroke(r, 10.0, Stroke::new(1.0_f32, theme::ACCENT.gamma_multiply(0.6)), egui::StrokeKind::Inside);
        painter.galley(r.center() - galley.size() / 2.0, galley, theme::TEXT);
    }
    resp
}

fn draw_note(p: &egui::Painter, c: Pos2, base_r: f32, n: &Note, flash: f32, past: bool, icons: Option<&Icons>) {
    let color = lane_color(n.lane);
    let (mut r, alpha) = match n.art {
        Articulation::Accent => (base_r * 1.2, 1.0),
        Articulation::Ghost => (base_r * 0.6, 0.5),
        _ => (base_r, 0.95),
    };
    if n.art == Articulation::Flam {
        p.circle_filled(pos2(c.x - r * 1.4, c.y), r * 0.4, color.gamma_multiply(0.6));
    }
    r *= 1.0 + 0.2 * flash;
    let alpha = if past { alpha * 0.55 } else { alpha };
    let fill = lerp_color(color, Color32::WHITE, flash * 0.45).gamma_multiply(alpha);
    let edge = Stroke::new(if n.art == Articulation::Accent { 2.5_f32 } else { 1.0 }, lerp_color(color, Color32::WHITE, 0.35).gamma_multiply(alpha));

    // Open hi-hat: hollow ring with the icon in the lane colour; everything else: filled circle, dark icon.
    let open = n.lane == Lane::HiHat && n.art == Articulation::Open;
    let icon_tint = if open {
        fill
    } else {
        theme::BG.gamma_multiply(0.85 * alpha)
    };
    if open {
        p.circle_filled(c, r, theme::BG.gamma_multiply(0.6));
        p.circle_stroke(c, r - 1.0, Stroke::new(2.5_f32, fill));
    } else {
        p.circle_filled(c, r, fill);
        p.circle_stroke(c, r, edge);
    }
    if let Some(ic) = icons {
        if icons::show_in_note(r) && n.art != Articulation::Ghost {
            ic.paint(p, n.lane, c, r * 1.3, icon_tint);
        }
    }
    if flash > 0.0 {
        p.circle_stroke(c, r * (1.2 + 0.8 * (1.0 - flash)), Stroke::new(1.5_f32, color.gamma_multiply(flash * 0.7)));
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), a.a())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highway_playhead_at_20pct() {
        assert_eq!(beat_to_x(8.0, 8.0, 100.0, 1000.0, 16.0), 300.0);
    }

    #[test]
    fn highway_scale() {
        // 16 beats across 1000 px → 62.5 px per beat
        assert_eq!(beat_to_x(10.0, 8.0, 0.0, 1000.0, 16.0), 200.0 + 125.0);
        assert_eq!(beat_to_x(6.0, 8.0, 0.0, 1000.0, 16.0), 200.0 - 125.0);
    }
}
