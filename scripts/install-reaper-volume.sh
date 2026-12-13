#!/bin/sh
# Pasang "DrumVis Volume" ke proyek REAPER drum Anda (default: ~/Documents/REAPER Media/Main.RPP):
#   1. JSFX mode Receive di track DrumGizmo, sebelum DrumGizmo
#   2. JSFX mode Apply sebagai FX pertama di Master
# REAPER harus ditutup. Backup dibuat sekali: Main_backup_pre-drumvisvol.RPP
#   scripts/install-reaper-volume.sh              pasang
#   scripts/install-reaper-volume.sh --uninstall  lepas lagi (JSFX file tetap ada)
set -eu
SRC="${DRUMVIS_REAPER_DIR:-$(cd "$(dirname "$0")/../reaper" && pwd)}"
RES="${REAPER_RESOURCE_PATH:-$HOME/.config/REAPER}"
RPP="${RPP:-$HOME/Documents/REAPER Media/Main.RPP}"

if pgrep -x reaper >/dev/null 2>&1; then
    echo "REAPER masih berjalan. Tutup dulu, lalu jalankan lagi." >&2
    exit 1
fi
[ -f "$RPP" ] || { echo "Tidak ada $RPP" >&2; exit 1; }
mkdir -p "$RES/Effects"
cp "$SRC/DrumVis_Volume.jsfx" "$RES/Effects/DrumVis_Volume.jsfx"
BACKUP="$(dirname "$RPP")/$(basename "$RPP" .RPP)_backup_pre-drumvisvol.RPP"
[ -f "$BACKUP" ] || cp "$RPP" "$BACKUP"

python3 - "$RPP" "${1:-}" <<'PY'
import re, sys
path, mode = sys.argv[1], sys.argv[2]
raw = open(path, encoding="utf-8", newline="").read()
NL = "\r\n" if "\r\n" in raw else "\n"   # REAPER writes CRLF; keep it
t = raw.replace("\r\n", "\n")
RX_ID = "{D7A1E5B2-6C3F-4A8D-9E10-5B2C7F4A9D01}"   # receiver FXID (marker)
AP_ID = "{D7A1E5B2-6C3F-4A8D-9E10-5B2C7F4A9D02}"   # apply FXID (marker)
DASH = " -" * 62

def block(ind, mode_val, fxid):
    i = " " * ind
    return (f"{i}BYPASS 0 0 0\n{i}<JS DrumVis_Volume.jsfx \"\"\n{i}  {mode_val} 2{DASH}\n{i}>\n"
            f"{i}FLOATPOS 0 0 0 0\n{i}FXID {fxid}\n{i}WAK 0 0\n")

def remove(t, fxid):
    # Exactly one FX block: BYPASS / <JS DrumVis_Volume ...> (params line, ">") / optional REAPER extras / FXID <fxid> / WAK.
    pat = re.compile(
        r"[ \t]*BYPASS [^\n]*\n[ \t]*<JS DrumVis_Volume\.jsfx[^\n]*\n[^\n<>]*\n[ \t]*>\n"
        r"(?:[ \t]*(?:MULTIFXLINK|FLOATPOS|PRESETNAME|PARALLEL)[^\n]*\n)*"
        r"[ \t]*FXID " + re.escape(fxid) + r"\n[ \t]*WAK [^\n]*\n")
    return pat.sub("", t)

if mode == "--uninstall":
    t = remove(remove(t, RX_ID), AP_ID)
    t = re.sub(r"  <MASTERFXLIST\n(?:    (?:WNDRECT|SHOW|LASTSEL|DOCKED)[^\n]*\n)*  >\n", "", t)  # master list left empty
    open(path, "w", encoding="utf-8", newline=NL).write(t)
    print("DrumVis Volume dilepas dari", path)
    sys.exit(0)

changed = False
if RX_ID not in t:
    m = re.search(r"\n([ \t]*)BYPASS [^\n]*\n[ \t]*<LV2 \"LV2i: DrumGizmo", t)
    if not m:
        sys.exit("Tidak menemukan DrumGizmo di proyek; tidak ada yang diubah.")
    ind = len(m.group(1))
    t = t[:m.start() + 1] + block(ind, 0, RX_ID) + t[m.start() + 1:]
    changed = True
if AP_ID not in t:
    m = re.search(r"  <MASTERFXLIST\n(?:    (?:WNDRECT|SHOW|LASTSEL|DOCKED)[^\n]*\n)*", t)
    if m:
        t = t[:m.end()] + block(4, 1, AP_ID) + t[m.end():]
    else:
        i = t.index("\n  <TRACK") + 1
        t = t[:i] + "  <MASTERFXLIST\n    SHOW 0\n    LASTSEL 0\n    DOCKED 0\n" + block(4, 1, AP_ID) + "  >\n" + t[i:]
    t = re.sub(r"\n  MASTER_FX 0\n", "\n  MASTER_FX 1\n", t)
    changed = True
open(path, "w", encoding="utf-8", newline=NL).write(t)
print("DrumVis Volume terpasang di", path if changed else path + " (sudah ada, tidak berubah)")
PY
echo "Backup: $BACKUP"
