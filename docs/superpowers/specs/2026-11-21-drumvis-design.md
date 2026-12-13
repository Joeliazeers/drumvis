# DrumVis — Design

Tanggal: 2026-11-21

## Intent

Aplikasi desktop (Rust) untuk latihan drum pribadi. Pengguna membuka drum sheet
(MIDI atau MusicXML) dan/atau lagu/backtrack, lalu aplikasi menampilkan apa yang
harus dipukul, kapan, dan di drum mana, sinkron dengan lagu. Tujuannya: bisa
langsung "membaca" bagian drum sebuah lagu tanpa harus lancar membaca notasi, dan
melatihnya pelan-pelan sampai tempo asli.

Pengguna: satu orang (pemilik), latihan sendiri, drum akustik.

## Goals

1. Import drum sheet **MIDI** (`.mid/.midi`) dan **MusicXML** (`.musicxml`, `.xml`, `.mxl`).
2. Visualisasi yang tenang dan mudah dibaca: lajur horizontal per bagian drum,
   playhead tetap, not bergerak kanan → kiri, garis birama & ketukan jelas.
3. Import lagu/backtrack (MP3, WAV, FLAC, OGG) dan putar sinkron dengan sheet.
4. Deteksi BPM (+ posisi beat pertama) dari lagu yang diimport.
5. Metronome (aksen di ketukan pertama birama), mengikuti tempo sheet, atau BPM
   hasil deteksi, atau BPM manual.
6. Fitur latihan: tempo 50–100% tanpa mengubah pitch, loop A–B, count-in, offset
   sinkronisasi sheet ↔ lagu, volume terpisah (backtrack / metronome / suara drum
   dari sheet), seek per birama.
7. Bisa dipakai dengan sheet saja (dengar suara drum sintetis + metronome), lagu
   saja (metronome dari BPM deteksi), atau keduanya.
8. Pengaturan per lagu (offset, loop, tempo, volume) tersimpan otomatis; daftar
   file terakhir.

## Non-goals

- Membaca sheet dari gambar/PDF (OMR).
- Input drum elektrik / MIDI-in / penilaian pukulan (sudah diputuskan: dilewati).
- Mengedit sheet, merekam, export audio, pemisahan stem.
- Render notasi balok (staff).
- Login / akun / cloud.

## Anti-goals (gagal walau "jalan")

- Visual ramai/norak (glow berlebihan, partikel, warna neon).
- Sheet dan suara tidak sinkron atau "drift" seiring waktu.
- UI tersendat saat memutar (target 60 fps; decode/analisis tidak di thread UI).

## Constraints

- Rust stable. Platform utama Linux (mesin pengguna), kode tetap cross-platform.
- Rust belum terpasang: perlu `rustup`; di Linux `cpal` butuh header ALSA
  (`libasound2-dev` / `alsa-lib-devel`).
- Satu binary, tanpa aset eksternal wajib (suara klik & drum disintesis).

## Approaches

| | Pendekatan | Trade-off |
|-|-|-|
| **A (dipilih)** | **egui/eframe** + `cpal` + `symphonia` + parser sendiri di atas `midly`/`roxmltree` | Immediate-mode cocok untuk canvas animasi 60 fps; satu binary; semua Rust. Tampilan widget standar egui agak "polos" — diatasi dengan tema custom. |
| B | iced | Lebih terstruktur (Elm), tapi canvas animasi kustom lebih repot, lebih banyak boilerplate, tidak ada keuntungan nyata di sini. |
| C | Tauri + frontend web | Visual fleksibel, tapi sebagian besar kode jadi JS/HTML dan lebih berat — bertentangan dengan permintaan "aplikasi Rust". |

Pengguna menyerahkan "how" ke saya; A dipilih karena paling langsung untuk
visualisasi real-time kustom dengan audio sample-accurate.

## Arsitektur

```
src/
  main.rs            eframe bootstrap
  app.rs             state UI, layout, shortcut
  model.rs           Chart, Note, Lane, TempoMap, TimeSig
  import/
    midi.rs          MIDI → Chart
    musicxml.rs      MusicXML/.mxl → Chart
  audio/
    engine.rs        cpal stream, mixer, perintah UI→audio, posisi atomik
    decode.rs        symphonia decode + resample ke sample rate device
    stretch.rs       WSOLA time-stretch (offline)
    synth.rs         klik metronome + suara drum sintetis
  analysis/
    bpm.rs           onset envelope, tempo, fase beat
  view/
    highway.rs       gambar lajur, not, grid, playhead
    transport.rs     kontrol bawah
    theme.rs         warna & style
  settings.rs        persist per-lagu + recent files (serde_json, dir config OS)
```

