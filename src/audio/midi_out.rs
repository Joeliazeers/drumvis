//! Send the sheet's drum notes as MIDI to an external sampler (REAPER + DrumGizmo).

use super::engine::EngineClock;
use super::schedule::{events_in, ClickSource};
use super::synth::Sound;
use crate::model::{Chart, Lane};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// ALSA client/port name; PipeWire shows it as `Midi-Bridge:DrumVis:...`.
pub const PORT_NAME: &str = "DrumVis";

/// General MIDI percussion key for a lane (matches DrumGizmo's DRSKit `Midimap_basic.xml`).
pub fn gm_note(lane: Lane, open: bool) -> u8 {
    match lane {
        Lane::Kick => 36,
        Lane::Snare => 38,
        Lane::HiHat => {
            if open {
                46
            } else {
                42
            }
        }
        Lane::HiHatPedal => 44,
        Lane::Crash => 49,
        Lane::Ride => 51,
        Lane::Tom1 => 48,
        Lane::Tom2 => 45,
        Lane::FloorTom => 41,
    }
}

/// Scale a MIDI velocity by a 0..=1 volume; 0 means silent (`None`), otherwise at least 1.
pub fn scale_velocity(vel: u8, volume: f32) -> Option<u8> {
    let v = volume.clamp(0.0, 1.0);
    (v > 0.0).then(|| ((vel as f32 * v).round() as u8).clamp(1, 127))
}

/// MIDI channel (16) and controller (7 = volume) DrumVis uses to talk to the REAPER volume JSFX.
pub const VOLUME_CC: [u8; 2] = [0xBF, 7];
/// How often the volume message is repeated; the JSFX resets to 100% after ~1.5 s of silence.
pub const VOLUME_HEARTBEAT: Duration = Duration::from_millis(200);

/// CC message carrying the 0..=1 volume to the REAPER JSFX.
pub fn volume_message(volume: f32) -> [u8; 3] {
    [VOLUME_CC[0], VOLUME_CC[1], (volume.clamp(0.0, 1.0) * 127.0).round() as u8]
}

/// Tracks which song-time range has already been sent.
#[derive(Debug, Default)]
pub struct SendWindow {
    next: Option<f64>,
}

impl SendWindow {
    /// Given the current song position and look-ahead (song seconds), return the range of
    /// song time whose notes should be sent now. Seeks/loops restart from `pos`.
    pub fn advance(&mut self, pos: f64, lead: f64, playing: bool) -> Option<(f64, f64)> {
        if !playing {
            self.next = None;
            return None;
        }
        let target = pos + lead.max(0.0);
        let from = match self.next {
            // Continue where we left off unless the clock jumped (seek/loop) back or far ahead.
            Some(n) if target >= n - 0.05 && target - n <= 0.5 => n,
            _ => pos,
        };
        self.next = Some(target.max(from));
        (target > from).then_some((from, target))
    }
}

