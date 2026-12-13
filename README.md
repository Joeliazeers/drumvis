# DrumVis

Aplikasi desktop (Rust) untuk latihan drum: membuka drum sheet **MIDI / MusicXML**,
menampilkannya sebagai lajur per bagian drum yang bergerak sinkron dengan lagu,
mendeteksi **BPM** lagu/backtrack, dan menyediakan **metronome** serta alat latihan.

## Fitur

- **Visualisasi**: satu lajur per drum (Crash, Ride, Hi-Hat, Tom 1/2, Snare, Floor Tom,
  Kick, HH Pedal; hanya yang dipakai sheet yang tampil). Playhead tetap, not bergerak
  kanan → kiri, garis birama/ketukan jelas. Setiap not berupa bulatan berwarna dengan
  **ikon drum** di dalamnya (juga di label lajur). Accent = besar, ghost = kecil & pudar
  (tanpa ikon), open hi-hat = cincin berongga, flam = titik kecil sebelum not.
- **Import sheet**: `.mid/.midi` (channel 10 / GM drum map, fallback otomatis) dan
  `.musicxml/.xml/.mxl` (voices, chord, tie, grace/flam, accent, ghost, repeat + volta 1/2).
- **Import lagu**: MP3, WAV, FLAC, OGG (+ AAC/M4A).
- **Deteksi BPM** + posisi beat pertama; tombol "Samakan dengan beat pertama lagu"
  untuk mengatur offset sheet ↔ lagu; peringatan bila BPM sheet ≠ BPM lagu (> 3%).
- **Metronome** (aksen di ketukan 1) mengikuti tempo sheet, BPM lagu, atau BPM manual.
- **Latihan**: tempo 50–100% tanpa mengubah nada, loop A–B per birama, count-in 1 birama,
  suara drum dari sheet, volume terpisah, offset ±10 ms / ±1 ketukan.
- Pengaturan per kombinasi sheet+lagu disimpan otomatis; menu file terakhir; drag & drop.

## Menjalankan

Kebutuhan (Ubuntu/Debian):

```bash
sudo apt install build-essential pkg-config libasound2-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # jika belum ada Rust
```

Lalu:

```bash
cargo run --release                                   # buka file lewat tombol / drag & drop
cargo run --release -- lagu.mp3 drum.mid              # atau langsung dari command line
```

Pasang sebagai aplikasi di menu (per-user, tanpa sudo):

```bash
scripts/install-desktop.sh             # build + pasang ke ~/.local/bin dan menu aplikasi
scripts/install-desktop.sh --desktop   # juga taruh launcher di ~/Desktop
scripts/install-desktop.sh --uninstall # hapus lagi
```

Jalankan ulang script setelah mengubah kode agar versi di menu ikut terbarui.

Contoh untuk dicoba:

```bash
cargo run --example make_demo                         # membuat demo/groove.mid + demo/backtrack.wav
cargo run --release -- demo/groove.mid demo/backtrack.wav
```

Di demo, klik **Samakan dengan beat pertama lagu** (backtrack mulai 0,5 s), lalu **Putar**.

## Shortcut

| Tombol | Fungsi |
|---|---|
| Spasi | Putar / jeda |
| Home | Ke awal (atau awal loop) |
| ← / → | Birama sebelum / berikut |
| `[` / `]` | Set awal / akhir loop di birama sekarang |
| L | Loop on/off |
| M / C / D | Metronome / count-in / suara drum |
| `,` / `.` | Tempo −5% / +5% |
| `-` / `=` | Zoom out / in (juga Ctrl+scroll) |
| Scroll (saat jeda) | Geser tampilan |

Timeline bawah: **klik** = lompat ke birama, **geser** = pilih bagian untuk loop.

## Struktur kode

```
src/model.rs            Lane, Note, TempoMap, TimeSig, Chart
src/import/             midi.rs, musicxml.rs (→ Chart)
src/audio/              decode (symphonia+rubato), stretch (WSOLA), synth, schedule, engine (cpal + Mixer)
src/analysis/bpm.rs     spectral flux → autokorelasi → BPM + fase beat
src/view/               theme, highway (canvas), transport (timeline)
src/app.rs              state, background jobs, layout, shortcut
src/settings.rs         settings.json di direktori config OS
```

Tes: `cargo test`.

## Kredit

Ikon drum (`assets/icons/*.svg`): [Qlementine Icons](https://github.com/oclero/qlementine-icons)
© 2023 Olivier Cléro, lisensi MIT — lihat `assets/icons/LICENSE-qlementine`.
Pemetaan: Kick→kick, Snare→snare, Hi-Hat & HH Pedal→hi-hat, Crash & Ride→cymbal, semua tom→tom.

## Batasan

- Sheet dari gambar/PDF tidak didukung (hanya MIDI/MusicXML).
- MusicXML: hanya `score-partwise`; D.S./D.C./Coda tidak diikuti (diputar lurus + peringatan).
- Deteksi BPM mengasumsikan tempo lagu konstan.

## Lisensi

Kode DrumVis dirilis di bawah lisensi MIT — lihat `LICENSE`.
