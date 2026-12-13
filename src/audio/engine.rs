//! Real-time mixer (testable) and the cpal output engine that drives it.

use super::decode::AudioBuf;
use super::schedule::{events_in, ClickSource};
use super::synth::{Sound, Voice};
use crate::model::Chart;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Cmd {
    Play,
    Pause,
    Seek(f64),
    /// Song buffer, already time-stretched for the given speed.
    SetSong(Option<Arc<AudioBuf>>, f64),
    SetSpeed(f64),
    SetChart(Option<Arc<Chart>>),
    SetClicks(Option<ClickSource>),
    SetLoop(Option<(f64, f64)>),
    SetVol { song: f32, metro: f32, drums: f32 },
    SetMetro(bool),
    SetDrums(bool),
    SetOffset(f64),
    CountIn(bool),
}

struct CountIn {
    elapsed: usize,
    step: usize,
    clicks: u8,
}

/// The audio-thread state machine. Pure logic: no device, fully testable.
pub struct Mixer {
    sr: u32,
    pos: f64,
    playing: bool,
    song: Option<Arc<AudioBuf>>,
    song_speed: f64,
    manual_speed: f64,
    chart: Option<Arc<Chart>>,
    clicks: Option<ClickSource>,
    loop_range: Option<(f64, f64)>,
    vol_song: f32,
    vol_metro: f32,
    vol_drums: f32,
    metro: bool,
    drums: bool,
    offset: f64,
    count_in_enabled: bool,
    count_in: Option<CountIn>,
    /// (voice, gain, frames until it starts)
    voices: Vec<(Voice, f32, usize)>,
}

impl Mixer {
    pub fn new(sr: u32) -> Mixer {
        Mixer {
            sr: sr.max(1),
            pos: 0.0,
            playing: false,
            song: None,
            song_speed: 1.0,
            manual_speed: 1.0,
            chart: None,
            clicks: None,
            loop_range: None,
            vol_song: 0.9,
            vol_metro: 0.6,
            vol_drums: 0.7,
            metro: false,
            drums: false,
            offset: 0.0,
            count_in_enabled: false,
            count_in: None,
            voices: Vec::with_capacity(128),
        }
    }

