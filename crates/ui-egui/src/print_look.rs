//! The look of a print's dimensions over the model (George, 2026-12-23: "i like the way the
//! canvases of the print look better than the annotations. is there away we can just make the
//! annotations look the way the canvases look?"): light ink with a dark edge, no box behind it,
//! lying flat on the plane it belongs to. The print's own views are pictures in this ink
//! (`solidcraft_io::print_cut`); the model's annotations are drawn to match.

use std::sync::Arc;

use cad_geom::flat_text;
use egui::epaint::TextShape;
use egui::{Color32, Galley, Pos2, Rect, Shape, Stroke, Vec2, vec2};

/// The ink of a laid print view, and its dark edge ([`solidcraft_engine::io::print_cut`]'s).
const INK: [u8; 3] = [255, 240, 178];
const EDGE: [u8; 3] = [16, 20, 26];
const EDGE_ALPHA: f32 = 0.85;

/// One of the print's own colours, which go with its ink and not with the theme.
fn printed([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// The ink annotations are drawn in: the person's own dimension colour when they set one.
pub(crate) fn ink(prefs: &crate::prefs::Prefs) -> Color32 {
    printed(prefs.dimension_colour.unwrap_or(INK))
}

fn edge(fade: f32) -> Color32 {
    printed(EDGE).gamma_multiply(EDGE_ALPHA * fade)
}

/// The plate behind words in `ink` that face the reader: dark behind light ink, light behind dark.
pub(crate) fn plate(ink: Color32) -> Color32 {
    let light = u32::from(ink.r()) * 3 + u32::from(ink.g()) * 6 + u32::from(ink.b()) > 1275;
    printed(if light { EDGE } else { INK }).gamma_multiply(0.92)
}

/// A line in the print's look: the ink over its dark edge.
pub(crate) fn line(painter: &egui::Painter, points: Vec<Pos2>, width: f32, ink: Color32, fade: f32) {
    painter.add(Shape::line(points.clone(), Stroke::new(width + 1.6, edge(fade))));
    painter.add(Shape::line(points, Stroke::new(width, ink.gamma_multiply(fade))));
}

/// A step or place on the screen as solidcore's plain numbers, and back.
fn wide(v: Vec2) -> cad_values::Vec2 {
    cad_values::Vec2::new(f64::from(v.x), f64::from(v.y))
}

fn narrow(v: cad_values::Vec2) -> Vec2 {
    vec2(v.x as f32, v.y as f32)
}

/// Which way text lying flat reads ([`flat_text::readable`]), from the screen steps of its right
/// and down.
pub(crate) fn readable(right: Vec2, down: Vec2) -> (Vec2, Vec2) {
    let (right, down) = flat_text::readable(wide(right), wide(down));
    (narrow(right), narrow(down))
}

/// Where the corners of a box of `size` lie, its middle at `centre`: top left, top right, bottom
/// right, bottom left. `right` and `down` are the screen steps of one unit each way.
pub(crate) fn corners(centre: Pos2, size: Vec2, right: Vec2, down: Vec2) -> [Pos2; 4] {
    let (r, d) = (right * size.x * 0.5, down * size.y * 0.5);
    [centre - r - d, centre + r - d, centre + r + d, centre - r + d]
}

/// `galley` lying flat: a point of it `(x, y)` from its middle lands at `centre + x right + y down`.
fn flat(galley: &Galley, centre: Pos2, right: Vec2, down: Vec2) -> Galley {
    let mut out = galley.clone();
    let middle = galley.rect.center();
    let mut bounds = Rect::NOTHING;
    for placed in &mut out.rows {
        let at = placed.pos;
        let row = Arc::make_mut(&mut placed.row);
        let mut own = Rect::NOTHING;
        for v in &mut row.visuals.mesh.vertices {
            let p = wide(at + v.pos.to_vec2() - middle);
            v.pos = narrow(flat_text::laid(wide(centre.to_vec2()), wide(right), wide(down), p)).to_pos2();
            own.extend_with(v.pos);
        }
        row.visuals.mesh_bounds = own;
        placed.pos = Pos2::ZERO;
        bounds = bounds.union(own);
    }
    out.mesh_bounds = bounds;
    out.rect = bounds;
    out
}

/// Text in the print's look, its middle at `centre`, lying along `right` and `down` (the screen
/// steps of one point of it).
pub(crate) fn text(painter: &egui::Painter, galley: &Galley, centre: Pos2, right: Vec2, down: Vec2, ink: Color32, fade: f32) {
    if galley.is_empty() || !(centre.is_finite() && right.is_finite() && down.is_finite()) {
        return;
    }
    let laid = Arc::new(flat(galley, centre, right, down));
    for by in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0)] {
        painter.add(TextShape::new(by.to_pos2(), laid.clone(), ink).with_override_text_color(edge(fade)));
    }
    painter.add(TextShape::new(Pos2::ZERO, laid, ink).with_override_text_color(ink.gamma_multiply(fade)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_annotations_ink_is_the_laid_views() {
        use solidcraft_engine::io::print_cut;
        assert_eq!((INK, EDGE), (print_cut::INK, print_cut::EDGE));
        assert!((EDGE_ALPHA - print_cut::EDGE_ALPHA).abs() < 1e-6);
    }
}