/// Note-on messages `(song time, key, velocity)` for chart notes with song time in `[from, to)`.
pub fn note_messages(chart: &Chart, offset_s: f64, from: f64, to: f64) -> Vec<(f64, u8, u8)> {
    let no_clicks = ClickSource::Grid { bpm: 0.0, first_beat_s: 0.0, beats_per_bar: 4 };
    events_in(Some(chart), &no_clicks, offset_s, from, to, false, true)
        .into_iter()
        .filter_map(|(t, s)| match s {
            Sound::Drum { lane, vel, open } => Some((t, gm_note(lane, open), ((vel * 127.0).round() as u8).clamp(1, 127))),
            Sound::Click { .. } => None,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPlan {
    /// Our port already feeds a REAPER MIDI input.
    AlreadyLinked,
    Link { out: String, input: String },
    /// Our virtual port isn't visible in PipeWire (yet).
    NoPort,
    /// REAPER isn't running (no JACK MIDI inputs).
    NoReaper,
}

/// Decide what to link from `pw-link -o`, `pw-link -i` and `pw-link -l` output.
pub fn plan_link(outputs: &str, inputs: &str, links: &str, port_hint: &str) -> LinkPlan {
    let is_reaper_in = |p: &str| p.to_ascii_lowercase().starts_with("reaper") && p.contains("MIDI Input");
    let reaper_ins: Vec<&str> = inputs.lines().map(str::trim).filter(|l| is_reaper_in(l)).collect();
    if reaper_ins.is_empty() {
        return LinkPlan::NoReaper;
    }
    let Some(out) = outputs.lines().map(str::trim).find(|l| l.contains(port_hint)) else {
        return LinkPlan::NoPort;
    };
    // Parse `pw-link -l`: unindented port lines followed by "|-> target" / "|<- source".
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut current = "";
    for line in links.lines() {
        let t = line.trim();
        if let Some(dst) = t.strip_prefix("|->") {
            pairs.push((current.to_string(), dst.trim().to_string()));
        } else if let Some(src) = t.strip_prefix("|<-") {
            pairs.push((src.trim().to_string(), current.to_string()));
        } else if !t.is_empty() {
            current = t;
        }
    }
    if pairs.iter().any(|(a, b)| a == out && is_reaper_in(b)) {
        return LinkPlan::AlreadyLinked;
    }
    let number = |p: &str| p.rsplit(' ').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    let free = reaper_ins.iter().filter(|i| !pairs.iter().any(|(_, b)| b == *i)).max_by_key(|i| number(i));
    match free {
        Some(input) => LinkPlan::Link { out: out.to_string(), input: input.to_string() },
        // Every input is taken: share the highest one (REAPER merges MIDI inputs anyway).
        None => LinkPlan::Link { out: out.to_string(), input: reaper_ins.iter().max_by_key(|i| number(i)).unwrap().to_string() },
    }
}

/// What the UI wants the MIDI sender to do.
#[derive(Clone, Default)]
pub struct MidiConfig {
    /// Keep the port open and linked to REAPER.
    pub enabled: bool,
    /// Actually send the sheet's notes ("Suara drum" toggle).
    pub play: bool,
    pub chart: Option<Arc<Chart>>,
    pub offset_s: f64,
    /// Send notes this much earlier (ms of real time) to compensate REAPER's latency.
    pub latency_ms: f64,
    /// Volume 0..=1 (note velocity, or CC7 to the REAPER JSFX when `gain_mode`).
    pub vel_scale: f32,
    /// Send the volume as CC7 for the REAPER JSFX instead of scaling velocity.
    pub gain_mode: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MidiStatus {
    Off,
    /// Port open, REAPER not running.
    NoReaper,
    /// Port open, waiting for PipeWire to show it / link to succeed.
    Connecting,
    Linked,
    Error(String),
}

/// Background MIDI sender: virtual ALSA port + `pw-link` to REAPER + sample-timed note sending.
pub struct MidiOut {
    cfg: Arc<Mutex<MidiConfig>>,
    status: Arc<Mutex<MidiStatus>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MidiOut {
    pub fn start(clock: EngineClock) -> MidiOut {
        let cfg = Arc::new(Mutex::new(MidiConfig::default()));
        let status = Arc::new(Mutex::new(MidiStatus::Off));
        let stop = Arc::new(AtomicBool::new(false));
        let (c, st, sp) = (cfg.clone(), status.clone(), stop.clone());
        let handle = std::thread::Builder::new().name("drumvis-midi".into()).spawn(move || run(clock, c, st, sp)).ok();
        MidiOut { cfg, status, stop, handle }
    }

    pub fn configure(&self, f: impl FnOnce(&mut MidiConfig)) {
        if let Ok(mut c) = self.cfg.lock() {
            f(&mut c);
        }
    }

    pub fn status(&self) -> MidiStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or(MidiStatus::Off)
    }

    pub fn is_linked(&self) -> bool {
        self.status() == MidiStatus::Linked
    }
}

impl Drop for MidiOut {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn pw(args: &[&str]) -> Option<String> {
    let out = Command::new("pw-link").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Make sure our port feeds REAPER; returns the resulting status.
fn ensure_link() -> MidiStatus {
    let (Some(o), Some(i), Some(l)) = (pw(&["-o"]), pw(&["-i"]), pw(&["-l"])) else {
        return MidiStatus::Error("pw-link tidak tersedia".into());
    };
    match plan_link(&o, &i, &l, PORT_NAME) {
        LinkPlan::AlreadyLinked => MidiStatus::Linked,
        LinkPlan::NoReaper => MidiStatus::NoReaper,
        LinkPlan::NoPort => MidiStatus::Connecting,
        LinkPlan::Link { out, input } => {
            if pw(&[&out, &input]).is_some() {
                MidiStatus::Linked
            } else {
                MidiStatus::Connecting
            }
        }
    }
}

fn run(clock: EngineClock, cfg: Arc<Mutex<MidiConfig>>, status: Arc<Mutex<MidiStatus>>, stop: Arc<AtomicBool>) {
    let set = |s: MidiStatus| {
        if let Ok(mut g) = status.lock() {
            *g = s;
        }
    };
    let mut conn: Option<midir::MidiOutputConnection> = None;
    let mut window = SendWindow::default();
    let mut next_link_check = Instant::now();
    let mut next_heartbeat = Instant::now();
    let mut linked = false;
    while !stop.load(Ordering::Relaxed) {
        let c = cfg.lock().map(|g| g.clone()).unwrap_or_default();
        if !c.enabled {
            if conn.take().is_some() {
                linked = false;
            }
            set(MidiStatus::Off);
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        if conn.is_none() {
            match open_port() {
                Ok(p) => {
                    conn = Some(p);
                    next_link_check = Instant::now();
                }
                Err(e) => {
                    set(MidiStatus::Error(e));
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        if Instant::now() >= next_link_check {
            let s = ensure_link();
            linked = s == MidiStatus::Linked;
            set(s);
            next_link_check = Instant::now() + Duration::from_secs(2);
        }
        let playing = clock.is_playing() && !clock.counting_in();
        let lead = c.latency_ms.max(0.0) / 1000.0 * clock.speed();
        if c.gain_mode && linked && c.play && (playing || clock.counting_in()) && Instant::now() >= next_heartbeat {
            if let Some(port) = conn.as_mut() {
                let _ = port.send(&volume_message(c.vel_scale));
            }
            next_heartbeat = Instant::now() + VOLUME_HEARTBEAT;
        }
        if let (Some(range), Some(chart), Some(port)) = (window.advance(clock.position(), lead, playing), &c.chart, conn.as_mut()) {
            if linked && c.play {
                for (_, key, vel) in note_messages(chart, c.offset_s, range.0, range.1) {
                    let Some(vel) = scale_velocity(vel, if c.gain_mode { 1.0 } else { c.vel_scale }) else { continue };
                    let _ = port.send(&[0x99, key, vel]);
                    let _ = port.send(&[0x89, key, 0]);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
fn open_port() -> Result<midir::MidiOutputConnection, String> {
    use midir::os::unix::VirtualOutput;
    let out = midir::MidiOutput::new(PORT_NAME).map_err(|e| e.to_string())?;
    out.create_virtual(PORT_NAME).map_err(|e| e.to_string())
}

#[cfg(not(target_os = "linux"))]
fn open_port() -> Result<midir::MidiOutputConnection, String> {
    Err("Port MIDI virtual hanya didukung di Linux".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gm_notes_match_drskit_midimap() {
        assert_eq!(gm_note(Lane::Kick, false), 36);
        assert_eq!(gm_note(Lane::Snare, false), 38);
        assert_eq!(gm_note(Lane::HiHat, false), 42);
        assert_eq!(gm_note(Lane::HiHat, true), 46);
        assert_eq!(gm_note(Lane::HiHatPedal, false), 44);
        assert_eq!(gm_note(Lane::Crash, false), 49);
        assert_eq!(gm_note(Lane::Ride, false), 51);
        assert_eq!(gm_note(Lane::Tom1, false), 48);
        assert_eq!(gm_note(Lane::Tom2, false), 45);
        assert_eq!(gm_note(Lane::FloorTom, false), 41);
    }

    #[test]
    fn volume_message_is_cc7_on_channel_16() {
        assert_eq!(volume_message(1.0), [0xBF, 7, 127]);
        assert_eq!(volume_message(0.0), [0xBF, 7, 0]);
        assert_eq!(volume_message(0.5), [0xBF, 7, 64]);
        assert_eq!(volume_message(3.0), [0xBF, 7, 127]);
    }

    #[test]
    fn scale_velocity_scales_and_mutes() {
        assert_eq!(scale_velocity(100, 1.0), Some(100));
        assert_eq!(scale_velocity(100, 0.5), Some(50));
        assert_eq!(scale_velocity(1, 0.1), Some(1));
        assert_eq!(scale_velocity(100, 0.0), None);
        assert_eq!(scale_velocity(127, 2.0), Some(127));
    }

    #[test]
    fn note_messages_map_lanes_and_velocity() {
        use crate::model::{Articulation, Note, TempoMap, TimeSig};
        let n = |beat, lane, velocity, art| Note { beat, lane, velocity, art };
        let chart = Chart {
            title: String::new(),
            notes: vec![
                n(0.0, Lane::Kick, 100, Articulation::Normal),
                n(0.0, Lane::HiHat, 80, Articulation::Normal),
                n(1.0, Lane::Snare, 30, Articulation::Ghost),
                n(1.5, Lane::HiHat, 85, Articulation::Open),
                n(2.0, Lane::Crash, 127, Articulation::Accent),
            ],
            tempo: TempoMap::new(vec![(0.0, 120.0)]),
            time_sigs: vec![TimeSig { beat: 0.0, num: 4, den: 4 }],
            length_beats: 4.0,
            warnings: vec![],
        };
        // offset 1 s: beat 0 at 1.0 s, beat 1 at 1.5 s, beat 1.5 at 1.75 s, beat 2 at 2.0 s
        let mut m = note_messages(&chart, 1.0, 1.0, 2.0);
        // order of simultaneous notes is irrelevant; compare by (time, key)
        m.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let keys: Vec<(u8, u8)> = m.iter().map(|x| (x.1, x.2)).collect();
        assert_eq!(keys, vec![(36, 100), (42, 80), (38, 30), (46, 85)]);
        assert!((m[2].0 - 1.5).abs() < 1e-9);
        // half-open: crash at exactly 2.0 belongs to the next window
        assert_eq!(note_messages(&chart, 1.0, 2.0, 2.1), vec![(2.0, 49, 127)]);
    }

    #[test]
    fn window_starts_at_position_and_continues() {
        let mut w = SendWindow::default();
        assert_eq!(w.advance(0.0, 0.01, true), Some((0.0, 0.01)));
        assert_eq!(w.advance(0.005, 0.01, true), Some((0.01, 0.015)));
        assert_eq!(w.advance(0.005, 0.01, true), None, "nothing new");
    }

    #[test]
    fn window_restarts_on_loop_or_seek() {
        let mut w = SendWindow::default();
        w.advance(1.9, 0.01, true);
        w.advance(2.0, 0.01, true);
        // loop jumped back to 1.0
        let (a, b) = w.advance(1.0, 0.01, true).unwrap();
        assert!((a - 1.0).abs() < 1e-9 && (b - 1.01).abs() < 1e-9);
        // big forward seek must not send everything in between
        let r = w.advance(30.0, 0.02, true).unwrap();
        assert_eq!(r.0, 30.0);
    }

    #[test]
    fn window_with_zero_lead_sends_note_at_start_on_next_tick() {
        let mut w = SendWindow::default();
        assert_eq!(w.advance(0.0, 0.0, true), None);
        assert_eq!(w.advance(0.001, 0.0, true), Some((0.0, 0.001)));
    }

    #[test]
    fn window_resets_when_paused() {
        let mut w = SendWindow::default();
        w.advance(5.0, 0.01, true);
        assert_eq!(w.advance(5.1, 0.01, false), None);
        let (a, b) = w.advance(5.1, 0.01, true).unwrap();
        assert!((a - 5.1).abs() < 1e-9 && (b - 5.11).abs() < 1e-9);
    }

    const OUTS: &str = "Midi-Bridge:Midi Through:(capture_0) Midi Through Port-0\nMidi-Bridge:DrumVis:(capture_0) DrumVis\nREAPER:out1\n";
    const INS: &str = "REAPER:MIDI Input 1\nREAPER:MIDI Input 2\nREAPER:MIDI Input 3\nREAPER:in1\n";

    #[test]
    fn plan_links_to_highest_free_reaper_input() {
        let links = "Midi-Bridge:NUX:(capture_0) NUX\n  |-> REAPER:MIDI Input 1\nREAPER:MIDI Input 1\n  |<- Midi-Bridge:NUX:(capture_0) NUX\n";
        assert_eq!(
            plan_link(OUTS, INS, links, "DrumVis"),
            LinkPlan::Link { out: "Midi-Bridge:DrumVis:(capture_0) DrumVis".into(), input: "REAPER:MIDI Input 3".into() }
        );
    }

    #[test]
    fn plan_detects_existing_link() {
        let links = "Midi-Bridge:DrumVis:(capture_0) DrumVis\n  |-> REAPER:MIDI Input 3\n";
        assert_eq!(plan_link(OUTS, INS, links, "DrumVis"), LinkPlan::AlreadyLinked);
    }

    #[test]
    fn plan_without_reaper_or_port() {
        assert_eq!(plan_link(OUTS, "system:playback_1\n", "", "DrumVis"), LinkPlan::NoReaper);
        assert_eq!(plan_link("Midi-Bridge:Other:(capture_0) X\n", INS, "", "DrumVis"), LinkPlan::NoPort);
    }
}
