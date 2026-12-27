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

/// How far (mm, .00002 in) the corners of a flat face asked for by number may lie off its plane: a
/// part stitched from loose faces has no truer ones.
const LOOSE_FACE: f64 = 5e-4;

/// How far (mm: .0001 in) a free-form surface, edge or outline may stray from a cylinder, plane,
/// line or arc and still be machined as one. Some STEP files draw a plain round hole as a spline:
/// SurfCAM row 184's 5/8 in counterbores stray .000044 in from round (2026-12-23), and Drill,
/// Bore and 2D Contour refused them. The model keeps its own shape; only what is read off it for
/// a toolpath is the simpler one.
pub const TRUE_SHAPE: f64 = 0.00254;

/// The least turn (radians, 30 degrees) of an arc read off part of a longer free-form run by
/// [`lines_and_arcs`]: any curve is an arc within [`TRUE_SHAPE`] over a short enough piece.
const LEAST_TURN: f64 = std::f64::consts::FRAC_PI_6;

/// Points read along a free-form piece to hold it to a line or an arc, ends included.
const PIECE_POINTS: usize = 17;

/// The line or arc that `points` (evenly along a curve, both ends included, at least five) follow
/// within `tol`, from exactly the first to exactly the last; a whole circle when they end where
/// they start. `None` when they stray further, or double back.
pub fn line_or_arc(points: &[Vec2], tol: f64) -> Option<Seg2> {
    let (a, b) = (*points.first()?, *points.last()?);
    if points.len() < 5 || points.iter().any(|p| !(p.x.is_finite() && p.y.is_finite())) {
        return None;
    }
    let closed = point_distance(a, b) <= ON_PLANE;
    if !closed {
        let (chord, l) = (b - a, point_distance(a, b));
        let dir = chord * (1.0 / l);
        let off = points.iter().map(|p| (*p - a).cross(dir).abs()).fold(0.0, f64::max);
        let along = |p: &Vec2| (*p - a).dot(dir);
        // A bow of less than half a degree each end is a line's noise, not an arc.
        if off <= tol && (off <= ON_PLANE || 8.0 * off < 0.01 * l) {
            let onward = points.windows(2).all(|w| along(&w[1]) >= along(&w[0]) - ON_PLANE);
            return onward.then_some(Seg2::Line { a, b });
        }
    }
    let n = points.len() - 1;
    let (mid, end) = if closed { (*points.get(n / 3)?, *points.get(2 * n / 3)?) } else { (*points.get(n / 2)?, b) };
    // The circle through three of them.
    let (u, v) = (mid - a, end - a);
    let twice = 2.0 * u.cross(v);
    if !(twice.abs() > 0.0) {
        return None;
    }
    let (uu, vv) = (u.dot(u), v.dot(v));
    let to = Vec2::new((v.y * uu - u.y * vv) / twice, (u.x * vv - v.x * uu) / twice);
    let (center, radius) = (a + to, to.length());
    if !(radius.is_finite() && radius > tol) || points.iter().any(|p| !((point_distance(*p, center) - radius).abs() <= tol)) {
        return None;
    }
    // The turn from point to point, all one way.
    let side = twice.signum();
    let mut sweep = 0.0;
    for w in points.windows(2) {
        let (p, q) = (w[0] - center, w[1] - center);
        let step = p.cross(q).det_atan2(p.dot(q));
        if step * side < -1e-9 {
            return None;
        }
        sweep += step;
    }
    let full = std::f64::consts::TAU;
    if closed {
        if (sweep.abs() - full).abs() > 1e-3 {
            return None;
        }
        sweep = full * side;
    } else if sweep.abs() >= full {
        return None;
    }
    Some(Seg2::Arc { center, radius, start: (a.y - center.y).det_atan2(a.x - center.x), sweep })
}

fn free_form(s: &Seg2) -> bool {
    !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. })
}

/// Points along the consecutive free-form pieces `run`, the shared ends once.
fn run_points(run: &[Seg2]) -> Vec<Vec2> {
    let mut out: Vec<Vec2> = Vec::with_capacity(run.len() * PIECE_POINTS);
    for s in run {
        let skip = usize::from(!out.is_empty());
        out.extend((skip..PIECE_POINTS).map(|i| s.point_at(i as f64 / (PIECE_POINTS - 1) as f64)));
    }
    out
}

