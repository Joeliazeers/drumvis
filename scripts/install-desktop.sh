#!/usr/bin/env bash
# Install DrumVis as a desktop app (Linux, per-user, no sudo).
#   scripts/install-desktop.sh            build + install to menu
#   scripts/install-desktop.sh --desktop  also put a launcher on ~/Desktop
#   scripts/install-desktop.sh --uninstall
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# rustup installs cargo here; non-login shells may not have it on PATH.
[[ -x "$HOME/.cargo/bin/cargo" ]] && export PATH="$HOME/.cargo/bin:$PATH"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
# Own data dir: ~/.local/share/icons is sometimes root-owned; Icon= accepts an absolute path.
ICON_DIR="$HOME/.local/share/drumvis"
DESKTOP_FILE="$APP_DIR/drumvis.desktop"
ICON_FILE="$ICON_DIR/drumvis.svg"

refresh() {
    command -v update-desktop-database >/dev/null && update-desktop-database "$APP_DIR" 2>/dev/null || true

}

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$BIN_DIR/drumvis" "$DESKTOP_FILE" "$ICON_FILE" "$HOME/Desktop/drumvis.desktop"
    refresh
    echo "DrumVis dihapus dari menu."
    exit 0
fi

echo "==> Build release"
(cd "$ROOT" && cargo build --release)

echo "==> Pasang binary ke $BIN_DIR"
install -Dm755 "$ROOT/target/release/drumvis" "$BIN_DIR/drumvis"

echo "==> Pasang ikon"
mkdir -p "$ICON_DIR"
# Qlementine "drumkit" glyph (MIT) in the app accent colour on a dark rounded tile.
GLYPH="$(sed -e 's/<svg[^>]*>//' -e 's#</svg>##' -e 's/fill="#000"/fill="#d3a04e"/g' "$ROOT/assets/icons/drumkit.svg")"
cat > "$ICON_FILE" <<EOF
<svg viewBox="0 0 64 64" xmlns="http://www.w3.org/2000/svg">
  <rect x="2" y="2" width="60" height="60" rx="14" fill="#1c2027"/>
  <g transform="translate(14 14) scale(1.5)">$GLYPH</g>
</svg>
EOF

echo "==> Buat entri menu"
mkdir -p "$APP_DIR"
cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=DrumVis
GenericName=Latihan Drum
Comment=Visualisasi drum sheet (MIDI/MusicXML) sinkron dengan lagu
Exec=$BIN_DIR/drumvis %F
Icon=$ICON_FILE
Terminal=false
Categories=AudioVideo;Audio;Music;
MimeType=audio/midi;audio/x-midi;application/vnd.recordare.musicxml+xml;application/vnd.recordare.musicxml;
Keywords=drum;drums;midi;musicxml;metronome;bpm;latihan;
StartupWMClass=drumvis
EOF
command -v desktop-file-validate >/dev/null && desktop-file-validate "$DESKTOP_FILE" || true

if [[ "${1:-}" == "--desktop" && -d "$HOME/Desktop" ]]; then
    cp "$DESKTOP_FILE" "$HOME/Desktop/drumvis.desktop"
    chmod +x "$HOME/Desktop/drumvis.desktop"
    command -v gio >/dev/null && gio set "$HOME/Desktop/drumvis.desktop" metadata::trusted true 2>/dev/null || true
    echo "==> Launcher ditaruh di ~/Desktop"
fi

refresh
echo "Selesai. Cari \"DrumVis\" di menu aplikasi (tombol Super)."
