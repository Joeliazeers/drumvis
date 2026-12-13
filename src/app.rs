//! Application state, background jobs and layout.

use crate::analysis::bpm::{detect_bpm, BpmResult};
use crate::audio::decode::{decode_file, AudioBuf};
use crate::audio::engine::{Cmd, Engine};
use crate::audio::midi_out::{MidiOut, MidiStatus};
use crate::audio::schedule::ClickSource;
use crate::audio::stretch::stretch;
use crate::egui::{self, Key, RichText};
use crate::import::load_chart;
use crate::model::{bar_len_beats, Bar, Chart, Lane};
use crate::settings::{DrumSource, ReaperVolume, Settings, SongSettings};
use crate::view::highway::{self, BarMark, HighwayInput};
use crate::view::icons::Icons;
use crate::view::transport::{self, bar_at, bar_end, fmt_time, TimelineAction};
use crate::view::theme;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SHEET_EXT: &[&str] = &["mid", "midi", "musicxml", "xml", "mxl"];
pub const AUDIO_EXT: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "aac"];
/// Width reserved in the header for the position readout.
const READOUT_W: f32 = 400.0;
const SPEED_MIN: f64 = 0.5;
const SPEED_MAX: f64 = 1.0;
const SPEED_STEP: f64 = 0.05;
const BPM_MISMATCH: f64 = 0.03;
const FLASH_S: f64 = 0.12;
const SHORTCUTS: &str = "Spasi — putar / jeda\nHome — ke awal (atau awal loop)\n← / → — birama sebelum / berikut\n[ / ] — set awal / akhir loop di birama ini\nL — loop on/off\nM — metronome · C — count-in · D — suara drum\n, / . — tempo −5% / +5%\n− / = — zoom out / in (atau Ctrl+scroll)\nScroll saat jeda — geser tampilan\nSeret file ke jendela untuk membuka";

enum Job {
    Audio { gen: u64, path: PathBuf, result: Result<AudioBuf, String> },
    Bpm { gen: u64, result: Option<BpmResult> },
    Stretched { gen: u64, speed: f64, buf: AudioBuf },
}

#[derive(Clone, Copy, PartialEq)]
enum MsgKind {
    Info,
    Warn,
    Error,
}

struct Message {
    text: String,
    kind: MsgKind,
    at: Instant,
}

/// How song time maps onto beats for display and bars.
#[derive(Clone)]
enum Timing {
    Chart(Arc<Chart>, f64),
    Grid { bpm: f64, first: f64 },
}

impl Timing {
    fn beat_of(&self, t: f64) -> f64 {
        match self {
            Timing::Chart(c, off) => c.tempo.sec_to_beat(t - off),
            Timing::Grid { bpm, first } => (t - first) * bpm / 60.0,
        }
    }
    fn time_of(&self, beat: f64) -> f64 {
        match self {
            Timing::Chart(c, off) => off + c.tempo.beat_to_sec(beat),
            Timing::Grid { bpm, first } => first + beat * 60.0 / bpm,
        }
    }
}

pub struct App {
    engine: Engine,
    settings: Settings,
    dirty_since: Option<Instant>,
    cfg: SongSettings,
    synced: Option<SongSettings>,
    sheet_path: Option<PathBuf>,
    chart: Option<Arc<Chart>>,
    chart_bars: Vec<Bar>,
    lanes: Vec<Lane>,
    audio_path: Option<PathBuf>,
    song: Option<Arc<AudioBuf>>,
    loading_audio: bool,
    bpm: Option<BpmResult>,
    analyzing: bool,
    /// Which song buffer speed the engine has / is being prepared.
    speed_state: SpeedState,
    /// Speed changes wait until the slider settles before re-stretching the song.
    speed_debounce: Debounce<f64>,
    gen: u64,
    tx: Sender<Job>,
    rx: Receiver<Job>,
    messages: Vec<Message>,
    timeline_drag: Option<f64>,
    icons: Icons,
    /// MIDI sender for "Suara drum" via REAPER/DrumGizmo.
    midi: MidiOut,
    /// Last built-in drum on/off state sent to the engine.
    builtin_drums_sent: Option<bool>,
    launch_error: Option<String>,
    ctx: egui::Context,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> App {
        theme::apply(&cc.egui_ctx);
        let (tx, rx) = channel();
        let engine = Engine::start();
        let midi = MidiOut::start(engine.clock());
        let mut app = App {
            engine,
            settings: Settings::load(),
            dirty_since: None,
            cfg: SongSettings::defaults_for(false),
            synced: None,
            sheet_path: None,
            chart: None,
            chart_bars: vec![],
            lanes: vec![],
            audio_path: None,
            song: None,
            loading_audio: false,
            bpm: None,
            analyzing: false,
            speed_state: SpeedState::default(),
            speed_debounce: Debounce::new(),
            gen: 0,
            tx,
            rx,
            messages: vec![],
            timeline_drag: None,
            icons: Icons::load(&cc.egui_ctx),
            midi,
            builtin_drums_sent: None,
            launch_error: None,
            ctx: cc.egui_ctx.clone(),
        };
        if app.engine.device_name == "Tanpa audio" {
            app.msg(MsgKind::Warn, "Perangkat audio tidak ditemukan — visualisasi tetap berjalan tanpa suara.");
        }
        for f in files {
            app.open_path(&f);
        }
        app.restore_cfg();
        app
    }

    // ---------- loading ----------

    fn msg(&mut self, kind: MsgKind, text: impl Into<String>) {
        let text = text.into();
        self.messages.retain(|m| m.text != text);
        self.messages.push(Message { text, kind, at: Instant::now() });
    }

    fn open_path(&mut self, p: &Path) {
        let p = &crate::settings::normalize(p);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if SHEET_EXT.contains(&ext.as_str()) {
            self.load_sheet(p);
        } else if AUDIO_EXT.contains(&ext.as_str()) {
            self.load_audio(p);
        } else {
            self.msg(MsgKind::Error, format!("Jenis file tidak dikenal: {}", p.display()));
        }
    }

    fn load_sheet(&mut self, p: &Path) {
        match load_chart(p) {
            Ok(c) => {
                for w in &c.warnings {
                    self.msg(MsgKind::Warn, w.clone());
                }
                self.chart_bars = c.bars();
                self.lanes = c.used_lanes();
                self.chart = Some(Arc::new(c));
                self.sheet_path = Some(p.to_path_buf());
                Settings::push_recent(&mut self.settings.recent_sheets, p);
                self.dirty_since.get_or_insert(Instant::now());
                self.restore_cfg();
                self.engine.send(Cmd::Pause);
                self.engine.send(Cmd::Seek(0.0));
            }
            Err(e) => self.msg(MsgKind::Error, format!("Gagal membuka sheet: {e:#}")),
        }
    }