    pub fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Play => {
                if !self.playing {
                    if let Some(end) = self.end_s() {
                        if self.pos >= end - 1e-6 {
                            self.pos = self.loop_range.map_or(0.0, |l| l.0);
                        }
                    }
                    self.playing = true;
                    self.count_in = if self.count_in_enabled { self.plan_count_in() } else { None };
                }
            }
            Cmd::Pause => {
                self.playing = false;
                self.count_in = None;
            }
            Cmd::Seek(t) => {
                self.pos = t.max(0.0);
                self.count_in = None;
            }
            Cmd::SetSong(song, speed) => {
                self.song = song;
                self.song_speed = if speed > 0.0 { speed } else { 1.0 };
            }
            Cmd::SetSpeed(s) => self.manual_speed = s.clamp(0.1, 2.0),
            Cmd::SetChart(c) => self.chart = c,
            Cmd::SetClicks(c) => self.clicks = c,
            Cmd::SetLoop(l) => self.loop_range = l.filter(|(a, b)| b > a),
            Cmd::SetVol { song, metro, drums } => {
                self.vol_song = song;
                self.vol_metro = metro;
                self.vol_drums = drums;
            }
            Cmd::SetMetro(on) => self.metro = on,
            Cmd::SetDrums(on) => self.drums = on,
            Cmd::SetOffset(o) => self.offset = o,
            Cmd::CountIn(on) => self.count_in_enabled = on,
        }
    }

    /// Playback speed (song seconds per real second).
    pub fn speed(&self) -> f64 {
        if self.song.is_some() {
            self.song_speed
        } else {
            self.manual_speed
        }
    }

    /// End of content in song seconds, or None if open-ended (nothing loaded).
    pub fn end_s(&self) -> Option<f64> {
        let song = self.song.as_ref().map(|b| b.frames() as f64 * self.song_speed / self.sr as f64);
        let chart = self.chart.as_ref().map(|c| self.offset + c.duration_sec());
        match (song, chart) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0).max(b.unwrap_or(0.0))),
        }
    }

    fn plan_count_in(&self) -> Option<CountIn> {
        let speed = self.speed();
        let (clicks, beat_s) = match self.clicks.as_ref()? {
            ClickSource::Grid { bpm, beats_per_bar, .. } => (*beats_per_bar, 60.0 / bpm),
            ClickSource::Chart { tempo, bars } => {
                let beat = tempo.sec_to_beat(self.pos - self.offset).max(0.0);
                let bar = bars.iter().rev().find(|b| b.start_beat <= beat + 1e-9).or(bars.first());
                let (num, den) = bar.map_or((4, 4), |b| (b.num, b.den));
                (num, 60.0 / tempo.bpm_at(beat) * 4.0 / den.max(1) as f64)
            }
        };
        let step = (beat_s / speed * self.sr as f64).round() as usize;
        (step > 0 && clicks > 0).then_some(CountIn { elapsed: 0, step, clicks: clicks.max(1) })
    }

    pub fn position(&self) -> f64 {
        self.pos
    }
    pub fn is_playing(&self) -> bool {
        self.playing
    }
    pub fn counting_in(&self) -> bool {
        self.count_in.is_some()
    }

    /// Start `s` after `delay` frames.
    fn spawn(&mut self, s: Sound, gain: f32, delay: usize) {
        if gain > 0.0 && self.voices.len() < 96 {
            self.voices.push((Voice::new(s, self.sr as f32), gain, delay));
        }
    }

    /// Fill interleaved stereo `out`.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / 2;
        let sr = self.sr as f64;
        let mut i = 0;
        while i < frames && self.playing {
            // Count-in: clicks only, the song clock stands still.
            if let Some(ci) = &mut self.count_in {
                let total = ci.step * ci.clicks as usize;
                let n = (total - ci.elapsed).min(frames - i);
                let (start, step, clicks) = (ci.elapsed, ci.step, ci.clicks);
                ci.elapsed += n;
                if ci.elapsed >= total {
                    self.count_in = None;
                }
                let vol = self.vol_metro.max(0.5);
                for k in 0..clicks as usize {
                    let at = k * step;
                    if at >= start && at < start + n {
                        self.spawn(Sound::Click { accent: k == 0 }, vol, at - start);
                    }
                }
                for j in 0..n {
                    let v = self.next_voices();
                    out[(i + j) * 2] = v;
                    out[(i + j) * 2 + 1] = v;
                }
                i += n;
                continue;
            }

            let speed = self.speed();
            let mut n = frames - i;
            let mut hit_loop = None;
            if let Some((a, b)) = self.loop_range {
                if self.pos < b && self.pos >= a - 1e-9 {
                    let to_b = ((b - self.pos) / speed * sr).ceil().max(1.0) as usize;
                    if to_b <= n {
                        n = to_b;
                        hit_loop = Some((a, b));
                    }
                }
            }
            if let Some(end) = self.end_s() {
                if self.pos >= end - 1e-9 {
                    self.playing = false;
                    self.pos = end;
                    break;
                }
                let to_end = ((end - self.pos) / speed * sr).ceil().max(1.0) as usize;
                if to_end < n {
                    n = to_end;
                    hit_loop = None;
                }
            }
            let t0 = self.pos;
            let t1 = t0 + n as f64 * speed / sr;
            // The block may overshoot the loop end by a fraction of a sample;
            // events at the loop end belong to the bar after the loop.
            let ev_end = hit_loop.map_or(t1, |(_, b)| t1.min(b));
            let events = events_in(
                self.chart.as_deref(),
                self.clicks.as_ref().unwrap_or(&NO_CLICKS),
                self.offset,
                t0,
                ev_end,
                self.metro && self.clicks.is_some(),
                self.drums,
            );
            for (t, snd) in events {
                let at = (((t - t0) / speed * sr).floor().max(0.0) as usize).min(n - 1);
                let gain = match snd {
                    Sound::Click { .. } => self.vol_metro,
                    Sound::Drum { .. } => self.vol_drums,
                };
                self.spawn(snd, gain, at);
            }
            let base = (t0 / speed * sr).round() as usize;
            for j in 0..n {
                let mut l = 0.0;
                let mut r = 0.0;
                if let Some(song) = &self.song {
                    let f = base + j;
                    if f < song.frames() {
                        l += song.data[f * 2] * self.vol_song;
                        r += song.data[f * 2 + 1] * self.vol_song;
                    }
                }
                let v = self.next_voices();
                out[(i + j) * 2] = l + v;
                out[(i + j) * 2 + 1] = r + v;
            }
            self.pos = t1;
            if let Some((a, _)) = hit_loop {
                self.pos = a;
            }
            i += n;
        }
        // Let ringing voices finish while paused.
        for j in i..frames {
            let v = self.next_voices();
            out[j * 2] += v;
            out[j * 2 + 1] += v;
        }
        for x in out.iter_mut() {
            *x = x.clamp(-1.0, 1.0);
        }
    }

    fn next_voices(&mut self) -> f32 {
        let mut v = 0.0;
        for (voice, g, delay) in self.voices.iter_mut() {
            if *delay > 0 {
                *delay -= 1;
            } else {
                v += voice.next_sample() * *g;
            }
        }
        self.voices.retain(|(voice, _, _)| !voice.done());
        v
    }
}

