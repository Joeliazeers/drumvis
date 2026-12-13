# Preset REAPER: "Roland V-Drums (back number)"

Preset **tambahan** untuk suara drum di REAPER (DrumGizmo/DRSKit). Setup lama tidak diubah:
`Main.RPP`, chain NUX, dan DrumGizmo tetap seperti semula. Preset ini hanya satu FX chain
yang bisa Anda pasang atau lepas di track **Master**.

Referensi suara: video *back number – 君の恋人になったら* (cover drum SMA, kit elektronik Roland V-Drums).

## Pasang

```bash
scripts/install-reaper-preset.sh              # salin ke ~/.config/REAPER (Effects + FXChains)
scripts/install-reaper-preset.sh --uninstall  # hapus lagi
```

Di REAPER: track **Master** → tombol **FX** → klik kanan daftar FX → *Add FX chain* →
**DrumVis - Roland V-Drums (back number)**. Matikan dengan *bypass* atau hapus dari daftar FX Master.
Pasang di Master, bukan di track DrumGizmo (16 channel), karena mic-mic DrumGizmo baru
dijumlahkan di Master. (Master volume 0,89 di `Main.RPP` berlaku setelah FX, jadi puncak akhirnya ≈ −1,4 dBFS.)

## Isi (satu JSFX: `DrumVis_VDrums_Voicing.jsfx`)

Urutan: kompresor → EQ 5 band → limiter look-ahead.

| Bagian | Setelan | Alasan (hasil ukur dari video vs DRSKit) |
|---|---|---|
| Low shelf | +3 dB di 70 Hz | jaga dentuman kick |
| Peak | −5 dB @143 Hz, Q 1,3 | video 4–9 dB lebih tipis di 100–250 Hz |
| Peak | −2,5 dB @350 Hz, Q 0,5 | idem, 300–600 Hz |
| Peak | +7 dB @2,4 kHz, Q 0,8 | video 6–8 dB lebih "nendang" di 1,6–4 kHz |
| High shelf | −2,7 dB @14 kHz | video menurun di atas 16 kHz |
| Kompresor | 3:1, thr −18 dB, atk 5 ms, rel 120 ms, +3 dB | "glue" ringan |
| Limiter | −0,5 dBFS, look-ahead 1 ms | mix DRSKit tanpa limiter mencapai ≈ +6 dBFS (clip) |

Semua bisa diubah lewat slider; **Voicing EQ amount (%)** menggeser seluruh EQ sekaligus
(0 = netral, 115 = default, 150 = lebih ekstrem). Limiter menambah latensi `lookahead` ms
(default 1 ms; set 0 untuk nol). "Dynamics: Off" mematikan kompresor dan limiter.

## Seberapa mirip

Diukur lewat render offline REAPER (60 detik lagu yang sama, sampel DRSKit via `drumgizmo` CLI
dengan routing `Main.RPP`) dibanding komponen perkusif video: selisih rata-rata keseimbangan
nada per 1/3 oktaf (100 Hz–16 kHz) turun dari **4,7 dB menjadi 1,7 dB**. Sampel kit-nya tetap
DRSKit (akustik); yang berubah karakter nada dan dinamikanya, bukan bunyi sample Roland aslinya.
Tahap akhir tetap telinga Anda: kalau terlalu tipis/terang, turunkan *Voicing EQ amount*.

---

# DrumVis Volume (volume murni dari DrumVis)

Slider **Volume… → Suara drum (REAPER)** di DrumVis bisa mengecilkan suara REAPER **tanpa mengubah
fader REAPER** dan tanpa mengubah karakter bunyi (velocity tetap). Caranya: DrumVis mengirim MIDI CC7
(channel 16) sekitar 5×/detik selama sheet diputar, dan `DrumVis_Volume.jsfx` di REAPER
mengecilkan audio sesuai nilai itu.

**Reset otomatis:** kalau pesan berhenti 1,5 detik (DrumVis dijeda, ditutup, crash, atau sumber drum
diganti), gain kembali halus ke 100% dalam ±3 detik. Jadi main pad NUX secara live tidak tertinggal pelan.
Catatan: *selama* sheet diputar, volume ini mengecilkan semua suara drum REAPER, termasuk pad yang Anda
pukul bersamaan (keduanya keluar dari DrumGizmo yang sama).

## Pasang (sekali)

1. **Tutup REAPER** (skrip menolak jalan kalau REAPER masih terbuka).
2. `scripts/install-reaper-volume.sh`
   - menyalin JSFX ke `~/.config/REAPER/Effects/`
   - membuat backup sekali: `Main_backup_pre-drumvisvol.RPP`
   - menambah JSFX mode **Receive** di track DrumGizmo (tepat sebelum DrumGizmo) dan mode **Apply**
     sebagai FX pertama di **Master**. Tidak ada FX lain yang diubah.
3. Buka REAPER lagi (`drums`).
4. Di DrumVis: **Sumber: REAPER… → Volume murni (perlu JSFX DrumVis Volume di REAPER)**.

Lepas lagi: tutup REAPER → `scripts/install-reaper-volume.sh --uninstall`
(mengembalikan `Main.RPP` persis seperti sebelum dipasang).

Kurva: gain = volume². Slider 50% ≈ −12 dB, 25% ≈ −24 dB, 0 = senyap. Bisa diubah lewat slider
*Volume curve* di instance **Apply**.