/// The free-form run `run` as the lines and arcs it is within `tol`, joined where its pieces
/// join; `None` when any of it is neither, or it takes arcs of under [`LEAST_TURN`].
fn run_as_lines_and_arcs(run: &[Seg2], tol: f64) -> Option<Vec<Seg2>> {
    if let Some(whole) = line_or_arc(&run_points(run), tol) {
        return Some(vec![whole]);
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < run.len() {
        // The longest stretch from here that is one line or arc.
        let mut best = None;
        for to in at + 1..=run.len() {
            match line_or_arc(&run_points(&run[at..to]), tol) {
                Some(s) => best = Some((s, to)),
                None => break,
            }
        }
        let (s, to) = best?;
        if matches!(s, Seg2::Arc { sweep, .. } if sweep.abs() < LEAST_TURN) {
            return None;
        }
        out.push(s);
        at = to;
    }
    Some(out)
}

/// `regions` with each free-form run of their loops that is lines and arcs within `tol` written
/// as those, from the same start to the same end, so the loop stays closed, runs the way it did and
/// starts where it did (unless that is inside an arc made whole). A run that strays further stays as it is, and
/// so does every line and arc.
pub fn lines_and_arcs(regions: Vec<Region2>, tol: f64) -> Vec<Region2> {
    let read = |lp: Loop2| -> Loop2 {
        let n = lp.segs.len();
        if !lp.segs.iter().any(free_form) {
            return lp;
        }
        // Start a run after a line or arc, so none is cut by the loop's own start; a loop that is
        // free-form all round is one run.
        let first = lp.segs.iter().position(|s| !free_form(s)).unwrap_or(0);
        let start = lp.segs.first().map(|s| s.start());
        let mut segs = lp.segs;
        segs.rotate_left(first);
        let mut out = Vec::with_capacity(n);
        for run in segs.chunk_by(|a, b| free_form(a) && free_form(b)) {
            match run.first().filter(|s| free_form(s)).and_then(|_| run_as_lines_and_arcs(run, tol)) {
                Some(read) => out.extend(read),
                None => out.extend_from_slice(run),
            }
        }
        // From where it started, unless that is now inside an arc.
        if let Some(k) = start.and_then(|p| out.iter().position(|s| point_distance(s.start(), p) <= 1e-9)) {
            out.rotate_left(k);
        }
        Loop2 { segs: out }
    };
    regions.into_iter().map(|r| Region2 { outer: read(r.outer), holes: r.holes.into_iter().map(read).collect() }).collect()
}

/// `regions` for keeping the tool out of them, never for a cut's own shape: any free-form piece
/// left in them runs on straight lines within [`TRUE_SHAPE`] of it, since the area
/// tools take lines and arcs only. One free-form pocket somewhere on a part must not refuse the
/// toolpath of a round hole beside it.
pub fn kept_out(regions: Vec<Region2>) -> Vec<Region2> {
    let on_lines = |lp: Loop2| -> Loop2 {
        if !lp.segs.iter().any(free_form) {
            return lp;
        }
        Loop2 { segs: lp.segs.iter().flat_map(|s| if free_form(s) { chords(s, TRUE_SHAPE) } else { vec![*s] }).collect() }
    };
    regions.into_iter().map(|r| Region2 { outer: on_lines(r.outer), holes: r.holes.into_iter().map(on_lines).collect() }).collect()
}

/// `s` as straight lines from its start to its end within `tol` of it, at most 1024.
fn chords(s: &Seg2, tol: f64) -> Vec<Seg2> {
    let at = |i: usize, n: usize| s.point_at(i as f64 / n as f64);
    let mut n = 4;
    // The curve's own middle between two points strays the most from the line between them.
    while n < 1024 && (0..n).any(|i| !(point_distance(at(2 * i + 1, 2 * n), (at(i, n) + at(i + 1, n)) * 0.5) <= tol)) {
        n *= 2;
    }
    (0..n).map(|i| Seg2::Line { a: at(i, n), b: at(i + 1, n) }).filter(|l| point_distance(l.start(), l.end()) > ON_PLANE).collect()
}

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
/// a face's top), only those in `faces` when given, in the plane's coordinates, free-form outlines
/// as the lines and arcs they are ([`lines_and_arcs`]), their corners [`closed`]. A face asked for
/// whose corners lie a hair off its plane is read as the flat face it is.
pub fn floor_regions<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane, faces: Option<&[usize]>) -> Result<Vec<Region2>, ToolpathError> {
    let normal = plane.x.cross(plane.y);
    let read = |tolerance: f64| -> Result<Vec<Region2>, ToolpathError> {
        let on = kernel.planar_faces_on(body, plane, tolerance).map_err(ToolpathError::kernel)?;
        let wanted = on.into_iter().filter(|f| faces.is_none_or(|want| want.contains(&f.face)));
        Ok(wanted.filter(|f| f.outward.dot(normal) > 0.5).flat_map(|f| f.regions).collect())
    };
    let mut regions = read(ON_PLANE)?;
    if regions.is_empty() && faces.is_some() {
        regions = read(LOOSE_FACE)?;
    }
    Ok(lines_and_arcs(closed(regions), TRUE_SHAPE))
}

