//! Generates `demo/groove.mid` (8-bar rock groove with a fill) and
//! `demo/backtrack.wav` (simple bass + click backing at the same tempo,
//! starting 0.5 s in) for trying the app.

use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

const PPQ: u32 = 480;
const BPM: f64 = 100.0;

fn main() {
    std::fs::create_dir_all("demo").unwrap();
    write_midi("demo/groove.mid");
    write_wav("demo/backtrack.wav");
    println!("wrote demo/groove.mid and demo/backtrack.wav");
}

fn write_midi(path: &str) {
    // (tick, key, velocity)
    let mut hits: Vec<(u32, u8, u8)> = Vec::new();
    let e = PPQ / 2; // eighth
    for bar in 0..8u32 {
        let b0 = bar * PPQ * 4;
        if bar == 7 {
            // fill: snare 16ths then toms, crash on the next downbeat
            for i in 0..4 {
                hits.push((b0 + i * PPQ / 4, 38, if i == 0 { 120 } else { 90 }));
            }
            for (i, k) in [48u8, 48, 45, 45, 43, 43, 41, 41].iter().enumerate() {
                hits.push((b0 + PPQ * 2 + i as u32 * PPQ / 4, *k, 100));
            }
            hits.push((b0, 36, 100));
            continue;
        }
        for i in 0..8 {
            let t = b0 + i * e;
            let open = bar % 4 == 3 && i == 7;
            hits.push((t, if open { 46 } else { 42 }, if i % 2 == 0 { 100 } else { 70 }));
        }
        hits.push((b0, 36, 110));
        hits.push((b0 + PPQ + PPQ / 2 + PPQ / 2 * 2, 36, 95)); // the "and" of 3
        hits.push((b0 + PPQ, 38, 115));
        hits.push((b0 + PPQ * 3, 38, 115));
        hits.push((b0 + PPQ * 3 + PPQ * 3 / 4, 38, 35)); // ghost
        if bar == 0 || bar == 4 {
            hits.push((b0, 49, 120));
        }
    }
    hits.push((8 * PPQ * 4, 49, 120));
    hits.push((8 * PPQ * 4, 36, 110));
    hits.sort();

    let mut drums = vec![TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::TrackName(b"Drums")) }];
    let mut last = 0;
    for (t, k, v) in hits {
        drums.push(TrackEvent {
            delta: u28::new(t - last),
            kind: TrackEventKind::Midi { channel: u4::new(9), message: MidiMessage::NoteOn { key: u7::new(k), vel: u7::new(v) } },
        });
        last = t;
    }
    drums.push(TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });
    let tempo = vec![
        TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::TrackName(b"Demo Groove")) },
        TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new((60_000_000.0 / BPM) as u32))) },
        TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::TimeSignature(4, 2, 24, 8)) },
        TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) },
    ];
    let smf = Smf { header: Header { format: Format::Parallel, timing: Timing::Metrical(u15::new(PPQ as u16)) }, tracks: vec![tempo, drums] };
    smf.save(path).unwrap();
}

fn write_wav(path: &str) {
    let sr = 44_100u32;
    let start = 0.5;
    let beat = 60.0 / BPM;
    let secs = start + beat * 4.0 * 9.0;
    let n = (secs * sr as f64) as usize;
    let mut v = vec![0.0f32; n];
    let roots = [55.0f32, 55.0, 43.65, 49.0, 55.0, 55.0, 43.65, 49.0, 55.0];
    for (bar, root) in roots.iter().enumerate() {
        for b in 0..4 {
            let t0 = start + (bar * 4 + b) as f64 * beat;
            let i0 = (t0 * sr as f64) as usize;
            // kick-ish thump on every beat, louder on 1
            let amp = if b == 0 { 0.9 } else { 0.6 };
            for j in 0..(sr as usize / 5) {
                let tt = j as f32 / sr as f32;
                let f = 50.0 + 90.0 * (-tt / 0.03).exp();
                if i0 + j < n {
                    v[i0 + j] += amp * (tt * f * std::f32::consts::TAU).sin() * (-tt / 0.12).exp();
                }
            }
            // bass note per beat
            for j in 0..(beat * 0.9 * sr as f64) as usize {
                let tt = j as f32 / sr as f32;
                if i0 + j < n {
                    v[i0 + j] += 0.25 * (tt * root * std::f32::consts::TAU).sin() * (-tt / 0.4).exp();
                }
            }
            // shaker on the off-beat
            let i1 = ((t0 + beat / 2.0) * sr as f64) as usize;
            let mut rng = 0x1234_5678u32 ^ (bar * 4 + b) as u32;
            for j in 0..(sr as usize / 30) {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let tt = j as f32 / sr as f32;
                if i1 + j < n {
                    v[i1 + j] += 0.12 * ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * (-tt / 0.01).exp();
                }
            }
        }
    }
    let mut bytes = Vec::new();
    let data_len = (n * 2) as u32;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&sr.to_le_bytes());
    bytes.extend_from_slice(&(sr * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for x in v {
        bytes.extend_from_slice(&((x.clamp(-1.0, 1.0) * 30_000.0) as i16).to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}
