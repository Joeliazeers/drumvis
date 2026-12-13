//! Transport helpers: time formatting, bar snapping and the timeline widget.

use super::theme;
use crate::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke};

pub fn fmt_time(s: f64) -> String {
    let tenths = (s.max(0.0) * 10.0).floor() as u64;
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

/// Index of the bar containing `t` (bar_times = sorted bar start times).
pub fn bar_at(bar_times: &[f64], t: f64) -> usize {
    bar_times.partition_point(|&b| b <= t + 1e-9).saturating_sub(1)
}

/// Start time of bar `i + 1` (or `end`).
pub fn bar_end(bar_times: &[f64], end: f64, i: usize) -> f64 {
    bar_times.get(i + 1).copied().unwrap_or(end)
}

/// Loop range snapped to whole bars covering both `a` and `b`.
pub fn snap_loop(bar_times: &[f64], end: f64, a: f64, b: f64) -> (f64, f64) {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let i = bar_at(bar_times, lo);
    let j = bar_at(bar_times, hi);
    (bar_times.get(i).copied().unwrap_or(0.0), bar_end(bar_times, end, j))
}

pub enum TimelineAction {
    None,
    Seek(f64),
    Loop(f64, f64),
}

/// Song overview: bar ticks, loop region and playhead. Click = seek to bar,
/// drag = select a loop over whole bars.
pub fn timeline(
    ui: &mut egui::Ui,
    width: f32,
    bar_times: &[f64],
    end: f64,
    pos: f64,
    loop_range: Option<(f64, f64)>,
    drag_from: &mut Option<f64>,
) -> TimelineAction {
    let (resp, p) = ui.allocate_painter(vec2(width.max(120.0), 30.0), Sense::click_and_drag());
    let r = resp.rect;
    let end = end.max(0.001);
    let x_of = |t: f64| r.left() + (t / end).clamp(0.0, 1.0) as f32 * r.width();
    let t_of = |x: f32| ((x - r.left()) / r.width()).clamp(0.0, 1.0) as f64 * end;

    p.rect_filled(r, 6.0, theme::BG);
    let played = Rect::from_min_max(r.min, pos2(x_of(pos), r.bottom()));
    p.rect_filled(played, 6.0, theme::WIDGET);

    let px_per_bar = if bar_times.len() > 1 { r.width() / bar_times.len() as f32 } else { r.width() };
    let every = if px_per_bar < 4.0 { ((4.0 / px_per_bar).ceil() as usize).max(1) } else { 1 };
    for (i, &t) in bar_times.iter().enumerate().step_by(every) {
        let x = x_of(t);
        let h = if i % (4 * every) == 0 { 10.0 } else { 5.0 };
        p.line_segment([pos2(x, r.bottom() - h), pos2(x, r.bottom())], Stroke::new(1.0_f32, theme::BAR_LINE));
    }

    let preview = match (*drag_from, resp.interact_pointer_pos()) {
        (Some(a), Some(ptr)) if resp.dragged() => Some(snap_loop(bar_times, end, a, t_of(ptr.x))),
        _ => None,
    };
    if let Some((a, b)) = preview.or(loop_range) {
        let lr = Rect::from_x_y_ranges(x_of(a)..=x_of(b), r.top()..=r.bottom());
        p.rect_filled(lr, 3.0, Color32::from_rgba_unmultiplied(211, 160, 78, 46));
        p.rect_stroke(lr, 3.0, Stroke::new(1.5_f32, theme::ACCENT.gamma_multiply(0.85)), egui::StrokeKind::Inside);
        p.text(pos2(lr.left() + 4.0, r.top() + 2.0), Align2::LEFT_TOP, "A", FontId::proportional(11.0), theme::ACCENT);
        p.text(pos2(lr.right() - 4.0, r.top() + 2.0), Align2::RIGHT_TOP, "B", FontId::proportional(11.0), theme::ACCENT);
    }
    let x = x_of(pos);
    p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(2.0_f32, theme::HEAD));

    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Klik untuk lompat ke birama, geser untuk memilih bagian yang di-loop");
    if resp.drag_started() {
        *drag_from = resp.interact_pointer_pos().map(|p| t_of(p.x));
    }
    if resp.drag_stopped() {
        let from = drag_from.take();
        if let (Some(a), Some(ptr)) = (from, resp.interact_pointer_pos().or(ui.ctx().pointer_latest_pos())) {
            let b = t_of(ptr.x);
            if bar_at(bar_times, a) != bar_at(bar_times, b) || (a - b).abs() > end * 0.01 {
                let (la, lb) = snap_loop(bar_times, end, a, b);
                return TimelineAction::Loop(la, lb);
            }
            return TimelineAction::Seek(bar_times.get(bar_at(bar_times, a)).copied().unwrap_or(0.0));
        }
    }
    if resp.clicked() {
        if let Some(ptr) = resp.interact_pointer_pos() {
            let t = t_of(ptr.x);
            return TimelineAction::Seek(bar_times.get(bar_at(bar_times, t)).copied().unwrap_or(t));
        }
    }
    TimelineAction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_time_formats() {
        assert_eq!(fmt_time(0.0), "0:00.0");
        assert_eq!(fmt_time(83.46), "1:23.4");
        assert_eq!(fmt_time(-1.0), "0:00.0");
    }

    #[test]
    fn bar_at_finds_bar() {
        let bars = [0.0, 2.0, 4.0, 6.0];
        assert_eq!(bar_at(&bars, -1.0), 0);
        assert_eq!(bar_at(&bars, 0.0), 0);
        assert_eq!(bar_at(&bars, 3.9), 1);
        assert_eq!(bar_at(&bars, 4.0), 2);
        assert_eq!(bar_at(&bars, 99.0), 3);
        assert_eq!(bar_at(&[], 1.0), 0);
    }

    #[test]
    fn snap_loop_covers_whole_bars() {
        let bars = [0.0, 2.0, 4.0, 6.0];
        assert_eq!(snap_loop(&bars, 8.0, 4.5, 2.1), (2.0, 6.0));
        assert_eq!(snap_loop(&bars, 8.0, 6.5, 6.6), (6.0, 8.0));
    }
}
