#!/bin/sh
# Pasang preset REAPER "DrumVis - Roland V-Drums (back number)" (JSFX + FX chain) ke ~/.config/REAPER.
# Tidak menyentuh project .RPP mana pun. Pakai --uninstall untuk menghapusnya lagi.
set -eu
SRC="$(cd "$(dirname "$0")/../reaper" && pwd)"
RES="${REAPER_RESOURCE_PATH:-$HOME/.config/REAPER}"
JSFX="DrumVis_VDrums_Voicing.jsfx"
CHAIN="DrumVis - Roland V-Drums (back number).RfxChain"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$RES/Effects/$JSFX" "$RES/FXChains/$CHAIN"
    echo "Preset dihapus dari $RES"
    exit 0
fi
mkdir -p "$RES/Effects" "$RES/FXChains"
cp "$SRC/$JSFX" "$RES/Effects/$JSFX"
cp "$SRC/$CHAIN" "$RES/FXChains/$CHAIN"
echo "Terpasang di $RES:"
echo "  Effects/$JSFX"
echo "  FXChains/$CHAIN"
echo "Di REAPER: klik FX di track Master -> menu 'Add' / FX Chains -> pilih preset ini."