    fn load_audio(&mut self, p: &Path) {
        self.gen += 1;
        let gen = self.gen;
        self.loading_audio = true;
        self.analyzing = true;
        self.bpm = None;
        self.song = None;
        self.speed_state.reset();
        self.engine.send(Cmd::Pause);
        self.engine.send(Cmd::SetSong(None, 1.0));
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let path = p.to_path_buf();
        let sr = self.engine.sample_rate();
        std::thread::spawn(move || {
            let result = decode_file(&path, sr).map_err(|e| format!("{e:#}"));
            let mono = result.as_ref().ok().map(|b| b.mono());
            let _ = tx.send(Job::Audio { gen, path, result });
            ctx.request_repaint();
            if let Some(mono) = mono {
                let r = detect_bpm(&mono, sr);
                let _ = tx.send(Job::Bpm { gen, result: r });
                ctx.request_repaint();
            }
        });
    }

    fn close_sheet(&mut self) {
        self.chart = None;
        self.chart_bars.clear();
        self.lanes.clear();
        self.sheet_path = None;
        self.restore_cfg();
    }

    fn close_audio(&mut self) {
        self.gen += 1;
        self.song = None;
        self.audio_path = None;
        self.bpm = None;
        self.loading_audio = false;
        self.analyzing = false;
        self.speed_state.reset();
        self.engine.send(Cmd::SetSong(None, 1.0));
        self.restore_cfg();
    }

    fn key(&self) -> String {
        Settings::key(self.sheet_path.as_deref(), self.audio_path.as_deref())
    }

    /// Load the saved practice settings for the current sheet+song combination.
    fn restore_cfg(&mut self) {
        let has_audio = self.song.is_some() || self.loading_audio;
        self.cfg = self.settings.songs.get(&self.key()).cloned().unwrap_or_else(|| SongSettings::defaults_for(has_audio));
        self.synced = None;
    }

    fn poll_jobs(&mut self) {
        while let Ok(job) = self.rx.try_recv() {
            match job {
                Job::Audio { gen, path, result } if gen == self.gen => {
                    self.loading_audio = false;
                    match result {
                        Ok(buf) => {
                            self.song = Some(Arc::new(buf));
                            Settings::push_recent(&mut self.settings.recent_audio, &path);
                            self.dirty_since.get_or_insert(Instant::now());
                            self.audio_path = Some(path);
                            self.restore_cfg();
                            self.engine.send(Cmd::Seek(0.0));
                        }
                        Err(e) => {
                            self.analyzing = false;
                            self.msg(MsgKind::Error, format!("Gagal membuka lagu: {e}"));
                        }
                    }
                }
                Job::Bpm { gen, result } if gen == self.gen => {
                    self.analyzing = false;
                    if result.is_none() {
                        self.msg(MsgKind::Warn, "BPM lagu tidak bisa dideteksi (terlalu sepi / tanpa ketukan jelas).");
                    }
                    self.bpm = result;
                    self.synced = None;
                }
                // Not a match guard: `stretched()` updates state and must run exactly once.
                #[allow(clippy::collapsible_match)]
                Job::Stretched { gen, speed, buf } if gen == self.gen => {
                    if self.speed_state.stretched(speed) {
                        self.engine.send(Cmd::SetSong(Some(Arc::new(buf)), speed));
                    }
                }
                _ => {} // stale result from a previous file
            }
        }
    }

    /// Ask the engine for the current practice speed (time-stretching the song if needed).
    fn apply_speed(&mut self) {
        let speed = self.cfg.speed;
        self.engine.send(Cmd::SetSpeed(speed));
        let Some(song) = self.song.clone() else { return };
        match self.speed_state.request(speed) {
            SpeedAction::Nothing => return,
            SpeedAction::UseOriginal => {
                self.engine.send(Cmd::SetSong(Some(song), 1.0));
                return;
            }
            SpeedAction::Stretch(_) => {}
        }
        let (tx, ctx, gen) = (self.tx.clone(), self.ctx.clone(), self.gen);
        std::thread::spawn(move || {
            let data = stretch(&song.data, 2, song.sr, speed);
            let _ = tx.send(Job::Stretched { gen, speed, buf: AudioBuf { data, sr: song.sr } });
            ctx.request_repaint();
        });
    }

    // ---------- timing ----------

    fn display_bpm(&self) -> Option<f64> {
        self.cfg.bpm_override.or(self.bpm.as_ref().map(|b| b.bpm))
    }

    fn timing(&self) -> Option<Timing> {
        if let Some(c) = &self.chart {
            return Some(Timing::Chart(c.clone(), self.cfg.offset_ms / 1000.0));
        }
        if self.song.is_some() || self.loading_audio {
            let bpm = self.display_bpm()?;
            let first = self.bpm.as_ref().map_or(0.0, |b| b.first_beat_s);
            return Some(Timing::Grid { bpm, first });
        }
        Some(Timing::Grid { bpm: self.cfg.bpm_override.unwrap_or(120.0), first: 0.0 })
    }

    fn click_source(&self) -> Option<ClickSource> {
        match self.timing()? {
            Timing::Chart(c, _) => Some(ClickSource::Chart { tempo: c.tempo.clone(), bars: self.chart_bars.clone() }),
            Timing::Grid { bpm, first } => Some(ClickSource::Grid { bpm, first_beat_s: first, beats_per_bar: 4 }),
        }
    }

    fn end_s(&self) -> f64 {
        let song = self.song.as_ref().map_or(0.0, |s| s.duration());
        let chart = self.chart.as_ref().map_or(0.0, |c| self.cfg.offset_ms / 1000.0 + c.duration_sec());
        song.max(chart)
    }