const NO_CLICKS: ClickSource = ClickSource::Grid { bpm: 0.0, first_beat_s: 0.0, beats_per_bar: 4 };

/// State published by the audio thread for the UI.
struct Shared {
    epoch: Instant,
    pos_bits: AtomicU64,
    speed_bits: AtomicU64,
    /// Nanoseconds since `epoch` at which `pos` becomes audible.
    stamp_ns: AtomicU64,
    /// Nanoseconds since `epoch` when the last publish happened.
    published_ns: AtomicU64,
    playing: AtomicBool,
    counting: AtomicBool,
    end_bits: AtomicU64,
}

impl Shared {
    fn publish(&self, m: &Mixer, pos_before: f64, audible_at: Instant) {
        self.pos_bits.store(pos_before.to_bits(), Ordering::Relaxed);
        self.speed_bits.store(m.speed().to_bits(), Ordering::Relaxed);
        self.stamp_ns.store(audible_at.saturating_duration_since(self.epoch).as_nanos() as u64, Ordering::Relaxed);
        self.published_ns.store(self.epoch.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.playing.store(m.is_playing(), Ordering::Relaxed);
        self.counting.store(m.counting_in(), Ordering::Relaxed);
        self.end_bits.store(m.end_s().unwrap_or(-1.0).to_bits(), Ordering::Release);
    }
}

/// Owns the output stream (or a silent fallback clock) and talks to the Mixer.
pub struct Engine {
    tx: rtrb::Producer<Cmd>,
    shared: Arc<Shared>,
    sr: u32,
    /// Last position we asked for (so the UI updates instantly on seek).
    pending_seek: Option<(f64, Instant)>,
    pub device_name: String,
    _stream: Option<cpal::Stream>,
    _fallback: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    /// Open the default output device. Falls back to a silent clock if that fails.
    pub fn start() -> Engine {
        let (tx, rx) = rtrb::RingBuffer::<Cmd>::new(512);
        let shared = Arc::new(Shared {
            epoch: Instant::now(),
            pos_bits: AtomicU64::new(0f64.to_bits()),
            speed_bits: AtomicU64::new(1f64.to_bits()),
            stamp_ns: AtomicU64::new(0),
            published_ns: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            counting: AtomicBool::new(false),
            end_bits: AtomicU64::new((-1f64).to_bits()),
        });
        match open_stream(rx, shared.clone()) {
            Ok((stream, sr, name)) => Engine { tx, shared, sr, pending_seek: None, device_name: name, _stream: Some(stream), _fallback: None },
            Err((e, rx)) => {
                eprintln!("drumvis: audio output unavailable ({e}); running silent");
                let sr = 48_000;
                let handle = spawn_fallback(rx, shared.clone(), sr);
                Engine { tx, shared, sr, pending_seek: None, device_name: "Tanpa audio".into(), _stream: None, _fallback: Some(handle) }
            }
        }
    }

    pub fn send(&mut self, c: Cmd) {
        if let Cmd::Seek(t) = c {
            self.pending_seek = Some((t.max(0.0), Instant::now()));
        }
        // The ring is large; if it's ever full, drop the command rather than block the UI.
        let _ = self.tx.push(c);
    }

