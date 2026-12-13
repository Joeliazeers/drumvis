# "Suara drum" via REAPER/DrumGizmo — design + plan (approved 2026-11-22)

## Intent
The user's DrumVis "Suara drum" (sheet playback) should sound like their REAPER setup:
NUX DM-210 → REAPER (JACK via `pw-jack`) → JSFX (crosstalk, velocity curve, choke) →
DrumGizmo DRSKit (`Midimap_basic.xml`, GM notes) → 16-channel mixer. Launcher: `~/.local/bin/drums`.

## Decided (user)
- "Suara drum" gets a source: **Bawaan** (built-in synth) or **REAPER (DrumGizmo)**.
- REAPER mode sends the sheet's notes as MIDI to REAPER; nothing in the REAPER project changes.
- "Buka REAPER Drums" button runs the existing launcher when REAPER is not running.
- Latency-compensation slider (ms).

## My calls
- MIDI out via `midir` ALSA virtual port "DrumVis"; PipeWire's Midi-Bridge exposes it; DrumVis links it to a
  free `REAPER:MIDI Input N` port with `pw-link` (track input is "all MIDI inputs"). Retried every 2 s.
- GM notes: Kick 36, Snare 38, HH closed 42, HH open 46, HH pedal 44, Crash 49, Ride 51, Tom1 48, Tom2 45,
  Floor 41 (matches the active midimap). Velocity = chart velocity. Note-off sent right after note-on.
- A dedicated MIDI thread polls the engine clock every 1 ms and sends notes whose song time ≤
  position + latency × speed. Seeks/loops reset the window (no burst of skipped notes).
- While REAPER mode is active **and linked**, the built-in drum synth is muted; otherwise it plays (fallback).
- Global settings (not per song): `drum_source`, `midi_latency_ms` (default 0, range −50…200), `reaper_launcher`.
- Metronome stays built-in.

## Non-goals
Loading DRSKit samples directly; editing REAPER project/JSFX/midimap; MIDI input from the NUX.

## Plan (TDD per step)
1. `audio/midi_out.rs` pure logic: `gm_note(Lane, open) -> u8`; `SendWindow::advance(pos, lead, playing) -> Option<(f64, f64)>`
   (handles seek/loop reset); `pick_link(outputs, inputs, links) -> Option<(String, String)>` parsing `pw-link` text.
2. `EngineClock` (Send + Sync handle on the engine's published position) used by `Engine::position()` and the MIDI thread.
3. `MidiOut` runtime: virtual port, thread, shared config (chart, offset, latency, enabled), link retry, status.
4. Settings fields + UI ("Suara drum…" menu: source, status, launch button, latency) + mixer mute logic.
5. Verify: tests, clippy, launch REAPER via the user's launcher, confirm `pw-link` connection, report; user confirms by ear.