    /// Bars (in beats) covering the whole song/chart.
    fn bar_marks(&self, timing: &Timing) -> Vec<BarMark> {
        let end = self.end_s();
        let end_beat = if end > 0.0 { timing.beat_of(end) } else { timing.beat_of(600.0) };
        let mut out: Vec<BarMark> = Vec::new();
        match timing {
            Timing::Chart(..) => {
                for b in &self.chart_bars {
                    out.push(BarMark { start: b.start_beat, num: b.num, den: b.den, index: b.index });
                }
                // Extend with the last meter if the song runs longer than the sheet.
                if let Some(last) = out.last().copied() {
                    let len = bar_len_beats(last.num, last.den);
                    let mut s = last.start + len;
                    let mut i = last.index + 1;
                    while s < end_beat && out.len() < 20_000 {
                        out.push(BarMark { start: s, index: i, ..last });
                        s += len;
                        i += 1;
                    }
                }
            }
            Timing::Grid { .. } => {
                let start_beat = timing.beat_of(0.0);
                let mut k = (start_beat / 4.0).floor() as i64;
                while (k as f64 * 4.0) < end_beat && out.len() < 20_000 {
                    if k >= 0 {
                        out.push(BarMark { start: k as f64 * 4.0, num: 4, den: 4, index: k as usize });
                    } else {
                        out.push(BarMark { start: k as f64 * 4.0, num: 4, den: 4, index: 0 });
                    }
                    k += 1;
                }
            }
        }
        out
    }

    fn loop_secs(&self, bar_times: &[f64]) -> Option<(f64, f64)> {
        let (a, b) = self.cfg.loop_bars?;
        if !self.cfg.loop_on || bar_times.is_empty() {
            return None;
        }
        let a = a.min(bar_times.len() - 1);
        let b = b.clamp(a, bar_times.len() - 1);
        Some((bar_times[a].max(0.0), bar_end(bar_times, self.end_s(), b)))
    }

    /// Push changed settings to the audio engine.
    fn sync_engine(&mut self, bar_times: &[f64]) {
        let changed = self.synced.as_ref() != Some(&self.cfg);
        if !changed {
            return;
        }
        let speed_changed = self.synced.as_ref().is_none_or(|s| s.speed != self.cfg.speed);
        let c = &self.cfg;
        self.engine.send(Cmd::SetChart(self.chart.clone()));
        self.engine.send(Cmd::SetClicks(self.click_source()));
        self.engine.send(Cmd::SetOffset(c.offset_ms / 1000.0));
        self.engine.send(Cmd::SetVol { song: c.vol_song, metro: c.vol_metro, drums: c.vol_drums });
        self.engine.send(Cmd::SetMetro(c.metro));
        self.engine.send(Cmd::CountIn(c.count_in));
        self.engine.send(Cmd::SetLoop(self.loop_secs(bar_times)));
        if self.synced.is_none() {
            self.apply_speed();
        } else if speed_changed {
            if self.song.is_some() {
                self.speed_debounce.set(self.cfg.speed, Instant::now());
            } else {
                self.apply_speed();
            }
        }
        let key = self.key();
        // While a song is still loading the key is incomplete; don't save under it.
        if !self.loading_audio && self.settings.songs.get(&key) != Some(&self.cfg) && (self.sheet_path.is_some() || self.audio_path.is_some()) {
            self.settings.songs.insert(key, self.cfg.clone());
            self.dirty_since.get_or_insert(Instant::now());
        }
        self.synced = Some(self.cfg.clone());
    }

    /// Route "Suara drum": REAPER via MIDI when linked, otherwise the built-in synth.
    fn update_drum_output(&mut self) {
        let reaper = self.settings.drum_source == DrumSource::Reaper;
        let (play, chart, offset, latency, vel) = (self.cfg.drums, self.chart.clone(), self.cfg.offset_ms / 1000.0, self.settings.midi_latency_ms, self.cfg.vol_reaper);
        let gain_mode = self.settings.reaper_volume == ReaperVolume::Gain;
        self.midi.configure(|m| {
            m.enabled = reaper;
            m.play = play;
            m.chart = chart;
            m.offset_s = offset;
            m.latency_ms = latency;
            m.vel_scale = vel;
            m.gain_mode = gain_mode;
        });
        let builtin = self.cfg.drums && !(reaper && self.midi.is_linked());
        if self.builtin_drums_sent != Some(builtin) {
            self.engine.send(Cmd::SetDrums(builtin));
            self.builtin_drums_sent = Some(builtin);
        }
    }

