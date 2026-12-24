//! The look of a print's dimensions over the model (George, 2026-12-23: "i like the way the
//! canvases of the print look better than the annotations. is there away we can just make the
//! annotations look the way the canvases look?"): light ink with a dark edge, no box behind it,
//! lying flat on the plane it belongs to. The print's own views are pictures in this ink
//! (`solidcraft_io::print_cut`); the model's annotations are drawn to match.

use std::sync::Arc;

use egui::epaint::TextShape;
use egui::{Color32, Galley, Pos2, Rect, Shape, Stroke, Vec2, vec2};

/// The ink of a laid print view, and its dark edge ([`solidcraft_engine::io::print_cut`]'s).
const INK: [u8; 3] = [255, 240, 178];
const EDGE: [u8; 3] = [16, 20, 26];
const EDGE_ALPHA: f32 = 0.85;

/// The ink annotations are drawn in: the person's own dimension colour when they set one.
pub(crate) fn ink(prefs: &crate::prefs::Prefs) -> Color32 {
    let [r, g, b] = prefs.dimension_colour.unwrap_or(INK);
    Color32::from_rgb(r, g, b)
}

fn edge(fade: f32) -> Color32 {
    let [r, g, b] = EDGE;
    Color32::from_rgb(r, g, b).gamma_multiply(EDGE_ALPHA * fade)
}

/// A line in the print's look: the ink over its dark edge.
pub(crate) fn line(painter: &egui::Painter, points: Vec<Pos2>, width: f32, ink: Color32, fade: f32) {
    painter.add(Shape::line(points.clone(), Stroke::new(width + 1.6, edge(fade))));
    painter.add(Shape::line(points, Stroke::new(width, ink.gamma_multiply(fade))));
}

/// Which way text lying flat reads, from the screen steps of its right and down: turned to face
/// the reader when seen from behind, and never upside down.
pub(crate) fn readable(right: Vec2, down: Vec2) -> (Vec2, Vec2) {
    let mirrored = right.x * down.y - right.y * down.x < 0.0;
    let right = if mirrored { -right } else { right };
    let steep = right.x.abs() < 1e-3 * right.length();
    if (steep && right.y > 0.0) || (!steep && right.x < 0.0) { (-right, -down) } else { (right, down) }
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
            let p = at + v.pos.to_vec2() - middle;
            v.pos = centre + right * p.x + down * p.y;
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

    #[test]
    fn flat_text_never_reads_mirrored_or_upside_down() {
        let turned = |r: Vec2, d: Vec2| r.x * d.y - r.y * d.x;
        for (r, d) in [
            (vec2(1.0, 0.0), vec2(0.0, 1.0)),
            (vec2(-1.0, 0.0), vec2(0.0, 1.0)),
            (vec2(-0.8, 0.3), vec2(-0.2, -0.9)),
            (vec2(0.0, 1.0), vec2(-1.0, 0.0)),
            (vec2(0.4, -0.7), vec2(-0.5, -0.3)),
        ] {
            let (right, down) = readable(r, d);
            assert!(turned(right, down) > 0.0, "{r:?} {d:?} reads mirrored");
            assert!(right.x > 0.0 || (right.x == 0.0 && right.y < 0.0), "{r:?} {d:?} reads upside down: {right:?}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_annotations_ink_is_the_laid_views() {
        use solidcraft_engine::io::print_cut;
        assert_eq!((INK, EDGE), (print_cut::INK, print_cut::EDGE));
        assert!((EDGE_ALPHA - print_cut::EDGE_ALPHA).abs() < 1e-6);
    }
}
