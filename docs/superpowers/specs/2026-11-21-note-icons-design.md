# Note icons — short design (approved 2026-11-21)

**Intent:** make each note show which drum to hit, with a uniform open-source icon set.

**Decided by user:** circles stay; an icon sits inside each circle; icons come from
**Qlementine Icons** (MIT, github.com/oclero/qlementine-icons, 24 px "instrument" set);
user previewed the links before applying.

**Mapping:** Kick→`kick`, Snare→`snare`, Hi-Hat & HH Pedal→`hi-hat`, Crash & Ride→`cymbal`,
Tom 1 / Tom 2 / Floor Tom→`tom`. (Qlementine `pedal` is a guitar stompbox — not used.)

**My calls:** SVGs embedded in the binary (`assets/icons/`), rasterised once with resvg to white
textures and tinted at draw time; icon = dark glyph on the lane-coloured circle (lane colour on
hollow open-hi-hat ring); crash/ride become circles (no more diamonds); max note radius 11→13 px;
icon hidden when radius < 8 px (far zoom, ghost notes); same icon in the lane label column;
MIT notice shipped in `assets/icons/LICENSE-qlementine` and credited in README.

**Approaches considered:** vector-drawn icons in code (rejected by user), Qlementine (chosen),
behringer-icons (GPL-3.0), SVG Repo Etta set (3 drum icons), Noun Project Brickclay (4 parts only),
custom SVG set.