    fn launch_reaper(&mut self) {
        match std::process::Command::new(&self.settings.reaper_launcher).spawn() {
            Ok(mut child) => {
                self.launch_error = None;
                // Reap the launcher when REAPER exits so it doesn't linger as a zombie.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => self.launch_error = Some(format!("Gagal menjalankan {}: {e}", self.settings.reaper_launcher)),
        }
    }

    fn drum_sound_menu(&mut self, ui: &mut egui::Ui) {
        let before = (self.settings.drum_source, self.settings.midi_latency_ms, self.settings.reaper_volume);
        let status = self.midi.status();
        let src = match self.settings.drum_source {
            DrumSource::Builtin => "Bawaan",
            DrumSource::Reaper => "REAPER",
        };
        ui.menu_button(format!("Suara: {src}…"), |ui| {
            ui.set_min_width(300.0);
            ui.label(RichText::new("Sumber suara drum").color(theme::TEXT_DIM));
            ui.radio_value(&mut self.settings.drum_source, DrumSource::Builtin, "Bawaan (synth DrumVis)");
            ui.radio_value(&mut self.settings.drum_source, DrumSource::Reaper, "REAPER (DrumGizmo, preset Anda)");
            if self.settings.drum_source == DrumSource::Reaper {
                ui.separator();
                let (text, color) = status_text(&status);
                ui.label(RichText::new(text).color(color));
                if status != MidiStatus::Linked && ui.button("Buka REAPER Drums").on_hover_text(self.settings.reaper_launcher.clone()).clicked() {
                    self.launch_reaper();
                }
                if let Some(e) = &self.launch_error {
                    ui.label(RichText::new(e).color(theme::ERROR));
                }
                ui.horizontal(|ui| {
                    ui.label("Kompensasi latensi");
                    ui.add(egui::DragValue::new(&mut self.settings.midi_latency_ms).speed(0.5).range(0.0..=200.0).suffix(" ms"))
                        .on_hover_text("Kirim not lebih awal supaya suara REAPER pas dengan lagu");
                });
                ui.label(RichText::new("Slider Volume… → Suara drum (REAPER) bekerja sebagai:").small().color(theme::TEXT_DIM));
                ui.radio_value(&mut self.settings.reaper_volume, ReaperVolume::Velocity, "Velocity (tanpa setup, bunyi ikut lebih lembut)");
                ui.radio_value(&mut self.settings.reaper_volume, ReaperVolume::Gain, "Volume murni (perlu JSFX DrumVis Volume di REAPER)")
                    .on_hover_text("Lihat reaper/README.md. Kembali ke 100% otomatis kalau DrumVis berhenti.");
                ui.label(
                    RichText::new("Suara kit diatur di REAPER; fader REAPER tetap berlaku. Not dikirim lewat port MIDI \"DrumVis\"; selama belum tersambung, suara bawaan dipakai.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }
        });
        if self.settings.drum_source == DrumSource::Reaper {
            let (text, color, hint) = status_short(&status);
            theme::status_dot(ui, color, text).on_hover_text(hint);
        }
        if before != (self.settings.drum_source, self.settings.midi_latency_ms, self.settings.reaper_volume) {
            self.dirty_since.get_or_insert(Instant::now());
        }
    }

    fn toggle_play(&mut self) {
        if self.engine.is_playing() {
            self.engine.send(Cmd::Pause);
        } else {
            self.engine.send(Cmd::Play);
        }
    }

    // ---------- input ----------

    fn handle_keys(&mut self, ctx: &egui::Context, bar_times: &[f64], pos: f64) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        if pressed(Key::Space) {
            self.toggle_play();
        }
        if pressed(Key::Home) {
            let to = self.loop_secs(bar_times).map_or(0.0, |l| l.0);
            self.engine.send(Cmd::Seek(to));
        }
        let cur = bar_at(bar_times, pos);
        if pressed(Key::ArrowLeft) && !bar_times.is_empty() {
            // Within the first 0.3 s of a bar, go to the previous one.
            let i = if pos - bar_times[cur] < 0.3 { cur.saturating_sub(1) } else { cur };
            self.engine.send(Cmd::Seek(bar_times[i].max(0.0)));
        }
        if pressed(Key::ArrowRight) && cur + 1 < bar_times.len() {
            self.engine.send(Cmd::Seek(bar_times[cur + 1].max(0.0)));
        }
        if pressed(Key::OpenBracket) {
            let b = self.cfg.loop_bars.map_or(cur, |(_, b)| b.max(cur));
            self.cfg.loop_bars = Some((cur, b));
            self.cfg.loop_on = true;
        }
        if pressed(Key::CloseBracket) {
            let a = self.cfg.loop_bars.map_or(cur, |(a, _)| a.min(cur));
            self.cfg.loop_bars = Some((a, cur));
            self.cfg.loop_on = true;
        }
        if pressed(Key::L) && self.cfg.loop_bars.is_some() {
            self.cfg.loop_on = !self.cfg.loop_on;
        }
        if pressed(Key::M) {
            self.cfg.metro = !self.cfg.metro;
        }
        if pressed(Key::C) {
            self.cfg.count_in = !self.cfg.count_in;
        }
        if pressed(Key::D) {
            self.cfg.drums = !self.cfg.drums;
        }
        if pressed(Key::Minus) {
            self.cfg.zoom_bars = (self.cfg.zoom_bars + 1.0).min(8.0);
        }
        if pressed(Key::Equals) || pressed(Key::Plus) {
            self.cfg.zoom_bars = (self.cfg.zoom_bars - 1.0).max(1.0);
        }
        if pressed(Key::Comma) {
            self.cfg.speed = ((self.cfg.speed - SPEED_STEP) / SPEED_STEP).round() * SPEED_STEP;
            self.cfg.speed = self.cfg.speed.clamp(SPEED_MIN, SPEED_MAX);
        }
        if pressed(Key::Period) {
            self.cfg.speed = ((self.cfg.speed + SPEED_STEP) / SPEED_STEP).round() * SPEED_STEP;
            self.cfg.speed = self.cfg.speed.clamp(SPEED_MIN, SPEED_MAX);
        }
    }

    fn pick_sheet(&mut self) {
        if let Some(p) = rfd::FileDialog::new().set_title("Buka drum sheet").add_filter("Drum sheet (MIDI, MusicXML)", SHEET_EXT).pick_file() {
            self.open_path(&p);
        }
    }

    fn pick_audio(&mut self) {
        if let Some(p) = rfd::FileDialog::new().set_title("Buka lagu / backtrack").add_filter("Audio", AUDIO_EXT).pick_file() {
            self.open_path(&p);
        }
    }

    // ---------- UI ----------

    fn top_bar(&mut self, ui: &mut egui::Ui, timing: Option<&Timing>, pos: f64) {
        ui.horizontal(|ui| {
            // Each file slot is an open button until a file is loaded, then it shows the file name
            // (click to change, × to close). Names shorten to keep room for the readout.
            let room = (ui.available_width() - 100.0 - if timing.is_some() { READOUT_W } else { 40.0 }) / 2.0;
            let max_chars = (((room - 80.0) / 7.5).floor() as usize).clamp(6, 32);
            let sheet = file_slot(ui, "Sheet", self.sheet_path.as_deref(), "Buka sheet…", "MIDI (.mid) atau MusicXML (.musicxml, .xml, .mxl)", max_chars);
            let audio = if self.loading_audio {
                ui.spinner();
                ui.label(RichText::new("Memuat lagu…").color(theme::TEXT_DIM));
                SlotAction::None
            } else {
                file_slot(ui, "Lagu", self.audio_path.as_deref(), "Buka lagu…", "MP3, WAV, FLAC, OGG", max_chars)
            };
            let mut open: Option<PathBuf> = None;
            ui.menu_button("Terakhir…", |ui| {
                ui.label(RichText::new("Sheet").small().color(theme::TEXT_DIM));
                for p in &self.settings.recent_sheets {
                    if ui.button(file_name(p)).on_hover_text(p.display().to_string()).clicked() {
                        open = Some(p.clone());
                        ui.close_menu();
                    }
                }
                ui.separator();
                ui.label(RichText::new("Lagu").small().color(theme::TEXT_DIM));
                for p in &self.settings.recent_audio {
                    if ui.button(file_name(p)).on_hover_text(p.display().to_string()).clicked() {
                        open = Some(p.clone());
                        ui.close_menu();
                    }
                }
            });
            if let Some(p) = open {
                self.open_path(&p);
            }
            match sheet {
                SlotAction::Open => self.pick_sheet(),
                SlotAction::Close => self.close_sheet(),
                SlotAction::None => {}
            }
            match audio {
                SlotAction::Open => self.pick_audio(),
                SlotAction::Close => self.close_audio(),
                SlotAction::None => {}
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Button::new("?").corner_radius(13.0).min_size(egui::vec2(26.0, 26.0))).on_hover_text(SHORTCUTS);
                ui.add_space(8.0);
                if let Some(t) = timing {
                    let beat = t.beat_of(pos);
                    let (bpm, sig, bar_no, beat_no, beats) = match t {
                        Timing::Chart(c, _) => {
                            let b = beat.max(0.0);
                            let ts = c.time_sig_at(b);
                            let bar = self.chart_bars.iter().rev().find(|x| x.start_beat <= b + 1e-9).copied();
                            let (bar_no, beat_no, beats) = bar.map_or((0, 0, ts.num as usize), |x| {
                                let in_bar = ((b - x.start_beat) / (4.0 / x.den as f64)).floor() as usize + 1;
                                (x.index + 1, in_bar.min(x.num as usize), x.num as usize)
                            });
                            (c.tempo.bpm_at(b), format!("{}/{}", ts.num, ts.den), bar_no, beat_no, beats)
                        }
                        Timing::Grid { bpm, .. } => {
                            let b = beat.max(0.0);
                            (*bpm, "4/4".into(), (b / 4.0).floor() as usize + 1, (b % 4.0).floor() as usize + 1, 4)
                        }
                    };
                    readout_rtl(ui, bar_no, beat_no, beats, bpm, self.cfg.speed, &sig);
                }
            });
        });
    }

    fn messages_bar(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        for (i, m) in self.messages.iter().enumerate() {
            ui.horizontal(|ui| {
                let color = match m.kind {
                    MsgKind::Info => theme::TEXT_DIM,
                    MsgKind::Warn => theme::WARN,
                    MsgKind::Error => theme::ERROR,
                };
                ui.label(RichText::new(&m.text).color(color));
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.messages.remove(i);
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui, bar_times: &[f64], pos: f64) {
        let end = self.end_s();
        ui.add_space(6.0);
        // Row 1: play, time, song overview.
        ui.horizontal(|ui| {
            let playing = self.engine.is_playing();
            let (label, fill, color) = if playing {
                ("⏸  Jeda", theme::WIDGET_HOVER, theme::TEXT)
            } else {
                ("▶  Putar", theme::ACCENT, theme::ON_ACCENT)
            };
            let play = egui::Button::new(RichText::new(label).size(16.0).strong().color(color)).fill(fill).corner_radius(8.0);
            if ui.add_sized([118.0, 36.0], play).on_hover_text("Spasi").clicked() {
                self.toggle_play();
            }
            if ui.add_sized([36.0, 36.0], egui::Button::new("⏮").corner_radius(8.0)).on_hover_text("Ke awal, atau ke awal loop (Home)").clicked() {
                let to = self.loop_secs(bar_times).map_or(0.0, |l| l.0);
                self.engine.send(Cmd::Seek(to));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(fmt_time(pos)).font(theme::num(22.0)).color(theme::TEXT));
            ui.label(RichText::new(format!("/ {}", fmt_time(end))).font(theme::num(15.0)).color(theme::TEXT_DIM));
            ui.add_space(6.0);
            ui.menu_button("Volume…", |ui| {
                ui.set_min_width(240.0);
                if self.song.is_some() {
                    ui.add(egui::Slider::new(&mut self.cfg.vol_song, 0.0..=1.0).show_value(false).text("Lagu"));
                }
                ui.add(egui::Slider::new(&mut self.cfg.vol_metro, 0.0..=1.0).show_value(false).text("Metronome"));
                if self.chart.is_some() {
                    if self.settings.drum_source == DrumSource::Reaper {
                        ui.add(egui::Slider::new(&mut self.cfg.vol_reaper, 0.0..=1.0).show_value(false).text("Suara drum (REAPER)"))
                            .on_hover_text("Mengecilkan velocity not yang dikirim ke REAPER. Volume akhir juga diatur fader di REAPER.");
                    } else {
                        ui.add(egui::Slider::new(&mut self.cfg.vol_drums, 0.0..=1.0).show_value(false).text("Suara drum (bawaan)"));
                    }
                }
            });
            let w = ui.available_width() - 4.0;
            let lp = self.loop_secs(bar_times);
            match transport::timeline(ui, w, bar_times, end, pos, lp, &mut self.timeline_drag) {
                TimelineAction::Seek(t) => self.engine.send(Cmd::Seek(t.max(0.0))),
                TimelineAction::Loop(a, b) => {
                    let ia = bar_at(bar_times, a);
                    let ib = bar_at(bar_times, b - 1e-6);
                    self.cfg.loop_bars = Some((ia, ib.max(ia)));
                    self.cfg.loop_on = true;
                    self.engine.send(Cmd::Seek(a.max(0.0)));
                }
                TimelineAction::None => {}
            }
        });
        ui.add_space(4.0);

        // Row 2: practice tools.
        ui.horizontal_wrapped(|ui| {
            theme::group_label(ui, "Tempo");
            let mut pct = (self.cfg.speed * 100.0).round();
            let r = ui.add(egui::Slider::new(&mut pct, SPEED_MIN * 100.0..=SPEED_MAX * 100.0).step_by(SPEED_STEP * 100.0).suffix("%"));
            r.on_hover_text("Kecepatan latihan tanpa mengubah nada ( , dan . )");
            self.cfg.speed = (pct / 100.0).clamp(SPEED_MIN, SPEED_MAX);
            if self.speed_state.target.is_some() || self.speed_debounce.is_pending() {
                ui.spinner();
            }
            ui.separator();

            let has_loop = self.cfg.loop_bars.is_some();
            ui.add_enabled_ui(has_loop, |ui| {
                theme::pill(ui, &mut self.cfg.loop_on, "Loop")
                    .on_hover_text("L. Geser di timeline atau tekan [ dan ] untuk memilih bagian")
                    .on_disabled_hover_text("Pilih bagian dulu: geser di timeline, atau tekan [ dan ]");
            });
            if let (Some((a, b)), true) = (self.cfg.loop_bars, has_loop) {
                ui.label(RichText::new(format!("birama {}–{}", a + 1, b + 1)).color(theme::TEXT_DIM));
                if ui.add(egui::Button::new(RichText::new("×").color(theme::TEXT_DIM)).frame(false)).on_hover_text("Hapus loop").clicked() {
                    self.cfg.loop_bars = None;
                    self.cfg.loop_on = false;
                }
            }
            theme::pill(ui, &mut self.cfg.count_in, "Count-in").on_hover_text("C. Satu birama ketukan sebelum mulai");
            theme::pill(ui, &mut self.cfg.metro, "Metronome").on_hover_text("M");
            if self.chart.is_some() {
                theme::pill(ui, &mut self.cfg.drums, "Suara drum").on_hover_text("D. Putar not dari sheet");
                self.drum_sound_menu(ui);
            }
        });

        // Row 3: sheet ↔ song sync and tempo info.
        let show_sync = self.chart.is_some() && (self.song.is_some() || self.loading_audio);
        let show_bpm = self.song.is_some() || self.loading_audio || self.chart.is_none();
        if show_sync || show_bpm {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| self.sync_row(ui, show_sync));
        }
        ui.add_space(6.0);
    }

    fn sync_row(&mut self, ui: &mut egui::Ui, show_sync: bool) {
        if show_sync {
            theme::group_label(ui, "Offset").on_hover_text("Waktu lagu saat ketukan pertama sheet");
            if ui.small_button("−10").on_hover_text("−10 ms").clicked() {
                self.cfg.offset_ms -= 10.0;
            }
            ui.add(egui::DragValue::new(&mut self.cfg.offset_ms).speed(2.0).suffix(" ms").range(-60_000.0..=60_000.0));
            if ui.small_button("+10").on_hover_text("+10 ms").clicked() {
                self.cfg.offset_ms += 10.0;
            }
            if let (Some(b), Some(c)) = (&self.bpm, &self.chart) {
                let beat_s = 60.0 / c.tempo.bpm_at(0.0);
                if ui.small_button("−1 ketukan").clicked() {
                    self.cfg.offset_ms -= beat_s * 1000.0;
                }
                if ui.small_button("+1 ketukan").clicked() {
                    self.cfg.offset_ms += beat_s * 1000.0;
                }
                if ui.button("Samakan dengan beat pertama lagu").on_hover_text(format!("Set offset ke {:.0} ms", b.first_beat_s * 1000.0)).clicked() {
                    self.cfg.offset_ms = (b.first_beat_s * 1000.0).round();
                }
            }
            ui.separator();
        }
        if self.song.is_some() || self.loading_audio {
            if self.analyzing {
                ui.spinner();
                ui.label(RichText::new("Mendeteksi BPM…").color(theme::TEXT_DIM));
            } else if let Some(b) = self.bpm.clone() {
                theme::group_label(ui, "BPM lagu");
                ui.label(RichText::new(format!("{:.1}", b.bpm)).font(theme::num(16.0)).color(theme::TEXT))
                    .on_hover_text(format!("Keyakinan deteksi {:.0}%", b.confidence * 100.0));
                if self.chart.is_none() {
                    for alt in &b.alternatives {
                        if ui.small_button(format!("{alt:.1}")).on_hover_text("Pakai tempo ini untuk metronome").clicked() {
                            self.cfg.bpm_override = Some(*alt);
                        }
                    }
                    let mut v = self.cfg.bpm_override.unwrap_or(b.bpm);
                    theme::group_label(ui, "Metronome");
                    if ui.add(egui::DragValue::new(&mut v).speed(0.1).range(30.0..=300.0).suffix(" BPM")).changed() {
                        self.cfg.bpm_override = Some(v);
                    }
                    if self.cfg.bpm_override.is_some() && ui.small_button("Reset").clicked() {
                        self.cfg.bpm_override = None;
                    }
                }
                if let Some(c) = &self.chart {
                    let sb = c.tempo.bpm_at(0.0);
                    let diff = [b.bpm, b.bpm * 2.0, b.bpm / 2.0].iter().map(|x| ((x - sb) / sb).abs()).fold(f64::MAX, f64::min);
                    if diff > BPM_MISMATCH {
                        theme::status_dot(ui, theme::WARN, &format!("Sheet {sb:.0} BPM, lagu {:.1} BPM", b.bpm))
                            .on_hover_text("Sheet dan lagu mungkin tidak cocok. Cek tempo atau offset.");
                    }
                }
            }
        } else if self.chart.is_none() {
            let mut v = self.cfg.bpm_override.unwrap_or(120.0);
            theme::group_label(ui, "Metronome");
            if ui.add(egui::DragValue::new(&mut v).speed(0.2).range(30.0..=300.0).suffix(" BPM")).changed() {
                self.cfg.bpm_override = Some(v);
            }
        }
    }
}

fn status_text(s: &MidiStatus) -> (String, egui::Color32) {
    match s {
        MidiStatus::Linked => ("Tersambung ke REAPER".into(), theme::OK),
        MidiStatus::NoReaper => ("REAPER belum berjalan — memakai suara bawaan".into(), theme::WARN),
        MidiStatus::Connecting => ("Menyambungkan ke REAPER…".into(), theme::WARN),
        MidiStatus::Off => ("Mati".into(), theme::TEXT_DIM),
        MidiStatus::Error(e) => (format!("Error MIDI: {e}"), theme::ERROR),
    }
}

/// Short status for the toolbar; the full explanation goes in the tooltip.
fn status_short(s: &MidiStatus) -> (&'static str, egui::Color32, String) {
    match s {
        MidiStatus::Linked => ("tersambung", theme::OK, "Not drum dikirim ke REAPER lewat port MIDI \"DrumVis\".".into()),
        MidiStatus::NoReaper => ("belum tersambung", theme::WARN, "REAPER belum berjalan. Suara bawaan dipakai sampai REAPER tersambung.".into()),
        MidiStatus::Connecting => ("Menyambungkan…", theme::WARN, "Menyambungkan ke REAPER…".into()),
        MidiStatus::Off => ("MIDI mati", theme::TEXT_DIM, "Output MIDI tidak aktif.".into()),
        MidiStatus::Error(e) => ("Error MIDI", theme::ERROR, e.clone()),
    }
}

/// Position readout, sized to be read from behind the kit: bar number, beat lights, tempo, meter.
/// Called inside a right-to-left layout, so items are added from the right edge inwards.
fn readout_rtl(ui: &mut egui::Ui, bar_no: usize, beat_no: usize, beats: usize, bpm: f64, speed: f64, sig: &str) {
    ui.spacing_mut().item_spacing.x = 6.0;
    ui.label(RichText::new(sig).font(theme::num(20.0)).color(theme::TEXT_DIM)).on_hover_text("Birama (time signature)");
    ui.add_space(12.0);

    let shown = bpm * speed;
    if (speed - 1.0).abs() > 1e-9 {
        ui.label(RichText::new(format!("{:.0}%", speed * 100.0)).font(theme::num(16.0)).color(theme::ACCENT))
            .on_hover_text(format!("Tempo asli {bpm:.1} BPM"));
    }
    ui.label(RichText::new("BPM").color(theme::TEXT_DIM));
    let bpm_txt = if (shown - shown.round()).abs() < 0.05 { format!("{shown:.0}") } else { format!("{shown:.1}") };
    ui.label(RichText::new(bpm_txt).font(theme::num(30.0)).color(theme::TEXT));
    ui.add_space(16.0);

    // One light per beat; the current beat glows bronze, beat 1 is drawn larger.
    let beats = beats.clamp(1, 16);
    let step = 18.0;
    let (r, p) = ui.allocate_painter(egui::vec2(step * beats as f32, 30.0), egui::Sense::hover());
    for i in 0..beats {
        let c = egui::pos2(r.rect.left() + step * (i as f32 + 0.5), r.rect.center().y);
        let rad = if i == 0 { 6.5 } else { 5.0 };
        if i + 1 == beat_no {
            p.circle_filled(c, rad + 2.5, theme::ACCENT.gamma_multiply(0.25));
            p.circle_filled(c, rad, theme::ACCENT);
        } else {
            p.circle_stroke(c, rad - 0.5, egui::Stroke::new(1.5_f32, theme::BAR_LINE));
        }
    }
    r.on_hover_text(format!("Ketukan {beat_no} dari {beats}"));
    ui.add_space(4.0);

    let bar_txt = if bar_no == 0 { "–".to_string() } else { bar_no.to_string() };
    ui.add_sized([44.0, 30.0], egui::Label::new(RichText::new(bar_txt).font(theme::num(30.0)).color(theme::TEXT)));
    ui.label(RichText::new("Birama").color(theme::TEXT_DIM));
}

enum SlotAction {
    None,
    Open,
    Close,
}

/// File slot in the header: an open button when empty; when loaded, the file name
/// (click to change) with a close button.
fn file_slot(ui: &mut egui::Ui, kind: &str, p: Option<&Path>, open_label: &str, formats: &str, max_chars: usize) -> SlotAction {
    let Some(p) = p else {
        return if ui.button(open_label).on_hover_text(formats).clicked() { SlotAction::Open } else { SlotAction::None };
    };
    let mut act = SlotAction::None;
    egui::Frame::default()
        .fill(theme::BG)
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin { left: 2, right: 2, top: 1, bottom: 1 })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let mut job = egui::text::LayoutJob::default();
            job.append(&format!("{kind}  "), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(14.0), color: theme::TEXT_DIM, ..Default::default() });
            job.append(&short_name(p, max_chars), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(14.0), color: theme::TEXT, ..Default::default() });
            if ui.add(egui::Button::new(job).frame(false).min_size(egui::vec2(0.0, 24.0))).on_hover_text(format!("{}\nKlik untuk ganti file", p.display())).clicked() {
                act = SlotAction::Open;
            }
            if ui.add(egui::Button::new(RichText::new("×").color(theme::TEXT_DIM)).frame(false).min_size(egui::vec2(24.0, 24.0))).on_hover_text(format!("Tutup {}", kind.to_lowercase())).clicked() {
                act = SlotAction::Close;
            }
        });
    act
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// File name shortened for the header (full path is in the tooltip / recent menu).
fn short_name(p: &Path, max: usize) -> String {
    let n = file_name(p);
    if n.chars().count() > max {
        format!("{}…", n.chars().take(max.saturating_sub(1)).collect::<String>())
    } else {
        n
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_jobs();

        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        for p in dropped {
            self.open_path(&p);
        }

        let timing = self.timing();
        let bars = timing.as_ref().map(|t| self.bar_marks(t)).unwrap_or_default();
        let bar_times: Vec<f64> = match &timing {
            Some(t) => bars.iter().map(|b| t.time_of(b.start)).collect(),
            None => vec![],
        };
        let pos = self.engine.position();
        self.handle_keys(ctx, &bar_times, pos);

        self.messages.retain(|m| m.kind != MsgKind::Info || m.at.elapsed() < Duration::from_secs(6));

        egui::TopBottomPanel::top("top").frame(egui::Frame::default().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12, 8))).show(ctx, |ui| {
            self.top_bar(ui, timing.as_ref(), pos);
            if !self.messages.is_empty() {
                ui.add_space(4.0);
                self.messages_bar(ui);
            }
        });
        egui::TopBottomPanel::bottom("transport").frame(egui::Frame::default().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12, 6))).show(ctx, |ui| {
            self.transport(ui, &bar_times, pos);
        });
        egui::CentralPanel::default().frame(egui::Frame::default().fill(theme::BG)).show(ctx, |ui| {
            let beat = timing.as_ref().map_or(0.0, |t| t.beat_of(pos));
            let cur_bar = bars.iter().rev().find(|b| b.start <= beat + 1e-9).copied();
            let bar_beats = cur_bar.map_or(4.0, |b| bar_len_beats(b.num, b.den));
            let beats_per_sec = timing.as_ref().map_or(2.0, |t| t.beat_of(pos + 1.0) - t.beat_of(pos));
            let loop_beats = timing.as_ref().and_then(|t| self.loop_secs(&bar_times).map(|(a, b)| (t.beat_of(a), t.beat_of(b))));
            let overlay = if self.engine.counting_in() {
                Some("Count-in…")
            } else if self.loading_audio && self.chart.is_none() {
                Some("Memuat lagu…")
            } else {
                None
            };
            let hint = if self.song.is_some() {
                "Lagu sudah dimuat\nBuka drum sheet (MIDI atau MusicXML) untuk melihat not. Metronome sudah bisa dipakai."
            } else {
                "Buka drum sheet untuk mulai\nMIDI atau MusicXML, bisa ditambah lagu atau backtrack. Bisa juga seret file ke jendela ini."
            };
            let notes: &[crate::model::Note] = self.chart.as_ref().map_or(&[], |c| &c.notes);
            let resp = highway::draw(
                ui,
                &HighwayInput {
                    lanes: &self.lanes,
                    notes,
                    bars: &bars,
                    pos_beat: beat,
                    beats_visible: self.cfg.zoom_bars as f64 * bar_beats,
                    loop_beats,
                    flash_beats: FLASH_S * beats_per_sec,
                    empty_hint: hint,
                    overlay,
                    icons: Some(&self.icons),
                },
            );
            if self.lanes.is_empty() && !self.loading_audio {
                let c = highway::content_center(resp.rect);
                let has_song = self.song.is_some();
                let w = if has_song { 150.0 } else { 300.0 };
                let r = egui::Rect::from_center_size(c + egui::vec2(0.0, 44.0), egui::vec2(w, 38.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                    let open = egui::Button::new(RichText::new("Buka sheet…").strong().color(theme::ON_ACCENT)).fill(theme::ACCENT).corner_radius(8.0);
                    if ui.add_sized([142.0, 36.0], open).clicked() {
                        self.pick_sheet();
                    }
                    if !has_song && ui.add_sized([142.0, 36.0], egui::Button::new("Buka lagu…").corner_radius(8.0)).clicked() {
                        self.pick_audio();
                    }
                });
            }
            if resp.hovered() {
                let zoom = ctx.input(|i| i.zoom_delta());
                if (zoom - 1.0).abs() > 1e-3 {
                    self.cfg.zoom_bars = (self.cfg.zoom_bars / zoom).clamp(1.0, 8.0);
                }
                // Scroll to look around while paused.
                let scroll = ctx.input(|i| i.smooth_scroll_delta);
                let d = if scroll.x.abs() > scroll.y.abs() { scroll.x } else { scroll.y };
                if !self.engine.is_playing() && d.abs() > 0.5 && zoom == 1.0 {
                    if let Some(t) = &timing {
                        let w = resp.rect.width().max(1.0) as f64;
                        let beats = -(d as f64) / w * self.cfg.zoom_bars as f64 * bar_beats;
                        let to = t.time_of(beat + beats).clamp(0.0, self.end_s().max(0.0));
                        self.engine.send(Cmd::Seek(to));
                    }
                }
            }
        });

        self.sync_engine(&bar_times);
        self.update_drum_output();
        let dragging = ctx.input(|i| i.pointer.any_down());
        if !dragging {
            if let Some(speed) = self.speed_debounce.ready(Instant::now(), Duration::from_millis(300)) {
                if speed == self.cfg.speed {
                    self.apply_speed();
                }
            }
        }

        if let Some(since) = self.dirty_since {
            if since.elapsed() > Duration::from_millis(1500) {
                self.settings.save();
                self.dirty_since = None;
            }
        }
        if self.engine.is_playing()
            || self.loading_audio
            || self.analyzing
            || self.speed_state.target.is_some()
            || self.timeline_drag.is_some()
            || self.speed_debounce.is_pending()
        {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let key = self.key();
        if !self.loading_audio && (self.sheet_path.is_some() || self.audio_path.is_some()) {
            self.settings.songs.insert(key, self.cfg.clone());
        }
        self.settings.save();
    }
}

