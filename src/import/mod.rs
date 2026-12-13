//! Sheet importers (MIDI, MusicXML).

pub mod midi;
pub mod musicxml;

use crate::model::Chart;
use anyhow::{bail, Context, Result};
use std::path::Path;

/// Load a drum chart, choosing the parser from the file extension.
pub fn load_chart(path: &Path) -> Result<Chart> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes = std::fs::read(path).with_context(|| format!("Tidak bisa membaca {}", path.display()))?;
    let mut chart = match ext.as_str() {
        "mid" | "midi" => midi::load_midi(&bytes)?,
        "mxl" => musicxml::load_mxl(&bytes)?,
        "xml" | "musicxml" => musicxml::load_musicxml_str(&String::from_utf8_lossy(&bytes))?,
        _ => bail!("Format file tidak didukung: .{ext}"),
    };
    if chart.title.is_empty() {
        chart.title = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    }
    Ok(chart)
}

/// Round the chart length up to the end of the bar containing `last_beat`.
pub(crate) fn finish_chart(chart: &mut crate::model::Chart) {
    chart.notes.sort_by(|a, b| a.beat.total_cmp(&b.beat).then(a.lane.cmp(&b.lane)));
    let last = chart.notes.last().map_or(0.0, |n| n.beat);
    chart.length_beats = chart.length_beats.max(last + 1e-6);
    let bars = chart.bars();
    if let Some(b) = bars.last() {
        chart.length_beats = b.start_beat + crate::model::bar_len_beats(b.num, b.den);
    }
}
