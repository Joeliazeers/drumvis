//! MusicXML (score-partwise) and compressed .mxl → Chart.

use super::midi::articulation_for;
use crate::model::{bar_len_beats, Articulation, Chart, Lane, Note, TempoMap, TimeSig};
use anyhow::{anyhow, bail, Context, Result};
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::io::Read;

const MAX_EXPANDED_MEASURES: usize = 20_000;

#[derive(Debug, Clone)]
struct MNote {
    off: f64,
    lane: Lane,
    vel: u8,
    art: Articulation,
}

#[derive(Debug, Clone, Default)]
struct Measure {
    notes: Vec<MNote>,
    tempos: Vec<(f64, f64)>,
    len: f64,
    sig: (u8, u8),
    forward: bool,
    backward: Option<u32>,
    ending: Option<Vec<u32>>,
}

struct Instrument {
    name: String,
    gm: Option<u8>,
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(name))
}

fn child_text<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|c| c.text()).map(str::trim)
}

fn has_desc(n: Node, name: &str) -> bool {
    n.descendants().any(|d| d.has_tag_name(name))
}

pub fn load_musicxml_str(xml: &str) -> Result<Chart> {
    // MusicXML exports almost always carry a DOCTYPE; allow it (no external entities are fetched).
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = Document::parse_with_options(xml, opts).map_err(|e| anyhow!("File MusicXML tidak valid: {e}"))?;
    let root = doc.root_element();
    if root.has_tag_name("score-timewise") {
        bail!("MusicXML format score-timewise belum didukung; ekspor ulang sebagai score-partwise.");
    }
    if !root.has_tag_name("score-partwise") {
        bail!("Bukan file MusicXML (elemen root: {}).", root.tag_name().name());
    }

    let title = child(root, "work")
        .and_then(|w| child_text(w, "work-title"))
        .or_else(|| child_text(root, "movement-title"))
        .unwrap_or("")
        .to_string();

    // Instruments per part: id → (name, GM key)
    let mut instruments: HashMap<String, HashMap<String, Instrument>> = HashMap::new();
    if let Some(pl) = child(root, "part-list") {
        for sp in pl.children().filter(|c| c.has_tag_name("score-part")) {
            let pid = sp.attribute("id").unwrap_or("").to_string();
            let mut map = HashMap::new();
            for si in sp.children().filter(|c| c.has_tag_name("score-instrument")) {
                let id = si.attribute("id").unwrap_or("").to_string();
                let name = child_text(si, "instrument-name").unwrap_or("").to_string();
                map.insert(id, Instrument { name, gm: None });
            }
            for mi in sp.children().filter(|c| c.has_tag_name("midi-instrument")) {
                let id = mi.attribute("id").unwrap_or("").to_string();
                let gm = child_text(mi, "midi-unpitched").and_then(|t| t.parse::<u8>().ok()).map(|v| v.saturating_sub(1));
                map.entry(id).or_insert(Instrument { name: String::new(), gm: None }).gm = gm;
            }
            instruments.insert(pid, map);
        }
    }

    let parts: Vec<Node> = root.children().filter(|c| c.has_tag_name("part")).collect();
    let drum_parts: Vec<&Node> = parts.iter().filter(|p| has_desc(**p, "unpitched")).collect();
    let Some(part) = drum_parts.first() else {
        bail!("File MusicXML tidak berisi part drum (tidak ada not <unpitched>).");
    };
    let mut warnings = Vec::new();
    if drum_parts.len() > 1 {
        warnings.push(format!("Ada {} part drum; memakai part pertama.", drum_parts.len()));
    }
    let empty = HashMap::new();
    let pid = part.attribute("id").unwrap_or("");
    let inst = instruments.get(pid).unwrap_or(&empty);
    let mut measures = parse_part(**part, inst, &mut warnings);

    // Tempo marks often live only in the first part; merge them by measure index.
    for other in parts.iter().filter(|p| p.attribute("id") != part.attribute("id")) {
        let om = parse_part(*other, &empty, &mut Vec::new());
        for (i, m) in om.into_iter().enumerate() {
            if let Some(target) = measures.get_mut(i) {
                for t in m.tempos {
                    if !target.tempos.iter().any(|x| (x.0 - t.0).abs() < 1e-9) {
                        target.tempos.push(t);
                    }
                }
            }
        }
    }

    let order = expand_repeats(&measures);
    let mut notes = Vec::new();
    let mut tempos = Vec::new();
    let mut sigs: Vec<TimeSig> = Vec::new();
    let mut start = 0.0;
    for &i in &order {
        let m = &measures[i];
        let sig = effective_sig(m);
        if sigs.last().is_none_or(|t| (t.num, t.den) != sig) {
            sigs.push(TimeSig { beat: start, num: sig.0, den: sig.1 });
        }
        for n in &m.notes {
            notes.push(Note { beat: start + n.off, lane: n.lane, velocity: n.vel, art: n.art });
        }
        for &(off, bpm) in &m.tempos {
            tempos.push((start + off, bpm));
        }
        start += m.len;
    }
    if notes.is_empty() {
        bail!("Part drum tidak berisi not yang bisa dipetakan ke drum.");
    }
    let mut chart = Chart { title, notes, tempo: TempoMap::new(tempos), time_sigs: sigs, length_beats: start, warnings };
    super::finish_chart(&mut chart);
    Ok(chart)
}

