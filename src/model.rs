//! Core data model: drum lanes, notes, tempo map and time signatures.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lane { Crash, Ride, HiHat, Tom1, Tom2, Snare, FloorTom, Kick, HiHatPedal }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Articulation { Normal, Accent, Ghost, Open, Flam }

impl Lane {
    pub const ALL: [Lane; 9] = [Lane::Crash, Lane::Ride, Lane::HiHat, Lane::Tom1, Lane::Tom2, Lane::Snare, Lane::FloorTom, Lane::Kick, Lane::HiHatPedal];
    pub fn label(self) -> &'static str {
        match self {
            Lane::Crash => "Crash",
            Lane::Ride => "Ride",
            Lane::HiHat => "Hi-Hat",
            Lane::Tom1 => "Tom 1",
            Lane::Tom2 => "Tom 2",
            Lane::Snare => "Snare",
            Lane::FloorTom => "Floor Tom",
            Lane::Kick => "Kick",
            Lane::HiHatPedal => "HH Pedal",
        }
    }

    /// Map a General MIDI percussion key to a lane.
    pub fn from_gm(note: u8) -> Option<(Lane, Articulation)> {
        use Articulation::*;
        Some(match note {
            35 | 36 => (Lane::Kick, Normal),
            37..=40 => (Lane::Snare, Normal),
            42 => (Lane::HiHat, Normal),
            46 => (Lane::HiHat, Open),
            44 => (Lane::HiHatPedal, Normal),
            48 | 50 => (Lane::Tom1, Normal),
            45 | 47 => (Lane::Tom2, Normal),
            41 | 43 => (Lane::FloorTom, Normal),
            49 | 52 | 55 | 57 => (Lane::Crash, Normal),
            51 | 53 | 59 => (Lane::Ride, Normal),
            _ => return None,
        })
    }

    /// True for cymbal-type lanes (drawn as diamonds).
    pub fn is_cymbal(self) -> bool {
        matches!(self, Lane::Crash | Lane::Ride | Lane::HiHat)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note { pub beat: f64, pub lane: Lane, pub velocity: u8, pub art: Articulation }

#[derive(Debug, Clone)]
pub struct TempoMap {
    changes: Vec<(f64, f64)>,
    /// Seconds at the start of each change.
    secs: Vec<f64>,
}

impl TempoMap {
    /// `changes` are `(beat, bpm)` pairs. Missing/invalid entries are dropped;
    /// an empty map defaults to 120 BPM.
    pub fn new(mut changes: Vec<(f64, f64)>) -> Self {
        changes.retain(|(b, bpm)| b.is_finite() && *bpm > 0.0 && bpm.is_finite());
        changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        changes.dedup_by(|later, earlier| {
            if (later.0 - earlier.0).abs() < 1e-9 {
                earlier.1 = later.1;
                true
            } else {
                false
            }
        });
        if changes.first().is_none_or(|c| c.0 > 0.0) {
            let bpm = changes.first().map_or(120.0, |c| c.1);
            changes.insert(0, (0.0, bpm));
        }
        let mut secs = Vec::with_capacity(changes.len());
        let mut acc = 0.0;
        for i in 0..changes.len() {
            if i > 0 {
                acc += (changes[i].0 - changes[i - 1].0) * 60.0 / changes[i - 1].1;
            }
            secs.push(acc);
        }
        TempoMap { changes, secs }
    }

    pub fn changes(&self) -> &[(f64, f64)] {
        &self.changes
    }

    fn seg_by_beat(&self, b: f64) -> usize {
        self.changes.partition_point(|c| c.0 <= b).saturating_sub(1)
    }

    pub fn beat_to_sec(&self, b: f64) -> f64 {
        let i = self.seg_by_beat(b);
        self.secs[i] + (b - self.changes[i].0) * 60.0 / self.changes[i].1
    }

    pub fn sec_to_beat(&self, s: f64) -> f64 {
        let i = self.secs.partition_point(|&x| x <= s).saturating_sub(1);
        self.changes[i].0 + (s - self.secs[i]) * self.changes[i].1 / 60.0
    }

    pub fn bpm_at(&self, b: f64) -> f64 {
        self.changes[self.seg_by_beat(b)].1
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeSig { pub beat: f64, pub num: u8, pub den: u8 }

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar { pub index: usize, pub start_beat: f64, pub num: u8, pub den: u8 }

#[derive(Debug, Clone)]
pub struct Chart {
    pub title: String,
    pub notes: Vec<Note>,
    pub tempo: TempoMap,
    pub time_sigs: Vec<TimeSig>,
    pub length_beats: f64,
    pub warnings: Vec<String>,
}

impl Chart {
    /// Time signature in effect at `beat` (defaults to 4/4).
    pub fn time_sig_at(&self, beat: f64) -> TimeSig {
        self.time_sigs
            .iter()
            .rev()
            .find(|t| t.beat <= beat + 1e-9)
            .copied()
            .unwrap_or(TimeSig { beat: 0.0, num: 4, den: 4 })
    }

    /// All bars covering `0..length_beats` (at least one).
    pub fn bars(&self) -> Vec<Bar> {
        let mut bars = Vec::new();
        let mut start = 0.0;
        loop {
            let ts = self.time_sig_at(start);
            let len = bar_len_beats(ts.num, ts.den);
            bars.push(Bar { index: bars.len(), start_beat: start, num: ts.num, den: ts.den });
            start += len;
            if start >= self.length_beats - 1e-9 || bars.len() > 100_000 {
                break;
            }
        }
        bars
    }

    pub fn used_lanes(&self) -> Vec<Lane> {
        let mut v: Vec<Lane> = self.notes.iter().map(|n| n.lane).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn duration_sec(&self) -> f64 {
        self.tempo.beat_to_sec(self.length_beats)
    }
}

/// Length of a bar in quarter-note beats.
pub fn bar_len_beats(num: u8, den: u8) -> f64 {
    let den = if den == 0 { 4 } else { den };
    num.max(1) as f64 * 4.0 / den as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool { (a - b).abs() < 1e-9 }

    #[test]
    fn tempo_map_constant() {
        let t = TempoMap::new(vec![(0.0, 120.0)]);
        assert!(close(t.beat_to_sec(4.0), 2.0));
        assert!(close(t.sec_to_beat(2.0), 4.0));
        assert!(close(t.bpm_at(10.0), 120.0));
    }

    #[test]
    fn tempo_map_change() {
        let t = TempoMap::new(vec![(0.0, 120.0), (4.0, 60.0)]);
        assert!(close(t.beat_to_sec(6.0), 4.0));
        assert!(close(t.sec_to_beat(4.0), 6.0));
        assert!(close(t.sec_to_beat(1.0), 2.0));
        assert!(close(t.bpm_at(5.0), 60.0));
        for b in [0.0, 1.3, 4.0, 7.7] {
            assert!(close(t.sec_to_beat(t.beat_to_sec(b)), b));
        }
    }

    #[test]
    fn tempo_map_empty_defaults_to_120() {
        let t = TempoMap::new(vec![]);
        assert!(close(t.beat_to_sec(2.0), 1.0));
    }

    #[test]
    fn gm_mapping() {
        assert_eq!(Lane::from_gm(36), Some((Lane::Kick, Articulation::Normal)));
        assert_eq!(Lane::from_gm(46), Some((Lane::HiHat, Articulation::Open)));
        assert_eq!(Lane::from_gm(44).unwrap().0, Lane::HiHatPedal);
        assert_eq!(Lane::from_gm(49).unwrap().0, Lane::Crash);
        assert_eq!(Lane::from_gm(38).unwrap().0, Lane::Snare);
        assert_eq!(Lane::from_gm(41).unwrap().0, Lane::FloorTom);
        assert_eq!(Lane::from_gm(51).unwrap().0, Lane::Ride);
        assert_eq!(Lane::from_gm(20), None);
    }

    fn chart(notes: Vec<Note>, sigs: Vec<TimeSig>, len: f64) -> Chart {
        Chart { title: String::new(), notes, tempo: TempoMap::new(vec![(0.0, 120.0)]), time_sigs: sigs, length_beats: len, warnings: vec![] }
    }

    #[test]
    fn bars_with_time_sig_change() {
        let c = chart(vec![], vec![TimeSig { beat: 0.0, num: 4, den: 4 }, TimeSig { beat: 8.0, num: 3, den: 4 }], 14.0);
        let bars = c.bars();
        assert_eq!(bars.len(), 4);
        assert_eq!(bars[2].start_beat, 8.0);
        assert_eq!(bars[2].num, 3);
        assert_eq!(bars[3].start_beat, 11.0);
    }

    #[test]
    fn bars_six_eight() {
        // 6/8 bar = 3 quarter-note beats
        let c = chart(vec![], vec![TimeSig { beat: 0.0, num: 6, den: 8 }], 6.0);
        let bars = c.bars();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].start_beat, 3.0);
    }

    #[test]
    fn used_lanes_sorted_unique() {
        let n = |lane| Note { beat: 0.0, lane, velocity: 100, art: Articulation::Normal };
        let c = chart(vec![n(Lane::Kick), n(Lane::HiHat), n(Lane::Kick)], vec![], 4.0);
        assert_eq!(c.used_lanes(), vec![Lane::HiHat, Lane::Kick]);
    }
}