    pub fn sample_rate(&self) -> u32 {
        self.sr
    }

    /// Song position (seconds) as currently heard, smoothly interpolated.
    pub fn position(&self) -> f64 {
        if let Some((t, at)) = self.pending_seek {
            // Until the audio thread has published a frame after our seek, show the target.
            let since_epoch = at.saturating_duration_since(self.shared.epoch).as_nanos() as u64;
            if self.shared.published_ns.load(Ordering::Relaxed) <= since_epoch {
                return t;
            }
        }
        self.clock().position()
    }

    /// A thread-safe handle on the playback clock (for the MIDI sender).
    pub fn clock(&self) -> EngineClock {
        EngineClock { shared: self.shared.clone() }
    }

    pub fn is_playing(&self) -> bool {
        self.clock().is_playing()
    }

    pub fn counting_in(&self) -> bool {
        self.clock().counting_in()
    }

    pub fn end_s(&self) -> Option<f64> {
        self.clock().end_s()
    }
}

/// Read-only view of the audio thread's clock; cheap to clone, usable from any thread.
#[derive(Clone)]
pub struct EngineClock {
    shared: Arc<Shared>,
}

impl EngineClock {
    /// Song position (seconds) as currently heard, interpolated between audio callbacks.
    pub fn position(&self) -> f64 {
        let sh = &self.shared;
        let pos = f64::from_bits(sh.pos_bits.load(Ordering::Relaxed));
        if !self.is_playing() || self.counting_in() {
            return pos;
        }
        let stamp = sh.stamp_ns.load(Ordering::Relaxed);
        let now = sh.epoch.elapsed().as_nanos() as f64;
        let dt = ((now - stamp as f64) / 1e9).clamp(-0.25, 0.25);
        let p = (pos + dt * self.speed()).max(0.0);
        match self.end_s() {
            Some(end) => p.min(end),
            None => p,
        }
    }

