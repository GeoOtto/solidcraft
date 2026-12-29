//! What a flat face offers to line engraved text or a new joint point up with: its middle, the
//! centers of its holes and other openings, its corners and its straight edges, read from the exact
//! model. A text's box is placed on them by the engraving crate (`solidcraft_cam_engrave::snap`).

use cad_geom::vector::{arc_reach_along, reach_along};
use solidcraft_cam_engrave::snap::{Spot, SpotKind, Spots};
use solidcraft_doc::ModelState;
use solidcraft_kernel::query::Query;
use solidcraft_kernel::{Body, EdgeCurveKind};
use solidcraft_kernel_api::Vec3;

use super::manufacture_plane::{Plane, frame_of};
use super::manufacture_toolpath::{Frame, RefKind, locate};
use crate::Session;

/// How near (mm) a curve that is neither a line nor an arc is followed for a loop's extent.
const SAG: f64 = 1e-3;
/// How near its face (mm) a point must be to be on it.
const ON_FACE: f64 = 1e-6;
/// Circle centers this close (mm) are one.
const SAME: f64 = 1e-6;
/// Two edges turning less than this (the sine) run on without a corner between them.
const SMOOTH: f64 = 1e-3;
/// A face with more edges than this gives its middle alone: lining up with one of thousands is
/// no help, and a drag looks at every one.
const MAX_EDGES: usize = 2_000;

/// A face's spots, in X and Y of the plane they were asked in.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceSpots {
    pub spots: Spots,
    /// Whether the middle lies on the face itself, not in an opening or a notch.
    pub middle_on_face: bool,
}

