//! Standard MIDI file → Chart.

use crate::model::{Articulation, Chart, Lane, Note, TempoMap, TimeSig};
use anyhow::{anyhow, bail, Result};
use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};

pub const GHOST_MAX_VEL: u8 = 44;
pub const ACCENT_MIN_VEL: u8 = 111;

/// Articulation derived from velocity, unless the key already implies one.
pub fn articulation_for(base: Articulation, vel: u8) -> Articulation {
    if base != Articulation::Normal {
        base
    } else if vel <= GHOST_MAX_VEL {
        Articulation::Ghost
    } else if vel >= ACCENT_MIN_VEL {
        Articulation::Accent
    } else {
        Articulation::Normal
    }
}

struct RawNote {
    tick: u64,
    track: usize,
    channel: u8,
    key: u8,
    vel: u8,
}

pub fn load_midi(bytes: &[u8]) -> Result<Chart> {
    let smf = Smf::parse(bytes).map_err(|e| anyhow!("File MIDI tidak valid: {e}"))?;
    // Ticks per quarter note. SMPTE timing is mapped onto a nominal 120 BPM grid.
    let (ppq, smpte) = match smf.header.timing {
        Timing::Metrical(t) => (t.as_int().max(1) as f64, false),
        Timing::Timecode(fps, sub) => ((fps.as_f32() * sub as f32 / 2.0).max(1.0) as f64, true),
    };

    let mut raw = Vec::new();
    let mut tempos: Vec<(f64, f64)> = Vec::new();
    let mut sigs: Vec<TimeSig> = Vec::new();
    let mut title = String::new();
    for (ti, track) in smf.tracks.iter().enumerate() {
        let mut tick: u64 = 0;
        for ev in track {
            tick += ev.delta.as_int() as u64;
            match ev.kind {
                TrackEventKind::Midi { channel, message: MidiMessage::NoteOn { key, vel } } if vel.as_int() > 0 => {
                    raw.push(RawNote { tick, track: ti, channel: channel.as_int(), key: key.as_int(), vel: vel.as_int() });
                }
                TrackEventKind::Meta(MetaMessage::Tempo(us)) if !smpte => {
                    let us = us.as_int().max(1) as f64;
                    tempos.push((tick as f64 / ppq, 60_000_000.0 / us));
                }
                TrackEventKind::Meta(MetaMessage::TimeSignature(num, den_pow, _, _)) => {
                    let den = 1u32.checked_shl(den_pow as u32).unwrap_or(4).clamp(1, 64) as u8;
                    sigs.push(TimeSig { beat: tick as f64 / ppq, num: num.max(1), den });
                }
                TrackEventKind::Meta(MetaMessage::TrackName(name)) if title.is_empty() && ti == 0 => {
                    title = String::from_utf8_lossy(name).trim().to_string();
                }
                _ => {}
            }
        }
    }

    let mut warnings = Vec::new();
    let drum_notes: Vec<&RawNote> = if raw.iter().any(|n| n.channel == 9) {
        raw.iter().filter(|n| n.channel == 9).collect()
    } else {
        // Fallback: the track with the most notes in the GM percussion range.
        let mut counts = std::collections::HashMap::new();
        for n in raw.iter().filter(|n| Lane::from_gm(n.key).is_some()) {
            *counts.entry(n.track).or_insert(0usize) += 1;
        }
        let best = counts.into_iter().max_by_key(|&(t, c)| (c, std::cmp::Reverse(t))).map(|(t, _)| t);
        match best {
            Some(t) => {
                warnings.push(format!("Tidak ada not di channel 10; memakai track {} sebagai drum.", t + 1));
                raw.iter().filter(|n| n.track == t).collect()
            }
            None => vec![],
        }
    };

    let mut skipped = 0usize;
    let mut notes = Vec::new();
    for n in drum_notes {
        match Lane::from_gm(n.key) {
            Some((lane, base)) => notes.push(Note { beat: n.tick as f64 / ppq, lane, velocity: n.vel, art: articulation_for(base, n.vel) }),
            None => skipped += 1,
        }
    }
    if notes.is_empty() {
        bail!("File MIDI tidak berisi not drum.");
    }
    if skipped > 0 {
        warnings.push(format!("{skipped} not drum dengan instrumen yang tidak dikenali dilewati."));
    }

    sigs.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    sigs.dedup_by(|later, earlier| {
        let same = (later.beat - earlier.beat).abs() < 1e-9;
        if same {
            *earlier = *later;
        }
        same
    });
    let mut chart = Chart { title, notes, tempo: TempoMap::new(tempos), time_sigs: sigs, length_beats: 0.0, warnings };
    super::finish_chart(&mut chart);
    Ok(chart)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Articulation, Lane};
    use midly::num::{u15, u24, u28, u4, u7};
    use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

    fn note_on(delta: u32, ch: u8, key: u8, vel: u8) -> TrackEvent<'static> {
        TrackEvent {
            delta: u28::new(delta),
            kind: TrackEventKind::Midi { channel: u4::new(ch), message: MidiMessage::NoteOn { key: u7::new(key), vel: u7::new(vel) } },
        }
    }
    fn meta(delta: u32, m: MetaMessage<'static>) -> TrackEvent<'static> {
        TrackEvent { delta: u28::new(delta), kind: TrackEventKind::Meta(m) }
    }
    fn write(tracks: Vec<Vec<TrackEvent<'static>>>) -> Vec<u8> {
        let smf = Smf { header: Header { format: Format::Parallel, timing: Timing::Metrical(u15::new(480)) }, tracks };
        let mut out = Vec::new();
        smf.write_std(&mut out).unwrap();
        out
    }
    fn tempo_track(bpm: f64) -> Vec<TrackEvent<'static>> {
        vec![
            meta(0, MetaMessage::Tempo(u24::new((60_000_000.0 / bpm) as u32))),
            meta(0, MetaMessage::TimeSignature(3, 2, 24, 8)), // 3/4
            meta(0, MetaMessage::EndOfTrack),
        ]
    }

    #[test]
    fn midi_basic_groove() {
        // kick @0, hh @0, hh @0.5, snare @1
        let drums = vec![
            note_on(0, 9, 36, 100),
            note_on(0, 9, 42, 90),
            note_on(240, 9, 42, 90),
            note_on(240, 9, 38, 100),
            meta(0, MetaMessage::EndOfTrack),
        ];
        let c = load_midi(&write(vec![tempo_track(100.0), drums])).unwrap();
        assert_eq!(c.notes.len(), 4);
        assert!((c.tempo.bpm_at(0.0) - 100.0).abs() < 0.01);
        let snare: Vec<_> = c.notes.iter().filter(|n| n.lane == Lane::Snare).collect();
        assert_eq!(snare.len(), 1);
        assert!((snare[0].beat - 1.0).abs() < 1e-9);
        let hh_beats: Vec<f64> = c.notes.iter().filter(|n| n.lane == Lane::HiHat).map(|n| n.beat).collect();
        assert_eq!(hh_beats, vec![0.0, 0.5]);
    }

    #[test]
    fn midi_time_signature() {
        let drums = vec![note_on(0, 9, 36, 100), note_on(480 * 4, 9, 36, 100), meta(0, MetaMessage::EndOfTrack)];
        let c = load_midi(&write(vec![tempo_track(120.0), drums])).unwrap();
        assert_eq!(c.time_sigs[0].num, 3);
        assert_eq!(c.time_sigs[0].den, 4);
        // last note at beat 4 lies in bar 2 (beats 3..6) → length 6
        assert!((c.length_beats - 6.0).abs() < 1e-9);
    }

    #[test]
    fn midi_velocity_articulation() {
        let drums = vec![note_on(0, 9, 38, 30), note_on(480, 9, 38, 120), note_on(480, 9, 38, 80), note_on(0, 9, 46, 80), meta(0, MetaMessage::EndOfTrack)];
        let c = load_midi(&write(vec![tempo_track(120.0), drums])).unwrap();
        let arts: Vec<Articulation> = c.notes.iter().map(|n| n.art).collect();
        assert_eq!(arts, vec![Articulation::Ghost, Articulation::Accent, Articulation::Open, Articulation::Normal]);
    }

    #[test]
    fn midi_note_on_zero_velocity_is_note_off() {
        let drums = vec![note_on(0, 9, 36, 100), note_on(10, 9, 36, 0), meta(0, MetaMessage::EndOfTrack)];
        let c = load_midi(&write(vec![tempo_track(120.0), drums])).unwrap();
        assert_eq!(c.notes.len(), 1);
    }

    #[test]
    fn midi_fallback_non_channel10() {
        let piano = vec![note_on(0, 0, 60, 100), note_on(480, 0, 64, 100), meta(0, MetaMessage::EndOfTrack)];
        let drums = vec![note_on(0, 3, 36, 100), note_on(480, 3, 38, 100), note_on(480, 3, 42, 100), meta(0, MetaMessage::EndOfTrack)];
        let c = load_midi(&write(vec![tempo_track(120.0), piano, drums])).unwrap();
        assert_eq!(c.notes.len(), 3);
        assert!(c.warnings.iter().any(|w| w.contains("channel 10")));
    }

    #[test]
    fn midi_no_drums_is_err() {
        let piano = vec![note_on(0, 0, 90, 100), meta(0, MetaMessage::EndOfTrack)];
        assert!(load_midi(&write(vec![piano])).is_err());
    }

    #[test]
    fn midi_garbage_is_err() {
        assert!(load_midi(b"this is not a midi file at all").is_err());
        assert!(load_midi(&[]).is_err());
    }
}
