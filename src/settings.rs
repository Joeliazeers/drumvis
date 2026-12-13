//! Persistent settings: recent files and per-song practice state.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongSettings {
    pub offset_ms: f64,
    pub speed: f64,
    pub loop_bars: Option<(usize, usize)>,
    pub loop_on: bool,
    pub vol_song: f32,
    pub vol_metro: f32,
    pub vol_drums: f32,
    /// Volume of sheet drums sent to REAPER (scales MIDI velocity; REAPER's own faders still apply).
    pub vol_reaper: f32,
    pub zoom_bars: f32,
    pub metro: bool,
    pub drums: bool,
    pub count_in: bool,
    /// Manual / chosen BPM when there is no sheet.
    pub bpm_override: Option<f64>,
}

impl Default for SongSettings {
    fn default() -> Self {
        SongSettings {
            offset_ms: 0.0,
            speed: 1.0,
            loop_bars: None,
            loop_on: false,
            vol_song: 0.9,
            vol_metro: 0.6,
            vol_drums: 0.7,
            vol_reaper: 1.0,
            zoom_bars: 3.0,
            metro: true,
            drums: true,
            count_in: true,
            bpm_override: None,
        }
    }
}

impl SongSettings {
    /// Defaults depend on what is loaded: with a backtrack, sheet drums and metronome start off.
    pub fn defaults_for(has_audio: bool) -> Self {
        SongSettings { drums: !has_audio, metro: !has_audio, ..Default::default() }
    }
}

/// Where "Suara drum" comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrumSource {
    /// Built-in synthesizer.
    #[default]
    Builtin,
    /// MIDI to REAPER (DrumGizmo) via a virtual port.
    Reaper,
}

/// How the "Suara drum (REAPER)" volume slider acts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaperVolume {
    /// Scale the MIDI velocity of the notes sent (works with any REAPER setup; softer timbre too).
    #[default]
    Velocity,
    /// Send MIDI CC7 to the DrumVis volume JSFX in REAPER, which scales the audio (needs reaper/DrumVis_Volume.jsfx).
    Gain,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub recent_sheets: Vec<PathBuf>,
    pub recent_audio: Vec<PathBuf>,
    pub songs: HashMap<String, SongSettings>,
    pub drum_source: DrumSource,
    pub reaper_volume: ReaperVolume,
    /// Send MIDI this many ms early to compensate REAPER's output latency.
    pub midi_latency_ms: f64,
    /// Command that starts the user's REAPER drum setup.
    pub reaper_launcher: String,
}

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        Settings {
            recent_sheets: vec![],
            recent_audio: vec![],
            songs: HashMap::new(),
            drum_source: DrumSource::Builtin,
            reaper_volume: ReaperVolume::Velocity,
            midi_latency_ms: 0.0,
            reaper_launcher: format!("{home}/.local/bin/drums"),
        }
    }
}

pub const MAX_RECENT: usize = 10;

/// Absolute, canonical form of a user-supplied path (so recent files work from anywhere).
pub fn normalize(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
}

impl Settings {
    pub fn key(sheet: Option<&Path>, audio: Option<&Path>) -> String {
        let show = |p: Option<&Path>| p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{}|{}", show(sheet), show(audio))
    }
    pub fn push_recent(list: &mut Vec<PathBuf>, p: &Path) {
        list.retain(|x| x != p);
        list.insert(0, p.to_path_buf());
        list.truncate(MAX_RECENT);
    }
    pub fn from_json(s: &str) -> Settings {
        serde_json::from_str(s).unwrap_or_default()
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }
    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "drumvis").map(|d| d.config_dir().join("settings.json"))
    }
    pub fn load() -> Settings {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).map(|s| Self::from_json(&s)).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Some(p) = Self::path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, self.to_json()).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_json() {
        let mut s = Settings::default();
        Settings::push_recent(&mut s.recent_sheets, Path::new("/a/b.mid"));
        s.songs.insert("k".into(), SongSettings { offset_ms: 120.0, loop_bars: Some((2, 5)), ..Default::default() });
        let back = Settings::from_json(&s.to_json());
        assert_eq!(back, s);
    }

    #[test]
    fn corrupt_json_gives_default() {
        assert_eq!(Settings::from_json("{not json"), Settings::default());
        // missing fields fall back to defaults
        let partial = Settings::from_json(r#"{"songs":{"x":{"speed":0.7}}}"#);
        assert_eq!(partial.songs["x"].speed, 0.7);
        assert_eq!(partial.songs["x"].zoom_bars, 3.0);
    }

    #[test]
    fn recent_dedup_and_cap() {
        let mut v = Vec::new();
        for i in 0..15 {
            Settings::push_recent(&mut v, Path::new(&format!("/f{i}")));
        }
        Settings::push_recent(&mut v, Path::new("/f10"));
        assert_eq!(v.len(), MAX_RECENT);
        assert_eq!(v[0], PathBuf::from("/f10"));
        assert_eq!(v.iter().filter(|p| p.as_path() == Path::new("/f10")).count(), 1);
    }

    #[test]
    fn defaults_with_audio_mute_sheet_drums_via_toggle() {
        let with = SongSettings::defaults_for(true);
        assert!(!with.drums, "sheet drums off when a backtrack is loaded");
        assert!(with.vol_drums > 0.0, "volume stays usable when toggled on");
        assert!(!with.metro);
        let without = SongSettings::defaults_for(false);
        assert!(without.drums && without.metro);
    }

    #[test]
    fn normalize_makes_absolute() {
        let p = normalize(Path::new("Cargo.toml"));
        assert!(p.is_absolute());
        assert!(p.ends_with("Cargo.toml"));
        let missing = normalize(Path::new("no/such/file.mid"));
        assert!(missing.is_absolute());
    }

    #[test]
    fn drum_source_defaults_and_old_files() {
        let d = Settings::default();
        assert_eq!(d.drum_source, DrumSource::Builtin);
        assert_eq!(d.midi_latency_ms, 0.0);
        assert!(d.reaper_launcher.ends_with(".local/bin/drums"), "{}", d.reaper_launcher);
        // settings written by older versions lack the new fields
        let old = Settings::from_json(r#"{"recent_sheets":[],"recent_audio":[],"songs":{}}"#);
        assert_eq!(old.drum_source, DrumSource::Builtin);
        assert!(old.reaper_launcher.ends_with(".local/bin/drums"));
        let s = Settings { drum_source: DrumSource::Reaper, midi_latency_ms: 12.0, ..Default::default() };
        let back = Settings::from_json(&s.to_json());
        assert_eq!(back.drum_source, DrumSource::Reaper);
        assert_eq!(back.midi_latency_ms, 12.0);
    }

    #[test]
    fn key_combines_paths() {
        let a = Settings::key(Some(Path::new("/s.mid")), Some(Path::new("/t.mp3")));
        let b = Settings::key(Some(Path::new("/s.mid")), None);
        assert_ne!(a, b);
        assert_eq!(a, Settings::key(Some(Path::new("/s.mid")), Some(Path::new("/t.mp3"))));
    }
}