/// Holds the latest value until it has been stable for a while.
pub struct Debounce<T> {
    pending: Option<(T, Instant)>,
}

impl<T: Copy + PartialEq> Default for Debounce<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + PartialEq> Debounce<T> {
    pub fn new() -> Self {
        Debounce { pending: None }
    }
    /// Record a new value seen at `now`.
    pub fn set(&mut self, v: T, now: Instant) {
        if self.pending.is_none_or(|(p, _)| p != v) {
            self.pending = Some((v, now));
        }
    }
    /// The value, once it has not changed for `delay`.
    pub fn ready(&mut self, now: Instant, delay: Duration) -> Option<T> {
        match self.pending {
            Some((v, at)) if now.saturating_duration_since(at) >= delay => {
                self.pending = None;
                Some(v)
            }
            _ => None,
        }
    }
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// What the app must do to make the engine play at a requested speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpeedAction {
    /// Engine already plays (or will play) this speed.
    Nothing,
    /// Send the original, unstretched song.
    UseOriginal,
    /// Start time-stretching the song to this speed.
    Stretch(f64),
}

/// Tracks which song buffer speed the engine has and which one is being prepared.
#[derive(Debug, Default)]
pub struct SpeedState {
    /// Speed of the song buffer currently in the engine (None = none sent yet).
    pub active: Option<f64>,
    /// Speed being stretched in the background.
    pub target: Option<f64>,
}

