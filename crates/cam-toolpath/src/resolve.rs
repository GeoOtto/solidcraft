//! Reading the geometry a strategy cuts from a body, through the kernel interface only.
//!
//! The Manufacture workspace names faces and edges by its own ids and owns that naming; it turns
//! them into a body and face indices and asks here for the regions in the toolpath's frame.

use cad_values::{Loop2, Plane, Region2, Seg2, Vec2, Vec3};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::ToolpathError;

/// How far (mm) a face's vertices may sit off the plane and still be on it.
pub const ON_PLANE: f64 = 1e-6;

/// Whether `p` lies within `tol` of `lp`'s lines and arcs: for edge points read back from a body,
/// whose coordinates carry rounding noise (about 1e-13 mm) that an exact on-the-boundary test can
/// read as just inside or just outside. A Bézier segment is not measured (false for it alone).
pub fn near_loop(lp: &Loop2, p: Vec2, tol: f64) -> bool {
    lp.segs.iter().any(|s| seg_distance(s, p).is_some_and(|d| d <= tol))
}

fn point_distance(a: Vec2, b: Vec2) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// The distance from `p` to a line or arc; `None` for a Bézier.
fn seg_distance(s: &Seg2, p: Vec2) -> Option<f64> {
    match *s {
        Seg2::Line { a, b } => {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l2 = dx * dx + dy * dy;
            if !(l2 > 0.0) {
                return Some(point_distance(a, p));
            }
            let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0);
            Some(point_distance(Vec2 { x: a.x + t * dx, y: a.y + t * dy }, p))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let end_at = |angle: f64| Vec2 { x: center.x + radius * angle.cos(), y: center.y + radius * angle.sin() };
            let ends = point_distance(end_at(start), p).min(point_distance(end_at(start + sweep), p));
            // The angle from the arc's start toward `p`, measured the way the arc sweeps.
            let angle = (p.y - center.y).atan2(p.x - center.x);
            let along = (sweep.signum() * (angle - start)).rem_euclid(std::f64::consts::TAU);
            if along <= sweep.abs() { Some((point_distance(center, p) - radius).abs().min(ends)) } else { Some(ends) }
        }
        _ => None,
    }
}

/// The plane at height `z` of a frame with `origin`, unit `x_axis` and unit `z_axis` (the
/// setup's WCS or a 3+2 work plane), whose 2D coordinates are the frame's X and Y.
pub fn frame_plane(origin: [f64; 3], x_axis: [f64; 3], z_axis: [f64; 3], z: f64) -> Result<Plane, ToolpathError> {
    let zv = Vec3::new(z_axis[0], z_axis[1], z_axis[2]).normalized().ok_or(ToolpathError::Parameter { name: "frame Z axis", value: f64::NAN })?;
    let xv = Vec3::new(x_axis[0], x_axis[1], x_axis[2]).normalized().ok_or(ToolpathError::Parameter { name: "frame X axis", value: f64::NAN })?;
    if xv.dot(zv).abs() > 1e-9 || !z.is_finite() {
        return Err(ToolpathError::Parameter { name: "frame axes (not perpendicular)", value: xv.dot(zv) });
    }
    let y = zv.cross(xv);
    let o = Vec3::new(origin[0], origin[1], origin[2]) + zv * z;
    Ok(Plane { origin: o, x: xv, y })
}

/// The regions of the upward-facing planar faces of `body` lying in `plane` (pocket floors,
/// a face's top), only those in `faces` when given, in the plane's coordinates.
pub fn floor_regions<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane, faces: Option<&[usize]>) -> Result<Vec<Region2>, ToolpathError> {
    let normal = plane.x.cross(plane.y);
    let on = kernel.planar_faces_on(body, plane, ON_PLANE).map_err(ToolpathError::kernel)?;
    Ok(on
        .into_iter()
        .filter(|f| faces.is_none_or(|want| want.contains(&f.face)))
        .filter(|f| f.outward.dot(normal) > 0.5)
        .flat_map(|f| f.regions)
        .collect())
}

/// `body`'s cross-section by `plane`: the material at that height, for an outside contour.
pub fn section_regions<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane) -> Result<Vec<Region2>, ToolpathError> {
    kernel.plane_section_regions(body, plane, ON_PLANE).map_err(ToolpathError::kernel)
}

#[cfg(test)]
mod near_loop_tests {
    use super::*;

    fn v(x: f64, y: f64) -> Vec2 {
        Vec2 { x, y }
    }

    #[test]
    fn a_point_a_hair_off_a_line_or_arc_is_on_the_loop_and_one_further_off_is_not() {
        // A 10 x 10 square whose top right corner is a radius 2 round.
        let lp = Loop2 {
            segs: vec![
                Seg2::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) },
                Seg2::Line { a: v(10.0, 0.0), b: v(10.0, 8.0) },
                Seg2::Arc { center: v(8.0, 8.0), radius: 2.0, start: 0.0, sweep: std::f64::consts::FRAC_PI_2 },
                Seg2::Line { a: v(8.0, 10.0), b: v(0.0, 10.0) },
                Seg2::Line { a: v(0.0, 10.0), b: v(0.0, 0.0) },
            ],
        };
        let at45 = 8.0 + 2.0 * std::f64::consts::FRAC_1_SQRT_2;
        for p in [v(5.0, 1e-13), v(5.0, -1e-13), v(10.0 + 1e-13, 4.0), v(at45 + 1e-13, at45), v(at45 - 1e-13, at45)] {
            assert!(near_loop(&lp, p, ON_PLANE), "{p:?}");
        }
        for p in [v(5.0, 1e-3), v(5.0, 5.0), v(9.0, 9.0), v(at45 + 1e-3, at45)] {
            assert!(!near_loop(&lp, p, ON_PLANE), "{p:?}");
        }
        // Past an arc's end it is the end point that counts.
        let quarter = Loop2 { segs: vec![Seg2::Arc { center: v(0.0, 0.0), radius: 1.0, start: 0.0, sweep: -std::f64::consts::FRAC_PI_2 }] };
        assert!(near_loop(&quarter, v(0.0, -1.0 - 1e-13), ON_PLANE));
        assert!(!near_loop(&quarter, v(0.0, 1.0), ON_PLANE));
    }
}