    pub fn speed(&self) -> f64 {
        f64::from_bits(self.shared.speed_bits.load(Ordering::Relaxed))
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    pub fn counting_in(&self) -> bool {
        self.shared.counting.load(Ordering::Relaxed)
    }

    pub fn end_s(&self) -> Option<f64> {
        let e = f64::from_bits(self.shared.end_bits.load(Ordering::Acquire));
        (e >= 0.0).then_some(e)
    }
}

type OpenErr = (String, rtrb::Consumer<Cmd>);

fn open_stream(rx: rtrb::Consumer<Cmd>, shared: Arc<Shared>) -> Result<(cpal::Stream, u32, String), OpenErr> {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        return Err(("no output device".into(), rx));
    };
    let name = device.name().unwrap_or_else(|_| "Audio".into());
    let cfg = match device.default_output_config() {
        Ok(c) => c,
        Err(e) => return Err((e.to_string(), rx)),
    };
    let sr = cfg.sample_rate().0;
    let format = cfg.sample_format();
    let config: cpal::StreamConfig = cfg.into();
    // The consumer moves into the callback; keep it reachable on failure via a slot.
    let slot = Arc::new(std::sync::Mutex::new(Some(rx)));
    let res = match format {
        SampleFormat::I16 => build::<i16>(&device, &config, slot.clone(), shared, sr),
        SampleFormat::U16 => build::<u16>(&device, &config, slot.clone(), shared, sr),
        SampleFormat::I32 => build::<i32>(&device, &config, slot.clone(), shared, sr),
        _ => build::<f32>(&device, &config, slot.clone(), shared, sr),
    };
    match res {
        Ok(stream) => match stream.play() {
            Ok(()) => Ok((stream, sr, name)),
            Err(e) => {
                drop(stream);
                Err((e.to_string(), take_rx(&slot)))
            }
        },
        Err(e) => Err((e, take_rx(&slot))),
    }
}

fn take_rx(slot: &Arc<std::sync::Mutex<Option<rtrb::Consumer<Cmd>>>>) -> rtrb::Consumer<Cmd> {
    slot.lock().ok().and_then(|mut g| g.take()).unwrap_or_else(|| rtrb::RingBuffer::new(1).1)
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    slot: Arc<std::sync::Mutex<Option<rtrb::Consumer<Cmd>>>>,
    shared: Arc<Shared>,
    sr: u32,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut mixer = Mixer::new(sr);
    let mut scratch: Vec<f32> = vec![0.0; 16_384];
    let mut rx: Option<rtrb::Consumer<Cmd>> = None;
    let slot_cb = slot.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                if rx.is_none() {
                    rx = slot_cb.try_lock().ok().and_then(|mut g| g.take());
                }
                if let Some(rx) = rx.as_mut() {
                    while let Ok(c) = rx.pop() {
                        mixer.handle(c);
                    }
                }
                let frames = data.len() / channels.max(1);
                if scratch.len() < frames * 2 {
                    scratch.resize(frames * 2, 0.0);
                }
                let latency = info.timestamp().playback.duration_since(&info.timestamp().callback).unwrap_or_default();
                let pos_before = mixer.position();
                let buf = &mut scratch[..frames * 2];
                mixer.render(buf);
                for (f, frame) in data.chunks_mut(channels).enumerate() {
                    for (c, s) in frame.iter_mut().enumerate() {
                        let v = if c < 2 { buf[f * 2 + c] } else { 0.0 };
                        *s = T::from_sample(v);
                    }
                }
                shared.publish(&mixer, pos_before, Instant::now() + latency);
            },
            |e| eprintln!("drumvis: audio stream error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

/// Silent clock: drives the mixer from a timer so the visualisation still runs.
fn spawn_fallback(mut rx: rtrb::Consumer<Cmd>, shared: Arc<Shared>, sr: u32) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut mixer = Mixer::new(sr);
        let block = (sr / 100) as usize;
        let mut buf = vec![0.0f32; block * 2];
        let mut next = Instant::now();
        loop {
            while let Ok(c) = rx.pop() {
                mixer.handle(c);
            }
            if rx.is_abandoned() {
                break;
            }
            let pos_before = mixer.position();
            mixer.render(&mut buf);
            shared.publish(&mixer, pos_before, Instant::now());
            next += Duration::from_millis(10);
            if let Some(d) = next.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            } else {
                next = Instant::now();
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    fn run(m: &mut Mixer, secs: f64) -> Vec<f32> {
        let frames = (secs * SR as f64).round() as usize;
        let mut all = Vec::with_capacity(frames * 2);
        let mut left = frames;
        while left > 0 {
            let n = left.min(512);
            let mut buf = vec![0.0f32; n * 2];
            m.render(&mut buf);
            all.extend_from_slice(&buf);
            left -= n;
        }
        all
    }

    #[test]
    fn mixer_paused_is_silent_and_still() {
        let mut m = Mixer::new(SR);
        let out = run(&mut m, 0.5);
        assert!(out.iter().all(|x| *x == 0.0));
        assert_eq!(m.position(), 0.0);
    }

    #[test]
    fn mixer_advances_position_by_speed() {
        let mut m = Mixer::new(SR);
        m.handle(Cmd::SetSpeed(0.5));
        m.handle(Cmd::Play);
        run(&mut m, 1.0);
        assert!((m.position() - 0.5).abs() < 1e-6, "{}", m.position());
    }

    #[test]
    fn mixer_loop_jumps() {
        let mut m = Mixer::new(SR);
        m.handle(Cmd::SetLoop(Some((1.0, 2.0))));
        m.handle(Cmd::Seek(1.5));
        m.handle(Cmd::Play);
        run(&mut m, 1.0);
        assert!((m.position() - 1.5).abs() < 1e-3, "{}", m.position());
    }

    #[test]
    fn mixer_countin_delays_start() {
        let mut m = Mixer::new(SR);
        m.handle(Cmd::SetClicks(Some(ClickSource::Grid { bpm: 120.0, first_beat_s: 0.0, beats_per_bar: 4 })));
        m.handle(Cmd::SetMetro(true));
        m.handle(Cmd::CountIn(true));
        m.handle(Cmd::Play);
        assert!(m.counting_in());
        let out = run(&mut m, 2.0);
        assert_eq!(m.position(), 0.0);
        assert!(out.iter().any(|x| x.abs() > 0.05), "count-in should click");
        run(&mut m, 0.5);
        assert!(!m.counting_in());
        assert!((m.position() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn mixer_plays_song_at_stretched_index_and_stops_at_end() {
        // 1 s song stretched for speed 0.5 → 2 s buffer: first half 0.25, second half 0.5
        let mut data = vec![0.25f32; SR as usize * 2];
        data.extend(vec![0.5f32; SR as usize * 2]);
        let buf = Arc::new(AudioBuf { data, sr: SR });
        let mut m = Mixer::new(SR);
        m.handle(Cmd::SetVol { song: 1.0, metro: 0.0, drums: 0.0 });
        m.handle(Cmd::SetSong(Some(buf), 0.5));
        m.handle(Cmd::Play);
        let out = run(&mut m, 1.5);
        assert!((m.position() - 0.75).abs() < 1e-6);
        assert!((out[2 * 100] - 0.25).abs() < 1e-6);
        assert!((out[2 * (SR as usize + 100)] - 0.5).abs() < 1e-6);
        run(&mut m, 1.0);
        assert!(!m.is_playing(), "should stop at end of song");
        assert!((m.position() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn mixer_loop_does_not_play_note_at_loop_end() {
        use crate::model::{Articulation, Lane, Note, TempoMap, TimeSig};
        // A crash exactly at the loop end (beat 4 = 2.0 s) must never sound.
        let chart = Chart {
            title: String::new(),
            notes: vec![Note { beat: 4.0, lane: Lane::Crash, velocity: 120, art: Articulation::Normal }],
            tempo: TempoMap::new(vec![(0.0, 120.0)]),
            time_sigs: vec![TimeSig { beat: 0.0, num: 4, den: 4 }],
            length_beats: 8.0,
            warnings: vec![],
        };
        for speed in [1.0, 0.5, 0.65] {
            let mut m = Mixer::new(SR);
            m.handle(Cmd::SetChart(Some(Arc::new(chart.clone()))));
            m.handle(Cmd::SetDrums(true));
            m.handle(Cmd::SetVol { song: 0.0, metro: 0.0, drums: 1.0 });
            m.handle(Cmd::SetSpeed(speed));
            m.handle(Cmd::SetLoop(Some((1.0, 2.0))));
            m.handle(Cmd::Seek(1.0));
            m.handle(Cmd::Play);
            let out = run(&mut m, 3.0 / speed);
            let peak = out.iter().fold(0.0f32, |a, x| a.max(x.abs()));
            assert!(peak == 0.0, "speed {speed}: note at loop end leaked (peak {peak})");
        }
    }

    fn shared_at(pos: f64, speed: f64, stamp_ago_ms: u64, playing: bool) -> Arc<Shared> {
        let epoch = Instant::now() - Duration::from_secs(10);
        let stamp = epoch.elapsed().as_nanos() as u64 - stamp_ago_ms * 1_000_000;
        Arc::new(Shared {
            epoch,
            pos_bits: AtomicU64::new(pos.to_bits()),
            speed_bits: AtomicU64::new(speed.to_bits()),
            stamp_ns: AtomicU64::new(stamp),
            published_ns: AtomicU64::new(stamp),
            playing: AtomicBool::new(playing),
            counting: AtomicBool::new(false),
            end_bits: AtomicU64::new((-1f64).to_bits()),
        })
    }

    #[test]
    fn clock_extrapolates_by_speed_while_playing() {
        let c = EngineClock { shared: shared_at(10.0, 0.5, 100, true) };
        let p = c.position();
        assert!((p - 10.05).abs() < 0.01, "{p}");
        assert!(c.is_playing());
        assert_eq!(c.speed(), 0.5);
    }

    #[test]
    fn clock_holds_still_when_paused() {
        let c = EngineClock { shared: shared_at(3.0, 1.0, 100, false) };
        assert_eq!(c.position(), 3.0);
    }

    #[test]
    fn mixer_seek_while_playing() {
        let mut m = Mixer::new(SR);
        m.handle(Cmd::Play);
        run(&mut m, 0.25);
        m.handle(Cmd::Seek(10.0));
        run(&mut m, 0.25);
        assert!((m.position() - 10.25).abs() < 1e-3);
    }
}