impl SpeedState {
    /// Decide what to do for `speed`, updating the bookkeeping.
    pub fn request(&mut self, speed: f64) -> SpeedAction {
        if (speed - 1.0).abs() < 1e-9 {
            self.target = None;
            if self.active == Some(1.0) {
                return SpeedAction::Nothing;
            }
            self.active = Some(1.0);
            return SpeedAction::UseOriginal;
        }
        if self.target == Some(speed) || (self.target.is_none() && self.active == Some(speed)) {
            return SpeedAction::Nothing;
        }
        self.target = Some(speed);
        SpeedAction::Stretch(speed)
    }
    /// A stretch finished; returns true if it should be sent to the engine.
    pub fn stretched(&mut self, speed: f64) -> bool {
        if self.target == Some(speed) {
            self.target = None;
            self.active = Some(speed);
            true
        } else {
            false
        }
    }
    /// A new song was loaded / closed.
    pub fn reset(&mut self) {
        *self = SpeedState::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_state_round_trip_back_to_original() {
        let mut s = SpeedState::default();
        assert_eq!(s.request(1.0), SpeedAction::UseOriginal);
        assert_eq!(s.request(1.0), SpeedAction::Nothing);
        assert_eq!(s.request(0.65), SpeedAction::Stretch(0.65));
        assert!(s.stretched(0.65));
        assert_eq!(s.request(0.65), SpeedAction::Nothing);
        // Going back to 100% must swap the original buffer back in.
        assert_eq!(s.request(1.0), SpeedAction::UseOriginal);
    }

    #[test]
    fn speed_state_drops_stale_stretch() {
        let mut s = SpeedState::default();
        s.request(1.0);
        assert_eq!(s.request(0.75), SpeedAction::Stretch(0.75));
        assert_eq!(s.request(0.6), SpeedAction::Stretch(0.6));
        assert!(!s.stretched(0.75), "superseded result must be ignored");
        assert!(s.stretched(0.6));
        // Back to 1.0 while a stretch is in flight cancels it.
        assert_eq!(s.request(0.8), SpeedAction::Stretch(0.8));
        assert_eq!(s.request(1.0), SpeedAction::UseOriginal);
        assert!(!s.stretched(0.8));
        assert_eq!(s.request(0.8), SpeedAction::Stretch(0.8), "0.8 was never applied");
    }

    #[test]
    fn speed_state_same_target_in_flight_is_nothing() {
        let mut s = SpeedState::default();
        assert_eq!(s.request(0.7), SpeedAction::Stretch(0.7));
        assert_eq!(s.request(0.7), SpeedAction::Nothing);
    }

    #[test]
    fn debounce_waits_for_stable_value() {
        let t0 = Instant::now();
        let ms = |m| t0 + Duration::from_millis(m);
        let d300 = Duration::from_millis(300);
        let mut d = Debounce::new();
        assert_eq!(d.ready(ms(0), d300), None);
        d.set(0.9, ms(0));
        d.set(0.8, ms(100));
        d.set(0.7, ms(200));
        assert_eq!(d.ready(ms(400), d300), None, "only 200 ms since last change");
        assert_eq!(d.ready(ms(500), d300), Some(0.7));
        assert_eq!(d.ready(ms(900), d300), None, "fires once");
        d.set(0.7, ms(1000));
        d.set(0.7, ms(1200)); // same value does not restart the timer
        assert_eq!(d.ready(ms(1300), d300), Some(0.7));
    }
}
