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

/// [`section_regions`] with the ends of the section's curves joined when within `join` (mm), for a
/// body whose edges are looser than [`ON_PLANE`]; corners left open are closed. A flat
/// face within `join` of the plane counts as in it, so keep the plane further than that off the
/// body's flat faces.
pub fn section_regions_joined<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane, join: f64) -> Result<Vec<Region2>, ToolpathError> {
    let regions = kernel.plane_section_regions(body, plane, join).map_err(ToolpathError::kernel)?;
    Ok(crate::weld::welded(&regions).unwrap_or(regions))
}

/// A level edge as one segment in the frame's XY plane, for a trace: `points` are the edge's
/// points in the frame (start to end, on the exact curve) and `circle` the centre (frame X, Y)
/// and radius of the circle it runs on, `None` for a straight edge. An arc's start, end and side
/// come from its first, last and middle points; a closed circle turns the way its second point
/// goes. Errors for an edge that is not level, too short, or off its circle.
pub fn level_edge(points: &[[f64; 3]], circle: Option<([f64; 2], f64)>) -> Result<Seg2, ToolpathError> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return Err(ToolpathError::NoGeometry) };
    if points.iter().any(|p| p.iter().any(|c| !c.is_finite())) {
        return Err(ToolpathError::Parameter { name: "edge point", value: f64::NAN });
    }
    if let Some(p) = points.iter().find(|p| (p[2] - first[2]).abs() > ON_PLANE) {
        return Err(ToolpathError::Parameter { name: "edge height change (not level)", value: p[2] - first[2] });
    }
    let a = Vec2::new(first[0], first[1]);
    let b = Vec2::new(last[0], last[1]);
    let Some((c, r)) = circle else {
        if (b - a).length() <= ON_PLANE {
            return Err(ToolpathError::Parameter { name: "edge length", value: (b - a).length() });
        }
        return Ok(Seg2::Line { a, b });
    };
    let centre = Vec2::new(c[0], c[1]);
    if !(r.is_finite() && r > ON_PLANE) {
        return Err(ToolpathError::Parameter { name: "edge radius", value: r });
    }
    let angle = |p: &[f64; 3]| -> Result<f64, ToolpathError> {
        let d = Vec2::new(p[0], p[1]) - centre;
        if (d.length() - r).abs() > 1e-6 * r.max(1.0) {
            return Err(ToolpathError::Parameter { name: "edge point off its circle by", value: d.length() - r });
        }
        Ok(d.y.atan2(d.x))
    };
    let turn = |from: f64, to: f64| (to - from).rem_euclid(std::f64::consts::TAU);
    let start = angle(first)?;
    let sweep = if (b - a).length() <= ON_PLANE {
        // A whole circle: round the way its second point lies.
        let next = points.iter().skip(1).find(|p| (Vec2::new(p[0], p[1]) - a).length() > ON_PLANE).ok_or(ToolpathError::NoGeometry)?;
        if turn(start, angle(next)?) < std::f64::consts::PI { std::f64::consts::TAU } else { -std::f64::consts::TAU }
    } else {
        let ccw = turn(start, angle(last)?);
        let mid = points.get(points.len() / 2).ok_or(ToolpathError::NoGeometry)?;
        // The middle point within the anticlockwise arc from start to end: anticlockwise.
        let m = turn(start, angle(mid)?);
        if (m > 0.0 && m < ccw) || points.len() < 3 { ccw } else { ccw - std::f64::consts::TAU }
    };
    Ok(Seg2::Arc { center: centre, radius: r, start, sweep })
}

#[cfg(test)]
mod level_edge_tests {
    use super::*;

    fn on_circle(c: [f64; 2], r: f64, angles: &[f64], z: f64) -> Vec<[f64; 3]> {
        angles.iter().map(|a| [c[0] + r * a.cos(), c[1] + r * a.sin(), z]).collect()
    }

    #[test]
    fn a_straight_level_edge_is_a_line_and_a_sloped_one_is_refused() {
        assert_eq!(level_edge(&[[0.0, 0.0, 5.0], [3.0, 4.0, 5.0]], None).ok(), Some(Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(3.0, 4.0) }));
        assert!(level_edge(&[[0.0, 0.0, 5.0], [3.0, 4.0, 6.0]], None).is_err());
        assert!(level_edge(&[[1.0, 1.0, 0.0], [1.0, 1.0, 0.0]], None).is_err(), "no length");
    }

    #[test]
    fn arcs_run_the_way_their_points_go_and_a_closed_circle_turns_with_its_second_point() {
        use std::f64::consts::{FRAC_PI_2, PI, TAU};
        let near = |s: Seg2, want: (f64, f64)| match s {
            Seg2::Arc { start, sweep, radius, center } => {
                (start - want.0).abs() < 1e-9 && (sweep - want.1).abs() < 1e-9 && (radius - 2.0).abs() < 1e-12 && center == Vec2::new(1.0, 1.0)
            }
            _ => false,
        };
        let ccw = on_circle([1.0, 1.0], 2.0, &[0.0, FRAC_PI_2 / 2.0, FRAC_PI_2], 3.0);
        assert!(near(level_edge(&ccw, Some(([1.0, 1.0], 2.0))).unwrap(), (0.0, FRAC_PI_2)));
        // The same ends the long way round, clockwise.
        let cw = on_circle([1.0, 1.0], 2.0, &[0.0, -PI / 2.0, -PI, -1.5 * PI], 3.0);
        assert!(near(level_edge(&cw, Some(([1.0, 1.0], 2.0))).unwrap(), (0.0, -1.5 * PI)));
        let closed = on_circle([1.0, 1.0], 2.0, &[0.0, -0.5, -1.0, -TAU], 3.0);
        assert!(near(level_edge(&closed, Some(([1.0, 1.0], 2.0))).unwrap(), (0.0, -TAU)));
        let off = vec![[3.0, 1.0, 3.0], [1.0, 3.5, 3.0], [-1.0, 1.0, 3.0]];
        assert!(level_edge(&off, Some(([1.0, 1.0], 2.0))).is_err(), "a point off the circle");
    }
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