/// One edge of a loop, run the way the loop runs it.
struct Side {
    from: [f64; 3],
    to: [f64; 3],
    line: bool,
    center: Option<[f64; 3]>,
    /// The least and the most of it along the text and up the letters.
    reach: [[f64; 2]; 2],
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// The spots of the face `reference` names, for text turned by `angle` in `plane` (in `setup`;
/// `None` = its WCS): the middle is that of the face's outline measured along the text and square
/// to it. `None` for an unknown setup, face, or an outline that can't be read.
pub fn face_spots(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, reference: &str, angle: f64) -> Option<FaceSpots> {
    let su = s.doc.manufacture.setup(setup)?;
    let f = frame_of(su, plane)?;
    let (b, face) = locate(st, &su.part_bodies, reference, RefKind::Face).ok()?;
    spots_on(&b.body, face, &f, angle)
}

/// The spots of face `face` of `body`, in X and Y of `f` (in the body's own coordinates).
pub(super) fn spots_on(body: &Body, face: usize, f: &Frame, angle: f64) -> Option<FaceSpots> {
    if !angle.is_finite() {
        return None;
    }
    let (sin, cos) = angle.sin_cos();
    let along = [f.dir_out([cos, sin, 0.0]), f.dir_out([-sin, cos, 0.0])];
    let q = Query::of(body);
    let loops = body.topology().face_edge_loops(face)?;
    let landing = (body.size() * 1e-6).max(body.tolerance()).max(1e-9);
    let mut read: Vec<(Vec<Side>, [[f64; 2]; 2])> = Vec::new();
    for lp in &loops {
        let sides = lp.iter().map(|(e, forward)| side(body, &q, *e as usize, *forward, along, landing)).collect::<Option<Vec<_>>>()?;
        let mut reach = sides.first()?.reach;
        for x in &sides {
            for (r, o) in reach.iter_mut().zip(x.reach) {
                *r = [r[0].min(o[0]), r[1].max(o[1])];
            }
        }
        read.push((sides, reach));
    }
    // The outline is the loop that reaches furthest; every other one lies inside it.
    let width = |r: &[[f64; 2]; 2]| (r[0][1] - r[0][0]) + (r[1][1] - r[1][0]);
    let outline = (0..read.len()).max_by(|a, b| width(&read[*a].1).total_cmp(&width(&read[*b].1)))?;
    // A reach is measured from the design's zero along each direction; the middle of one, put
    // back in the plane.
    let zero = [f.dir_out([1.0, 0.0, 0.0]), f.dir_out([0.0, 1.0, 0.0])].map(|d| d[0] * f.origin[0] + d[1] * f.origin[1] + d[2] * f.origin[2]);
    let middle = |r: &[[f64; 2]; 2]| {
        let (u, v) = ((r[0][0] + r[0][1]) / 2.0, (r[1][0] + r[1][1]) / 2.0);
        [u * cos - v * sin - zero[0], u * sin + v * cos - zero[1]]
    };
    let flat = |p: [f64; 3]| {
        let p = f.point_in(p);
        [p[0], p[1]]
    };
    let center = middle(&read[outline].1);
    let height = f.point_in(read[outline].0.first()?.from)[2];
    let at = f.point_out([center[0], center[1], height]);
    let middle_on_face = q.face_contains(face, Vec3::new(at[0], at[1], at[2]), ON_FACE);
    let mut spots = Spots { points: vec![Spot { at: center, kind: SpotKind::FaceMiddle }], edges: Vec::new() };
    if read.iter().map(|(sides, _)| sides.len()).sum::<usize>() > MAX_EDGES {
        return Some(FaceSpots { spots, middle_on_face });
    }
    for (i, (sides, reach)) in read.iter().enumerate() {
        if i != outline {
            let spot = match round_center(f, sides) {
                Some(at) => Spot { at, kind: SpotKind::Circle },
                None => Spot { at: middle(reach), kind: SpotKind::Shape },
            };
            spots.points.push(spot);
        }
        for (k, side) in sides.iter().enumerate() {
            if !side.line {
                continue;
            }
            let (a, z) = (flat(side.from), flat(side.to));
            spots.edges.push([a, z]);
            let Some(next) = sides.get((k + 1) % sides.len()).filter(|n| n.line) else { continue };
            let end = flat(next.to);
            let (d, n) = ([z[0] - a[0], z[1] - a[1]], [end[0] - z[0], end[1] - z[1]]);
            if (d[0] * n[1] - d[1] * n[0]).abs() > SMOOTH * d[0].hypot(d[1]) * n[0].hypot(n[1]) {
                spots.points.push(Spot { at: z, kind: SpotKind::Corner });
            }
        }
    }
    let finite = |p: &[f64; 2]| p.iter().all(|c| c.is_finite());
    if !finite(&center) {
        return None;
    }
    spots.points.retain(|s| finite(&s.at));
    spots.edges.retain(|e| e.iter().all(finite));
    Some(FaceSpots { spots, middle_on_face })
}

/// Edge `e` as a loop runs it (`forward`: start to end), with how far it reaches in the two
/// directions `along`: exact for a line or an arc, within [`SAG`] for any other curve.
fn side(body: &Body, q: &Query<'_>, e: usize, forward: bool, along: [[f64; 3]; 2], landing: f64) -> Option<Side> {
    let points = || q.edge_points(e, SAG).map(|p| p.into_iter().map(|(_, p)| arr(p)).collect::<Vec<_>>());
    let kind = body.edge_curve_kind(e);
    let ends =
        q.edge_interval(e).and_then(|[t0, t1]| Some([arr(q.edge_at(e, t0)?.0), arr(q.edge_at(e, (t0 + t1) / 2.0)?.0), arr(q.edge_at(e, t1)?.0)]));
    let [from, mid, to] = match ends {
        Some(p) => p,
        None => {
            let p = points()?;
            [*p.first()?, *p.get(p.len() / 2)?, *p.last()?]
        }
    };
    let mut center = None;
    let mut reach = [[0.0; 2]; 2];
    for (r, d) in reach.iter_mut().zip(along) {
        let exact = match kind {
            EdgeCurveKind::Line => reach_along(&[from, to], d),
            EdgeCurveKind::Circle { center: c, axis, radius, span } => {
                center = Some(arr(c));
                arc_reach_along(arr(c), arr(axis.vec()), radius, span, [from, to], mid, d, landing)
            }
            _ => None,
        };
        let got = match exact {
            Some(got) => got,
            None => reach_along(&points()?, d)?,
        };
        *r = [got.near, got.far];
    }
    let (from, to) = if forward { (from, to) } else { (to, from) };
    Some(Side { from, to, line: kind == EdgeCurveKind::Line, center, reach })
}

/// The one center every edge of a round loop shares, in the plane's X and Y.
fn round_center(f: &Frame, sides: &[Side]) -> Option<[f64; 2]> {
    let flat = |s: &Side| s.center.map(|c| f.point_in(c));
    let first = flat(sides.first()?)?;
    let same = sides.iter().all(|s| flat(s).is_some_and(|c| (c[0] - first[0]).hypot(c[1] - first[1]) <= SAME));
    same.then_some([first[0], first[1]])
}

/// A design point in `plane`'s coordinates (in `setup`; `None` = its WCS): where on the face a
/// click landed.
pub fn design_to_plane(s: &Session, setup: &str, plane: Option<&Plane>, p: Vec3) -> Option<[f64; 3]> {
    let p = frame_of(s.doc.manufacture.setup(setup)?, plane)?.point_in(arr(p));
    p.iter().all(|c| c.is_finite()).then_some(p)
}

#[cfg(test)]
#[path = "manufacture_face_spots_tests.rs"]
mod tests;