### Model

- `Lane` (urutan atas → bawah, mirip posisi di staff drum): Crash, Ride, HiHat,
  Tom1 (high), Tom2 (mid), Snare, FloorTom, Kick, HiHatPedal. Splash/China →
  Crash; Ride bell → Ride; side stick/rim → Snare. Hanya lajur yang dipakai sheet
  yang ditampilkan.
- `Note { tick/beat: f64, time_s: f64, lane, velocity: u8, articulation }` dengan
  articulation: Normal, Accent, Ghost, Open (hi-hat), Flam/Grace.
- `TempoMap`: daftar perubahan tempo (beat → BPM) + konversi beat ↔ detik.
- `TimeSig` per birama → posisi garis birama & ketukan.

### Import

- **MIDI**: format 0/1, semua track. Ambil not di channel 10 (index 9); jika tidak
  ada, ambil not 35–81 dari track dengan not terbanyak di range itu. Mapping
  General MIDI percussion → Lane (35/36 Kick, 38/40/37 Snare, 42 HiHat closed,
  46 HiHat open, 44 HiHatPedal, 48/50 Tom1, 45/47 Tom2, 41/43 FloorTom,
  49/57/52/55 Crash, 51/59/53 Ride). Tempo & time signature dari meta event.
  Velocity < 45 → Ghost, > 110 → Accent.
- **MusicXML**: score-partwise (timewise tidak didukung); `.mxl` dibuka via zip
  (`META-INF/container.xml`). Pilih part yang berisi `<unpitched>`; jika lebih dari
  satu, pengguna memilih. Lane ditentukan dari `<instrument id>` →
  `<midi-unpitched>` (GM, 1-based) bila ada; fallback posisi staff
  (`display-step/octave` + notehead `x`). Tangani `divisions`, `<chord>`,
  `<backup>/<forward>`, multi-voice, `<tie>` (not lanjutan tidak dipukul ulang),
  `<grace>` → Flam, `<accent>`, notehead paren → Ghost, open hi-hat (`<open>` /
  `circle-x`). Tempo dari `<sound tempo>` atau `<metronome>`; default 120.
  Repeat sederhana (`<repeat>` forward/backward, termasuk volta 1/2) di-expand;
  D.S./D.C./Coda tidak didukung (diputar linear, dengan peringatan).
- File rusak / tidak ada not drum → pesan error yang jelas, state sebelumnya tetap.

### Audio

- `cpal` output stereo f32 di sample rate default device. Thread audio memiliki
  state mixer; UI mengirim perintah lewat ring buffer lock-free (`rtrb`):
  Play/Pause/Seek/SetSpeed/SetLoop/SetVolume/SetOffset/LoadBuffer.
- **Jam utama = posisi sampel di audio thread** dalam "waktu lagu" (detik lagu
  asli). UI membaca posisi dari `AtomicU64` + timestamp, lalu interpolasi untuk
  render mulus. Tidak ada jam terpisah → tidak drift.
- Backtrack: di-decode penuh ke memori (symphonia) di background thread,
  di-resample ke rate device (`rubato`).
- Tempo latihan (speed s ∈ [0.5, 1.0], step 5%): buffer lagu di-stretch offline
  dengan WSOLA di background thread saat speed berubah, lalu di-swap; selama
  render, audio lama tetap jalan. Waktu lagu maju s × waktu nyata.
- Metronome & suara drum sheet dijadwalkan sample-accurate di audio thread dari
  tempo map (bukan dari UI). Suara: klik sine-burst (aksen nada lebih tinggi);
  drum sintetis sederhana (kick: sine sweep, snare: noise + tone, hat: noise
  high-pass dengan decay pendek/panjang untuk closed/open, tom: sine sweep beda
  pitch, cymbal: noise panjang).
- Sumber tempo metronome (prioritas): sheet → BPM deteksi + fase beat → manual.
- Count-in: 1 birama klik sebelum mulai (saat Play dari berhenti).
- Loop A–B: diset di batas birama (klik di timeline atau `[` `]`); saat mencapai
  B lompat ke A tanpa count-in.

### Deteksi BPM

Background thread setelah lagu di-decode:
1. Downmix mono, resample ke ~22 kHz.
2. STFT (window 2048, hop 512), spectral flux dengan kompresi log,
   half-wave rectify, kurangi rata-rata lokal → onset envelope.
