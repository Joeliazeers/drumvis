//! Drum icons (Qlementine Icons, MIT) embedded as SVG, rasterised once into textures.

use crate::egui;
use crate::model::Lane;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    Kick,
    Snare,
    HiHat,
    Cymbal,
    Tom,
}

impl IconKind {
    pub const ALL: [IconKind; 5] = [IconKind::Kick, IconKind::Snare, IconKind::HiHat, IconKind::Cymbal, IconKind::Tom];
}

/// Notes smaller than this radius (px) are drawn without an icon.
pub const ICON_MIN_R: f32 = 8.0;

/// Rasterisation size; drawn smaller, so it stays sharp on HiDPI screens.
const TEXTURE_PX: u32 = 64;

pub fn icon_for(lane: Lane) -> IconKind {
    match lane {
        Lane::Kick => IconKind::Kick,
        Lane::Snare => IconKind::Snare,
        Lane::HiHat | Lane::HiHatPedal => IconKind::HiHat,
        Lane::Crash | Lane::Ride => IconKind::Cymbal,
        Lane::Tom1 | Lane::Tom2 | Lane::FloorTom => IconKind::Tom,
    }
}

pub fn svg_source(kind: IconKind) -> &'static str {
    match kind {
        IconKind::Kick => include_str!("../../assets/icons/kick.svg"),
        IconKind::Snare => include_str!("../../assets/icons/snare.svg"),
        IconKind::HiHat => include_str!("../../assets/icons/hi-hat.svg"),
        IconKind::Cymbal => include_str!("../../assets/icons/cymbal.svg"),
        IconKind::Tom => include_str!("../../assets/icons/tom.svg"),
    }
}

/// Render an SVG as a white-on-transparent square image of `px` × `px`.
pub fn rasterize(svg: &str, px: u32) -> Option<egui::ColorImage> {
    use resvg::{tiny_skia, usvg};
    // Icons are black glyphs; paint them white so they can be tinted any colour.
    let white = svg.replace("#000000", "#ffffff").replace("\"#000\"", "\"#fff\"").replace("currentColor", "#ffffff");
    let tree = usvg::Tree::from_str(&white, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let scale = px as f32 / size.width().max(size.height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pixmap.data()))
}

pub fn show_in_note(radius: f32) -> bool {
    radius >= ICON_MIN_R
}

/// GPU textures for all icons (white; tint when drawing).
pub struct Icons {
    textures: Vec<(IconKind, egui::TextureHandle)>,
}

impl Icons {
    pub fn load(ctx: &egui::Context) -> Icons {
        let textures = IconKind::ALL
            .iter()
            .filter_map(|&k| {
                let img = rasterize(svg_source(k), TEXTURE_PX)?;
                Some((k, ctx.load_texture(format!("icon-{k:?}"), img, egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)))))
            })
            .collect();
        Icons { textures }
    }

    pub fn texture(&self, lane: Lane) -> Option<egui::TextureId> {
        let kind = icon_for(lane);
        self.textures.iter().find(|(k, _)| *k == kind).map(|(_, t)| t.id())
    }

    /// Draw the lane's icon centred at `center`, `size` px wide, tinted `tint`.
    pub fn paint(&self, painter: &egui::Painter, lane: Lane, center: egui::Pos2, size: f32, tint: egui::Color32) {
        if let Some(id) = self.texture(lane) {
            let rect = egui::Rect::from_center_size(center, egui::vec2(size, size));
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(id, rect, uv, tint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_lane_has_an_icon() {
        assert_eq!(icon_for(Lane::Kick), IconKind::Kick);
        assert_eq!(icon_for(Lane::Snare), IconKind::Snare);
        assert_eq!(icon_for(Lane::HiHat), IconKind::HiHat);
        assert_eq!(icon_for(Lane::HiHatPedal), IconKind::HiHat);
        assert_eq!(icon_for(Lane::Crash), IconKind::Cymbal);
        assert_eq!(icon_for(Lane::Ride), IconKind::Cymbal);
        for l in [Lane::Tom1, Lane::Tom2, Lane::FloorTom] {
            assert_eq!(icon_for(l), IconKind::Tom);
        }
    }

    #[test]
    fn embedded_svgs_rasterize_white_and_nonempty() {
        for k in IconKind::ALL {
            let img = rasterize(svg_source(k), 48).unwrap_or_else(|| panic!("{k:?} failed"));
            assert_eq!(img.size, [48, 48]);
            let opaque: Vec<_> = img.pixels.iter().filter(|p| p.a() > 200).collect();
            assert!(opaque.len() > 48 * 48 / 20, "{k:?} has too few pixels");
            assert!(opaque.iter().all(|p| p.r() > 200 && p.g() > 200 && p.b() > 200), "{k:?} not white");
            // the icon must not fill the whole square
            assert!(img.pixels.iter().any(|p| p.a() == 0));
        }
    }

    #[test]
    fn rasterize_rejects_garbage() {
        assert!(rasterize("not svg", 32).is_none());
    }

    #[test]
    fn icon_hidden_on_small_notes() {
        assert!(!show_in_note(5.0));
        assert!(show_in_note(ICON_MIN_R));
        assert!(show_in_note(12.0));
    }
}