/// `regions` with every corner that misses by a hair closed, as a surface model stitched into a
/// solid has them: the kernel's area tools refuse everything given with such a loop, so one bad
/// corner anywhere on a part cost toolpaths nowhere near it.
pub fn closed(regions: Vec<Region2>) -> Vec<Region2> {
    crate::weld::welded(&regions).unwrap_or(regions)
}

/// `body`'s cross-section by `plane`: the material at that height, for an outside contour, its
/// free-form outlines as the lines and arcs they are ([`lines_and_arcs`]), its corners [`closed`].
pub fn section_regions<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane) -> Result<Vec<Region2>, ToolpathError> {
    let regions = kernel.plane_section_regions(body, plane, ON_PLANE).map_err(ToolpathError::kernel)?;
    Ok(lines_and_arcs(closed(regions), TRUE_SHAPE))
}

/// [`section_regions`] with the ends of the section's curves joined when within `join` (mm), for a
/// body whose edges are looser than [`ON_PLANE`]; corners left open are closed. A flat
/// face within `join` of the plane counts as in it, so keep the plane further than that off the
/// body's flat faces.
pub fn section_regions_joined<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane, join: f64) -> Result<Vec<Region2>, ToolpathError> {
    let regions = kernel.plane_section_regions(body, plane, join).map_err(ToolpathError::kernel)?;
    Ok(lines_and_arcs(closed(regions), TRUE_SHAPE))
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

#[cfg(test)]
mod lines_and_arcs_tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, PI, TAU};

    fn v(x: f64, y: f64) -> Vec2 {
        Vec2::new(x, y)
    }

    /// The quarter arc about `c` from angle `from`, as the one cubic a STEP writer gives it: out
    /// of round by up to 2.73e-4 of `r`.
    fn cubic_quarter(c: Vec2, r: f64, from: f64) -> Seg2 {
        let h = r * 4.0 / 3.0 * (2.0_f64.sqrt() - 1.0);
        let at = |a: f64| v(c.x + r * a.det_cos(), c.y + r * a.det_sin());
        let along = |a: f64| v(-a.det_sin() * h, a.det_cos() * h);
        let to = from + FRAC_PI_2;
        Seg2::Cubic { p0: at(from), p1: at(from) + along(from), p2: at(to) - along(to), p3: at(to) }
    }

    fn one(outer: Vec<Seg2>) -> Vec<Region2> {
        vec![Region2 { outer: Loop2 { segs: outer }, holes: Vec::new() }]
    }

    #[test]
    fn a_spline_circle_is_one_circle_either_way_round() {
        // A 5/8 in counterbore: 7.9375 mm radius, .0000852 in out of round.
        let ccw: Vec<Seg2> = (0..4).map(|k| cubic_quarter(v(25.4, 12.7), 7.9375, k as f64 * FRAC_PI_2)).collect();
        let cw: Vec<Seg2> = ccw.iter().rev().map(|s| s.reversed()).collect();
        for (segs, turn) in [(ccw, TAU), (cw, -TAU)] {
            let start = segs[0].start();
            let read = lines_and_arcs(one(segs), TRUE_SHAPE);
            let [Seg2::Arc { center, radius, sweep, .. }] = read[0].outer.segs[..] else { panic!("{:?}", read[0].outer.segs) };
            assert!(point_distance(center, v(25.4, 12.7)) < 0.0022 && (radius - 7.9375).abs() < 0.0022, "{center:?} {radius}");
            assert!((sweep - turn).abs() < 1e-12);
            assert!(point_distance(read[0].outer.segs[0].start(), start) < 1e-9);
        }
    }

    #[test]
    fn a_slot_with_spline_ends_is_two_lines_and_two_arcs_that_join() {
        // 1/2 in wide, its ends two cubic quarters each; the loop starts inside one end.
        let r = 6.35;
        let (l, e) = (v(0.0, 0.0), v(30.0, 0.0));
        let segs = vec![
            cubic_quarter(e, r, 0.0),
            Seg2::Line { a: v(30.0, r), b: v(0.0, r) },
            cubic_quarter(l, r, FRAC_PI_2),
            cubic_quarter(l, r, PI),
            Seg2::Line { a: v(0.0, -r), b: v(30.0, -r) },
            cubic_quarter(e, r, -FRAC_PI_2),
        ];
        let read = &lines_and_arcs(one(segs), TRUE_SHAPE)[0].outer.segs;
        assert_eq!(read.iter().filter(|s| matches!(s, Seg2::Line { .. })).count(), 2, "{read:?}");
        let turns: Vec<f64> = read.iter().filter_map(|s| if let Seg2::Arc { sweep, .. } = s { Some(*sweep) } else { None }).collect();
        assert!(turns.len() == 2 && turns.iter().all(|t| (t - PI).abs() < 1e-3), "{turns:?}");
        for (s, next) in read.iter().zip(read.iter().cycle().skip(1)) {
            assert!(point_distance(s.end(), next.start()) < 1e-9, "{s:?} {next:?}");
        }
    }

    #[test]
    fn a_straight_spline_is_a_line_and_a_real_curve_is_left_alone() {
        let straight = Seg2::Cubic { p0: v(0.0, 0.0), p1: v(5.0, 0.0), p2: v(20.0, 0.0), p3: v(30.0, 0.0) };
        // An S and an ellipse's quarter: neither is an arc within .0001 in.
        let wavy = Seg2::Cubic { p0: v(30.0, 0.0), p1: v(40.0, 10.0), p2: v(20.0, 20.0), p3: v(30.0, 30.0) };
        let oval = Seg2::Conic { a: v(30.0, 30.0), apex: v(30.0, 45.0), b: v(0.0, 45.0), w: std::f64::consts::FRAC_1_SQRT_2 };
        let back = Seg2::Line { a: v(0.0, 45.0), b: v(0.0, 0.0) };
        // The straight one stands alone between lines; the curves keep every one of their pieces.
        let read = &lines_and_arcs(one(vec![back, straight, Seg2::Line { a: v(30.0, 0.0), b: v(30.0, 0.0) }, wavy, oval]), TRUE_SHAPE)[0].outer.segs;
        assert_eq!(read[1], Seg2::Line { a: v(0.0, 0.0), b: v(30.0, 0.0) });
        assert_eq!(read[3..], [wavy, oval]);
        // A circle cut in cubics that stray more than .0001 in (a 3 in one) stays free-form.
        let big: Vec<Seg2> = (0..4).map(|k| cubic_quarter(v(0.0, 0.0), 38.1, k as f64 * FRAC_PI_2)).collect();
        assert_eq!(lines_and_arcs(one(big.clone()), TRUE_SHAPE)[0].outer.segs, big);
        // Kept out of, it is straight lines, as close and still closed.
        let kept = &kept_out(one(big))[0].outer.segs;
        for (s, next) in kept.iter().zip(kept.iter().cycle().skip(1)) {
            assert!(matches!(s, Seg2::Line { .. }) && point_distance(s.end(), next.start()) < 1e-9, "{s:?} {next:?}");
            let middle = s.point_at(0.5).len();
            assert!((38.1 - 0.0026..=38.1 * 1.000274).contains(&middle), "{middle}");
        }
    }
}
