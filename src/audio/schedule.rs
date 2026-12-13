//! Turns the chart and metronome settings into timed sound events.

use super::synth::Sound;
use crate::model::{bar_len_beats, Articulation, Bar, Chart, TempoMap};

#[derive(Debug, Clone)]
pub enum ClickSource {
    /// Follow the sheet's tempo map and bars.
    Chart { tempo: TempoMap, bars: Vec<Bar> },
    /// Constant tempo grid (detected or manual BPM). `first_beat_s` is in song seconds.
    Grid { bpm: f64, first_beat_s: f64, beats_per_bar: u8 },
}

/// Events with song time in `[from_s, to_s)`, sorted by time.
/// `offset_s` is the song time at which beat 0 of the chart happens.
/// How early a grace note (flam) sounds before its beat.
pub const FLAM_LEAD_S: f64 = 0.03;

pub fn events_in(
    chart: Option<&Chart>,
    clicks: &ClickSource,
    offset_s: f64,
    from_s: f64,
    to_s: f64,
    want_metro: bool,
    want_drums: bool,
) -> Vec<(f64, Sound)> {
    let mut out = Vec::new();
    if to_s <= from_s {
        return out;
    }
    if want_drums {
        if let Some(c) = chart {
            let first = c.tempo.sec_to_beat(from_s - offset_s) - 0.01;
            let start = c.notes.partition_point(|n| n.beat < first);
            for n in &c.notes[start..] {
                let mut t = offset_s + c.tempo.beat_to_sec(n.beat);
                if n.art == Articulation::Flam {
                    t -= FLAM_LEAD_S;
                }
                if t >= to_s + FLAM_LEAD_S {
                    break;
                }
                if t >= from_s && t < to_s {
                    let vel = n.velocity as f32 / 127.0;
                    out.push((t, Sound::Drum { lane: n.lane, vel, open: n.art == Articulation::Open }));
                }
            }
        }
    }
    if want_metro {
        match clicks {
            ClickSource::Grid { bpm, first_beat_s, beats_per_bar } => {
                if *bpm > 0.0 {
                    let period = 60.0 / bpm;
                    let mut k = ((from_s - first_beat_s) / period).ceil() as i64;
                    loop {
                        let t = first_beat_s + k as f64 * period;
                        if t >= to_s {
                            break;
                        }
                        if t >= from_s && t >= 0.0 {
                            out.push((t, Sound::Click { accent: k.rem_euclid((*beats_per_bar).max(1) as i64) == 0 }));
                        }
                        k += 1;
                    }
                }
            }
            ClickSource::Chart { tempo, bars } => chart_clicks(tempo, bars, offset_s, from_s, to_s, &mut out),
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn chart_clicks(tempo: &TempoMap, bars: &[Bar], offset_s: f64, from_s: f64, to_s: f64, out: &mut Vec<(f64, Sound)>) {
    let b0 = tempo.sec_to_beat(from_s - offset_s);
    let b1 = tempo.sec_to_beat(to_s - offset_s);
    if b1 < 0.0 {
        return;
    }
    let default = Bar { index: 0, start_beat: 0.0, num: 4, den: 4 };
    let last = *bars.last().unwrap_or(&default);
    // Start at the bar containing b0 (bars past the chart end repeat the last meter).
    let mut bar = match bars.iter().rposition(|b| b.start_beat <= b0.max(0.0) + 1e-9) {
        Some(i) => bars[i],
        None => bars.first().copied().unwrap_or(default),
    };
    let mut idx = bar.index;
    let last_len = bar_len_beats(last.num, last.den);
    if b0 > last.start_beat + last_len {
        let n = ((b0 - last.start_beat) / last_len).floor();
        bar = Bar { index: last.index + n as usize, start_beat: last.start_beat + n * last_len, ..last };
        idx = bar.index;
    }
    loop {
        if bar.start_beat > b1 + 1e-9 {
            break;
        }
        let step = 4.0 / bar.den.max(1) as f64;
        for j in 0..bar.num.max(1) {
            let beat = bar.start_beat + j as f64 * step;
            let t = offset_s + tempo.beat_to_sec(beat);
            if t >= from_s && t < to_s {
                out.push((t, Sound::Click { accent: j == 0 }));
            }
        }
        let len = bar_len_beats(bar.num, bar.den);
        idx += 1;
        bar = match bars.get(idx) {
            Some(b) => *b,
            None => Bar { index: idx, start_beat: bar.start_beat + len, ..last },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Lane, Note, TimeSig};

    fn grid(bpm: f64) -> ClickSource {
        ClickSource::Grid { bpm, first_beat_s: 0.0, beats_per_bar: 4 }
    }

    fn chart() -> Chart {
        let n = |beat, lane| Note { beat, lane, velocity: 100, art: Articulation::Normal };
        Chart {
            title: "t".into(),
            notes: vec![n(0.0, Lane::Kick), n(1.0, Lane::Snare), n(2.0, Lane::Kick), n(3.0, Lane::Snare)],
            tempo: TempoMap::new(vec![(0.0, 120.0)]),
            time_sigs: vec![TimeSig { beat: 0.0, num: 4, den: 4 }],
            length_beats: 4.0,
            warnings: vec![],
        }
    }

    fn clicks(ev: &[(f64, Sound)]) -> Vec<(f64, bool)> {
        ev.iter().filter_map(|(t, s)| match s { Sound::Click { accent } => Some((*t, *accent)), _ => None }).collect()
    }

    #[test]
    fn events_metronome_grid() {
        let ev = events_in(None, &grid(120.0), 0.0, 0.0, 2.0, true, true);
        assert_eq!(clicks(&ev), vec![(0.0, true), (0.5, false), (1.0, false), (1.5, false)]);
    }

    #[test]
    fn events_grid_first_beat_phase() {
        let src = ClickSource::Grid { bpm: 60.0, first_beat_s: 0.25, beats_per_bar: 3 };
        let ev = events_in(None, &src, 0.0, 0.0, 4.0, true, false);
        assert_eq!(clicks(&ev), vec![(0.25, true), (1.25, false), (2.25, false), (3.25, true)]);
    }

    #[test]
    fn events_chart_offset() {
        let c = chart();
        let src = ClickSource::Chart { tempo: c.tempo.clone(), bars: c.bars() };
        let ev = events_in(Some(&c), &src, 0.5, 0.0, 1.5, false, true);
        let times: Vec<f64> = ev.iter().map(|e| e.0).collect();
        assert_eq!(times, vec![0.5, 1.0]);
        assert!(matches!(ev[0].1, Sound::Drum { lane: Lane::Kick, .. }));
    }

    #[test]
    fn events_chart_metronome_follows_bars_and_continues_after_end() {
        let c = chart();
        let src = ClickSource::Chart { tempo: c.tempo.clone(), bars: c.bars() };
        let ev = events_in(Some(&c), &src, 0.0, 1.9, 3.1, true, false);
        // beats 4,5,6 at 2.0, 2.5, 3.0; beat 4 starts a (virtual) new bar → accent
        assert_eq!(clicks(&ev), vec![(2.0, true), (2.5, false), (3.0, false)]);
    }

    #[test]
    fn toggles_filter_events() {
        let c = chart();
        let src = ClickSource::Chart { tempo: c.tempo.clone(), bars: c.bars() };
        assert!(events_in(Some(&c), &src, 0.0, 0.0, 2.0, false, false).is_empty());
        assert!(events_in(Some(&c), &src, 0.0, 0.0, 2.0, true, false).iter().all(|e| matches!(e.1, Sound::Click { .. })));
    }

    #[test]
    fn scheduler_loop_wraps_without_dup() {
        // Splitting a range at an event boundary must not drop or duplicate events.
        let c = chart();
        let src = ClickSource::Chart { tempo: c.tempo.clone(), bars: c.bars() };
        let whole = events_in(Some(&c), &src, 0.0, 0.0, 2.0, true, true);
        let mut split = events_in(Some(&c), &src, 0.0, 0.0, 1.0, true, true);
        split.extend(events_in(Some(&c), &src, 0.0, 1.0, 2.0, true, true));
        assert_eq!(whole.len(), split.len());
        assert_eq!(whole.len(), 8);
    }

    #[test]
    fn flam_plays_slightly_early() {
        let mut c = chart();
        c.notes = vec![Note { beat: 2.0, lane: Lane::Snare, velocity: 60, art: Articulation::Flam }];
        let src = grid(120.0);
        let ev = events_in(Some(&c), &src, 0.0, 0.0, 2.0, false, true);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].0 < 1.0 && ev[0].0 > 0.9);
    }
}