3. Autokorelasi envelope di rentang 60–200 BPM, dibobot prior log-Gaussian
   di sekitar 120 BPM; interpolasi parabolik pada puncak → BPM (1 desimal).
4. Fase: korelasi envelope dengan pulse train pada BPM itu → waktu beat pertama.
5. Confidence = rasio puncak vs rata-rata; tampilkan juga kandidat ×2 / ÷2 sebagai
   tombol cepat (kesalahan oktaf tempo umum terjadi).
Hasil: `BpmResult { bpm, first_beat_s, confidence, alternatives }`.

### Sinkronisasi sheet ↔ lagu

- `offset_ms`: waktu lagu saat beat 0 sheet. Default 0.
- Tombol "Samakan dengan beat pertama lagu" → offset = `first_beat_s`.
- Nudge ±10 ms / ±1 beat, dan kolom angka langsung.
- Jika BPM awal sheet beda > 3% dari BPM deteksi → banner peringatan kecil.

### Visualisasi

```
 ┌ DrumVis ─ song.mp3 · groove.mid ──────────── 120 BPM · 4/4 · Bar 5:2 ┐
 │        │                                                               │
 │ Crash  │ ○                                                             │
 │ HiHat  │●  ●  ●  ●  ●  ●  ●  ●                                         │
 │ Snare  │   ●     ●     ●     ●                                         │
 │ Kick   │●     ●  ●  ●     ●                                            │
 │        │← playhead (≈ 20% dari kiri)                                   │
 │ ▏bar 5             ▏bar 6                                             │
 ├───────────────────────────────────────────────────────────────────────┤
 │ ▶ ■  [====|=========A======B=====]  Speed 80%  Loop  Count-in  Metro  │
 │ Vol: Lagu ▮▮▮▯ Metro ▮▮▯▯ Drum ▮▯▯▯   Offset +120 ms  BPM det. 119.8  │
 └───────────────────────────────────────────────────────────────────────┘
```

- Tema gelap, latar abu kebiruan, lajur selang-seling sedikit beda kecerahan.
- Satu warna kalem per lajur (palet desaturasi, kontras cukup); label lajur kiri.
- Not: lingkaran; Accent = lebih besar/tebal; Ghost = kecil & transparan;
  Open hi-hat = lingkaran berongga; cymbal = bentuk berlian; Flam = titik kecil
  sebelum not.
- Garis birama tegas + nomor birama; garis ketukan tipis; subdivisi sangat tipis.
- Not yang sedang dilewati playhead "berkedip" lembut sebentar (fade 120 ms) —
  satu-satunya animasi.
- Area di kiri playhead (yang sudah lewat) diredupkan.
- Zoom: jumlah birama terlihat (1–8), `+`/`-` atau Ctrl+scroll.
- Timeline bawah: seek per birama, menandai loop A–B.

### Shortcut

Space play/pause · Home ke awal · ←/→ birama sebelum/berikut · `[` `]` set A/B ·
L toggle loop · M metronome · C count-in · `-`/`=` zoom · `,`/`.` speed −/+ 5%.

### Persistensi

`settings.json` di direktori config OS (`directories`): recent files, volume
global, dan per-lagu (key = path sheet + path audio): offset, speed, loop,
volume, zoom.

## Testing

- Parser: fixture MIDI dibuat di test (via `midly` writer) & file MusicXML kecil
  (chord, backup, tie, repeat+volta, grace, .mxl).
- TempoMap: konversi beat↔detik dengan perubahan tempo.
- BPM: sinyal klik sintetis (90/120/174 BPM, dengan noise) → error < 1 BPM; fase
  < 20 ms.
- WSOLA: panjang output ≈ input / s; tidak NaN; energi terjaga.
- Scheduler: event metronome jatuh di sampel yang benar, termasuk saat loop.
- UI diuji manual dengan menjalankan aplikasi.

## Diserahkan ke builder

Detail warna persis, ukuran font, algoritma WSOLA spesifik (window/overlap),
format persis settings.json, struktur pesan error.

## Keputusan yang saya ambil (bisa dikoreksi)

- egui/eframe sebagai GUI; suara klik & drum disintesis (tanpa file sampel).
- Hi-hat open/closed satu lajur (open = lingkaran berongga); pedal hi-hat lajur
  sendiri di paling bawah.
- Hanya lajur yang dipakai yang ditampilkan.
- Repeat & volta di-expand; D.S./D.C./Coda tidak.
- Speed minimum 50%, tidak ada >100%.
- Count-in hanya saat mulai play, bukan tiap putaran loop.