/// Time signature describing the measure's real length (handles pickups).
fn effective_sig(m: &Measure) -> (u8, u8) {
    if (bar_len_beats(m.sig.0, m.sig.1) - m.len).abs() < 1e-6 {
        return m.sig;
    }
    for den in [4u8, 8, 16, 32] {
        let num = m.len * den as f64 / 4.0;
        if (num - num.round()).abs() < 1e-6 && num.round() >= 1.0 && num.round() <= 255.0 {
            return (num.round() as u8, den);
        }
    }
    m.sig
}

fn parse_part(part: Node, inst: &HashMap<String, Instrument>, warnings: &mut Vec<String>) -> Vec<Measure> {
    let mut out = Vec::new();
    let mut divisions = 1.0f64;
    let mut sig = (4u8, 4u8);
    let mut current_ending: Option<Vec<u32>> = None;
    let mut unmapped = 0usize;
    let mut jump_warned = false;

    for mel in part.children().filter(|c| c.has_tag_name("measure")) {
        let mut m = Measure::default();
        let mut cursor = 0.0f64;
        let mut max_pos = 0.0f64;
        let mut last_start = 0.0f64;
        let mut m_ending = current_ending.clone();
        let mut ending_closed = false;

        for el in mel.children().filter(|c| c.is_element()) {
            match el.tag_name().name() {
                "attributes" => {
                    if let Some(d) = child_text(el, "divisions").and_then(|t| t.parse::<f64>().ok()) {
                        if d > 0.0 {
                            divisions = d;
                        }
                    }
                    if let Some(t) = child(el, "time") {
                        let beats: u32 = child_text(t, "beats").map(|b| b.split('+').filter_map(|x| x.trim().parse::<u32>().ok()).sum()).unwrap_or(4);
                        let bt: u32 = child_text(t, "beat-type").and_then(|b| b.parse().ok()).unwrap_or(4);
                        sig = (beats.clamp(1, 255) as u8, bt.clamp(1, 64) as u8);
                    }
                }
                "note" => {
                    let grace = child(el, "grace").is_some();
                    let chord = child(el, "chord").is_some();
                    let dur = child_text(el, "duration").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0) / divisions;
                    let start = if chord { last_start } else { cursor };
                    if !chord && !grace {
                        last_start = start;
                        cursor += dur;
                        max_pos = max_pos.max(cursor);
                    }
                    let Some(unp) = child(el, "unpitched") else { continue };
                    if el.children().any(|c| c.has_tag_name("tie") && c.attribute("type") == Some("stop")) {
                        continue;
                    }
                    match note_lane(el, unp, inst) {
                        Some((lane, base)) => {
                            let vel = el
                                .attribute("dynamics")
                                .and_then(|d| d.parse::<f64>().ok())
                                .map(|d| (d * 0.9).round().clamp(1.0, 127.0) as u8)
                                .unwrap_or(90);
                            let art = note_articulation(el, base, grace, vel);
                            let vel = match art {
                                Articulation::Ghost => vel.min(40),
                                Articulation::Accent => vel.max(120),
                                _ => vel,
                            };
                            m.notes.push(MNote { off: start, lane, vel, art });
                        }
                        None => unmapped += 1,
                    }
                }
                "backup" => {
                    let d = child_text(el, "duration").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0) / divisions;
                    cursor = (cursor - d).max(0.0);
                }
                "forward" => {
                    let d = child_text(el, "duration").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0) / divisions;
                    cursor += d;
                    max_pos = max_pos.max(cursor);
                }
                "direction" | "sound" => {
                    if let Some(bpm) = tempo_of(el) {
                        m.tempos.push((cursor, bpm));
                    }
                    let jumps = el.descendants().any(|d| {
                        d.has_tag_name("sound") && ["dacapo", "dalsegno", "tocoda"].iter().any(|a| d.attribute(*a).is_some())
                    });
                    if jumps && !jump_warned {
                        jump_warned = true;
                        warnings.push("D.C./D.S./Coda tidak didukung; lagu diputar lurus tanpa lompatan.".into());
                    }
                }
                "barline" => {
                    if let Some(r) = child(el, "repeat") {
                        match r.attribute("direction") {
                            Some("forward") => m.forward = true,
                            Some("backward") => m.backward = Some(r.attribute("times").and_then(|t| t.parse().ok()).unwrap_or(2)),
                            _ => {}
                        }
                    }
                    if let Some(e) = child(el, "ending") {
                        let nums: Vec<u32> = e.attribute("number").unwrap_or("").split([',', ' ']).filter_map(|x| x.trim().parse().ok()).collect();
                        match e.attribute("type") {
                            Some("start") => {
                                current_ending = Some(nums);
                                m_ending = current_ending.clone();
                            }
                            Some("stop") | Some("discontinue") => {
                                if m_ending.is_none() {
                                    m_ending = Some(nums);
                                }
                                ending_closed = true;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if ending_closed {
            current_ending = None;
        }
        m.ending = m_ending;
        m.sig = sig;
        let full = bar_len_beats(sig.0, sig.1);
        m.len = if mel.attribute("implicit") == Some("yes") && max_pos > 1e-9 && max_pos < full { max_pos } else { full };
        out.push(m);
    }
    if unmapped > 0 {
        warnings.push(format!("{unmapped} not tidak bisa dipetakan ke bagian drum dan dilewati."));
    }
    out
}

fn tempo_of(el: Node) -> Option<f64> {
    let sound = if el.has_tag_name("sound") { Some(el) } else { el.descendants().find(|d| d.has_tag_name("sound")) };
    if let Some(t) = sound.and_then(|s| s.attribute("tempo")).and_then(|t| t.parse::<f64>().ok()) {
        if t > 0.0 {
            return Some(t);
        }
    }
    let met = el.descendants().find(|d| d.has_tag_name("metronome"))?;
    let per_min: f64 = child_text(met, "per-minute")?.parse().ok()?;
    let unit = match child_text(met, "beat-unit").unwrap_or("quarter") {
        "whole" => 4.0,
        "half" => 2.0,
        "eighth" => 0.5,
        "16th" => 0.25,
        _ => 1.0,
    };
    let dotted = if child(met, "beat-unit-dot").is_some() { 1.5 } else { 1.0 };
    let bpm = per_min * unit * dotted;
    (bpm > 0.0).then_some(bpm)
}

fn note_lane(el: Node, unp: Node, inst: &HashMap<String, Instrument>) -> Option<(Lane, Articulation)> {
    let notehead = child_text(el, "notehead").unwrap_or("normal");
    if let Some(i) = child(el, "instrument").and_then(|i| i.attribute("id")).and_then(|id| inst.get(id)) {
        if let Some(r) = i.gm.and_then(Lane::from_gm) {
            return Some(r);
        }
        if let Some(r) = lane_from_name(&i.name) {
            return Some(r);
        }
    }
    let step = child_text(unp, "display-step").unwrap_or("C");
    let oct: i32 = child_text(unp, "display-octave").and_then(|o| o.parse().ok()).unwrap_or(5);
    lane_from_position(step, oct, notehead)
}

fn lane_from_name(name: &str) -> Option<(Lane, Articulation)> {
    use Articulation::*;
    let n = name.to_ascii_lowercase();
    let has = |k: &str| n.contains(k);
    Some(if has("hi-hat") || has("hihat") || has("hi hat") || has("high hat") {
        if has("pedal") || has("foot") {
            (Lane::HiHatPedal, Normal)
        } else if has("open") {
            (Lane::HiHat, Open)
        } else {
            (Lane::HiHat, Normal)
        }
    } else if has("kick") || has("bass drum") {
        (Lane::Kick, Normal)
    } else if has("snare") || has("rim") || has("stick") {
        (Lane::Snare, Normal)
    } else if has("ride") {
        (Lane::Ride, Normal)
    } else if has("crash") || has("splash") || has("china") || has("cymbal") {
        (Lane::Crash, Normal)
    } else if has("floor") {
        (Lane::FloorTom, Normal)
    } else if has("tom") {
        if has("high") || has("hi ") {
            (Lane::Tom1, Normal)
        } else {
            (Lane::Tom2, Normal)
        }
    } else {
        return None;
    })
}

/// Standard 5-line percussion staff positions.
fn lane_from_position(step: &str, oct: i32, notehead: &str) -> Option<(Lane, Articulation)> {
    use Articulation::*;
    let x = matches!(notehead, "x" | "cross" | "circle-x" | "diamond" | "circled");
    let open = notehead == "circle-x" || notehead == "circled";
    Some(match (step, oct, x) {
        ("G", 5, true) => (Lane::HiHat, if open { Open } else { Normal }),
        ("A", 5, true) | ("B", 5, true) | ("C", 6, true) => (Lane::Crash, Normal),
        ("F", 5, true) | ("E", 5, true) => (Lane::Ride, Normal),
        ("D", 4, _) | ("E", 4, true) | ("F", 4, true) => (Lane::HiHatPedal, Normal),
        (_, _, true) => (Lane::HiHat, Normal),
        ("F", 4, false) | ("E", 4, false) => (Lane::Kick, Normal),
        ("C", 5, false) => (Lane::Snare, Normal),
        ("E", 5, false) | ("F", 5, false) | ("G", 5, false) => (Lane::Tom1, Normal),
        ("D", 5, false) | ("B", 4, false) => (Lane::Tom2, Normal),
        ("A", 4, false) | ("G", 4, false) => (Lane::FloorTom, Normal),
        _ => return None,
    })
}

fn note_articulation(el: Node, base: Articulation, grace: bool, vel: u8) -> Articulation {
    if grace {
        return Articulation::Flam;
    }
    let ghost = child(el, "notehead").is_some_and(|h| h.attribute("parentheses") == Some("yes"));
    let accent = el.descendants().any(|d| d.has_tag_name("accent") || d.has_tag_name("strong-accent"));
    let open = el.descendants().any(|d| d.has_tag_name("open") || d.has_tag_name("open-string"))
        || (child_text(el, "notehead") == Some("circle-x"));
    if open {
        Articulation::Open
    } else if ghost {
        Articulation::Ghost
    } else if accent {
        Articulation::Accent
    } else {
        articulation_for(base, vel)
    }
}

/// Measure play order with simple repeats and 1st/2nd endings expanded.
fn expand_repeats(measures: &[Measure]) -> Vec<usize> {
    let mut order = Vec::new();
    let mut i = 0usize;
    let mut repeat_start = 0usize;
    let mut pass = 1u32;
    let mut jumped = false;
    while i < measures.len() && order.len() < MAX_EXPANDED_MEASURES {
        let m = &measures[i];
        if m.forward && !(jumped && i == repeat_start) {
            repeat_start = i;
            pass = 1;
        }
        jumped = false;
        if let Some(e) = &m.ending {
            if !e.is_empty() && !e.contains(&pass) {
                i += 1;
                continue;
            }
        }
        order.push(i);
        if let Some(times) = m.backward {
            if pass < times.max(1) {
                pass += 1;
                i = repeat_start;
                jumped = true;
                continue;
            }
            pass = 1;
            repeat_start = i + 1;
        }
        i += 1;
    }
    order
}

pub fn load_mxl(bytes: &[u8]) -> Result<Chart> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| anyhow!("File .mxl tidak valid: {e}"))?;
    let mut root_path: Option<String> = None;
    if let Ok(mut f) = zip.by_name("META-INF/container.xml") {
        let mut s = String::new();
        f.read_to_string(&mut s)?;
        let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
        if let Ok(doc) = Document::parse_with_options(&s, opts) {
            root_path = doc.descendants().find(|n| n.has_tag_name("rootfile")).and_then(|n| n.attribute("full-path")).map(String::from);
        }
    }
    let path = match root_path {
        Some(p) => p,
        None => zip
            .file_names()
            .find(|n| !n.starts_with("META-INF") && (n.ends_with(".xml") || n.ends_with(".musicxml")))
            .map(String::from)
            .context("File .mxl tidak berisi score MusicXML.")?,
    };
    let mut s = String::new();
    zip.by_name(&path).with_context(|| format!("File {path} tidak ada di dalam .mxl"))?.read_to_string(&mut s)?;
    load_musicxml_str(&s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Articulation, Lane};

    const PART_LIST: &str = r#"<part-list><score-part id="P1"><part-name>Drumset</part-name>
      <score-instrument id="P1-I36"><instrument-name>Bass Drum 1</instrument-name></score-instrument>
      <score-instrument id="P1-I39"><instrument-name>Acoustic Snare</instrument-name></score-instrument>
      <score-instrument id="P1-I43"><instrument-name>Closed Hi-Hat</instrument-name></score-instrument>
      <midi-instrument id="P1-I36"><midi-unpitched>37</midi-unpitched></midi-instrument>
      <midi-instrument id="P1-I39"><midi-unpitched>39</midi-unpitched></midi-instrument>
      <midi-instrument id="P1-I43"><midi-unpitched>43</midi-unpitched></midi-instrument>
    </score-part></part-list>"#;

    fn score(measures: &str) -> String {
        format!(r#"<?xml version="1.0"?><score-partwise version="4.0"><work><work-title>Test</work-title></work>{PART_LIST}<part id="P1">{measures}</part></score-partwise>"#)
    }

    fn attrs(div: u32, beats: u32, bt: u32) -> String {
        format!("<attributes><divisions>{div}</divisions><time><beats>{beats}</beats><beat-type>{bt}</beat-type></time><clef><sign>percussion</sign></clef></attributes>")
    }

    /// A note using an instrument id.
    fn n(inst: &str, dur: u32, chord: bool, extra: &str) -> String {
        format!(
            "<note>{}<unpitched><display-step>C</display-step><display-octave>5</display-octave></unpitched><duration>{dur}</duration><instrument id=\"{inst}\"/>{extra}</note>",
            if chord { "<chord/>" } else { "" }
        )
    }
    /// A note with only a staff position (no instrument).
    fn pos(step: &str, oct: u8, dur: u32, chord: bool, extra: &str) -> String {
        format!(
            "<note>{}<unpitched><display-step>{step}</display-step><display-octave>{oct}</display-octave></unpitched><duration>{dur}</duration>{extra}</note>",
            if chord { "<chord/>" } else { "" }
        )
    }
    fn rest(dur: u32) -> String {
        format!("<note><rest/><duration>{dur}</duration></note>")
    }

    fn beats(c: &Chart, lane: Lane) -> Vec<f64> {
        c.notes.iter().filter(|n| n.lane == lane).map(|n| n.beat).collect()
    }

    #[test]
    fn musicxml_basic() {
        // divisions 2 → eighth = 1. HH eighths, kick on 1 & 3, snare on 2 & 4.
        let mut m = attrs(2, 4, 4);
        for i in 0..8 {
            m += &n("P1-I43", 1, false, "");
            if i % 4 == 0 {
                m += &n("P1-I36", 1, true, "");
            }
            if i % 4 == 2 {
                m += &n("P1-I39", 1, true, "");
            }
        }
        let c = load_musicxml_str(&score(&format!("<measure number=\"1\">{m}</measure>"))).unwrap();
        assert_eq!(c.title, "Test");
        assert_eq!(beats(&c, Lane::HiHat), vec![0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5]);
        assert_eq!(beats(&c, Lane::Kick), vec![0.0, 2.0]);
        assert_eq!(beats(&c, Lane::Snare), vec![1.0, 3.0]);
        assert_eq!(c.length_beats, 4.0);
    }

    #[test]
    fn musicxml_instrument_midi_unpitched() {
        let m = format!("{}{}", attrs(1, 4, 4), n("P1-I36", 4, false, ""));
        let c = load_musicxml_str(&score(&format!("<measure>{m}</measure>"))).unwrap();
        assert_eq!(c.notes[0].lane, Lane::Kick);
    }

    #[test]
    fn musicxml_backup_voices() {
        // voice 1: hh quarters; backup 4; voice 2: kick half, snare half
        let mut m = attrs(1, 4, 4);
        for _ in 0..4 {
            m += &n("P1-I43", 1, false, "<voice>1</voice>");
        }
        m += "<backup><duration>4</duration></backup>";
        m += &n("P1-I36", 2, false, "<voice>2</voice>");
        m += &n("P1-I39", 2, false, "<voice>2</voice>");
        let c = load_musicxml_str(&score(&format!("<measure>{m}</measure>"))).unwrap();
        assert_eq!(beats(&c, Lane::Kick), vec![0.0]);
        assert_eq!(beats(&c, Lane::Snare), vec![2.0]);
        assert_eq!(beats(&c, Lane::HiHat).len(), 4);
    }

    #[test]
    fn musicxml_tie_not_restruck() {
        let m = format!(
            "{}{}{}{}",
            attrs(1, 4, 4),
            n("P1-I39", 2, false, "<tie type=\"start\"/>"),
            n("P1-I39", 1, false, "<tie type=\"stop\"/>"),
            n("P1-I39", 1, false, "")
        );
        let c = load_musicxml_str(&score(&format!("<measure>{m}</measure>"))).unwrap();
        assert_eq!(beats(&c, Lane::Snare), vec![0.0, 3.0]);
    }

    #[test]
    fn musicxml_repeat_volta() {
        // A |: B [1 C :| [2 D ]   — each measure one kick whole note, marked by step via rests
        let kick = |_label: &str| n("P1-I36", 4, false, "");
        let a = format!("<measure number=\"1\">{}{}</measure>", attrs(1, 4, 4), kick("A"));
        let b = format!("<measure number=\"2\"><barline location=\"left\"><repeat direction=\"forward\"/></barline>{}</measure>", n("P1-I39", 4, false, ""));
        let cc = format!(
            "<measure number=\"3\"><barline location=\"left\"><ending number=\"1\" type=\"start\"/></barline>{}<barline location=\"right\"><ending number=\"1\" type=\"stop\"/><repeat direction=\"backward\"/></barline></measure>",
            n("P1-I43", 4, false, "")
        );
        let d = format!(
            "<measure number=\"4\"><barline location=\"left\"><ending number=\"2\" type=\"start\"/></barline>{}<barline location=\"right\"><ending number=\"2\" type=\"discontinue\"/></barline></measure>",
            kick("D")
        );
        let c = load_musicxml_str(&score(&format!("{a}{b}{cc}{d}"))).unwrap();
        // expanded order: A(kick) B(snare) C(hh) B(snare) D(kick)
        assert_eq!(beats(&c, Lane::Kick), vec![0.0, 16.0]);
        assert_eq!(beats(&c, Lane::Snare), vec![4.0, 12.0]);
        assert_eq!(beats(&c, Lane::HiHat), vec![8.0]);
        assert_eq!(c.length_beats, 20.0);
    }

    #[test]
    fn musicxml_staff_position_fallback() {
        let x = "<notehead>x</notehead>";
        let m = format!(
            "{}{}{}{}{}",
            attrs(1, 4, 4),
            pos("F", 4, 1, false, ""),
            pos("C", 5, 1, false, ""),
            pos("G", 5, 1, false, x),
            pos("A", 5, 1, false, x)
        );
        let xml = format!(r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure>{m}</measure></part></score-partwise>"#);
        let c = load_musicxml_str(&xml).unwrap();
        let lanes: Vec<Lane> = c.notes.iter().map(|n| n.lane).collect();
        assert_eq!(lanes, vec![Lane::Kick, Lane::Snare, Lane::HiHat, Lane::Crash]);
    }

    #[test]
    fn musicxml_articulations() {
        let m = format!(
            "{}{}{}{}{}",
            attrs(1, 4, 4),
            n("P1-I39", 1, false, "<notations><articulations><accent/></articulations></notations>"),
            n("P1-I39", 1, false, "<notehead parentheses=\"yes\">normal</notehead>"),
            n("P1-I43", 1, false, "<notations><technical><open/></technical></notations>"),
            n("P1-I39", 1, false, "")
        );
        let c = load_musicxml_str(&score(&format!("<measure>{m}</measure>"))).unwrap();
        let arts: Vec<Articulation> = c.notes.iter().map(|n| n.art).collect();
        assert_eq!(arts, vec![Articulation::Accent, Articulation::Ghost, Articulation::Open, Articulation::Normal]);
    }

    #[test]
    fn musicxml_grace_is_flam() {
        let m = format!(
            "{}<note><grace/><unpitched><display-step>C</display-step><display-octave>5</display-octave></unpitched><instrument id=\"P1-I39\"/></note>{}{}",
            attrs(1, 4, 4),
            n("P1-I39", 1, false, ""),
            rest(3)
        );
        let c = load_musicxml_str(&score(&format!("<measure>{m}</measure>"))).unwrap();
        assert_eq!(c.notes.len(), 2);
        assert!(c.notes.iter().any(|n| n.art == Articulation::Flam && n.beat == 0.0));
    }

    #[test]
    fn musicxml_tempo_sound() {
        let m1 = format!(
            "<measure>{}<direction><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>90</per-minute></metronome></direction-type><sound tempo=\"90\"/></direction>{}</measure>",
            attrs(1, 4, 4),
            n("P1-I36", 4, false, "")
        );
        let m2 = format!("<measure><sound tempo=\"140\"/>{}</measure>", n("P1-I36", 4, false, ""));
        let c = load_musicxml_str(&score(&format!("{m1}{m2}"))).unwrap();
        assert!((c.tempo.bpm_at(0.0) - 90.0).abs() < 1e-9);
        assert!((c.tempo.bpm_at(5.0) - 140.0).abs() < 1e-9);
    }

    #[test]
    fn musicxml_pickup_measure() {
        let m0 = format!("<measure number=\"0\" implicit=\"yes\">{}{}</measure>", attrs(1, 4, 4), n("P1-I39", 1, false, ""));
        let m1 = format!("<measure number=\"1\">{}</measure>", n("P1-I36", 4, false, ""));
        let c = load_musicxml_str(&score(&format!("{m0}{m1}"))).unwrap();
        assert_eq!(beats(&c, Lane::Kick), vec![1.0]);
        let bars = c.bars();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].start_beat, 1.0);
        assert_eq!(c.length_beats, 5.0);
    }

    #[test]
    fn musicxml_dacapo_warns() {
        let m = format!("<measure>{}{}<sound dacapo=\"yes\"/></measure>", attrs(1, 4, 4), n("P1-I36", 4, false, ""));
        let c = load_musicxml_str(&score(&m)).unwrap();
        assert!(!c.warnings.is_empty());
    }

    #[test]
    fn musicxml_with_doctype_loads() {
        // Real exports (MuseScore, Finale, Sibelius) start with a DOCTYPE declaration.
        let body = score(&format!("<measure>{}{}</measure>", attrs(1, 4, 4), n("P1-I36", 4, false, "")));
        let xml = body.replacen(
            "<score-partwise",
            "<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 4.0 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">\n<score-partwise",
            1,
        );
        let c = load_musicxml_str(&xml).unwrap();
        assert_eq!(c.notes.len(), 1);
    }

    #[test]
    fn musicxml_garbage_is_err() {
        assert!(load_musicxml_str("not xml <<<").is_err());
        assert!(load_musicxml_str("<score-partwise><part-list/></score-partwise>").is_err());
        assert!(load_musicxml_str("<score-timewise/>").is_err());
    }

    #[test]
    fn mxl_zip_roundtrip() {
        use std::io::Write;
        let xml = score(&format!("<measure>{}{}</measure>", attrs(1, 4, 4), n("P1-I36", 4, false, "")));
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let opt = zip::write::SimpleFileOptions::default();
            z.start_file("META-INF/container.xml", opt).unwrap();
            z.write_all(br#"<container><rootfiles><rootfile full-path="score/drums.musicxml"/></rootfiles></container>"#).unwrap();
            z.start_file("score/drums.musicxml", opt).unwrap();
            z.write_all(xml.as_bytes()).unwrap();
            z.finish().unwrap();
        }
        let c = load_mxl(buf.get_ref()).unwrap();
        assert_eq!(c.notes.len(), 1);
        assert!(load_mxl(b"PK garbage").is_err());
    }
}
