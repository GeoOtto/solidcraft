//! 3+2 work planes for the operation forms: `cam.work_plane` makes one from a picked flat face
//! (the tool along its outward normal) or from typed rotary angles, and checks that the setup's machine can turn the part to
//! it, and the helpers here place points and pick rays in a work plane and say which faces and
//! edges sit level to it, so the form never does geometry maths itself.
//!
//! A work plane is given in the setup's WCS, as `OperationKind::Positional` stores it: origin,
//! X axis and Z axis (the tool axis, from the tip to the spindle). `None` is the WCS itself.

use cad_geom::det::DetMath;
use serde_json::{Value, json};

use solidcraft_cam_kinematics::{KinematicsError, TableTable, WorkOffset};
use solidcraft_doc::manufacture::model::{Machine, Setup};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel::query::Query as BodyQuery;
use solidcraft_kernel_api::Vec3;

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, RefKind, locate};
use super::manufacture_true_shape as true_shape;
use crate::params::bad;
use crate::schema::manufacture_plane::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const WORK_PLANE: TypedContract<CamWorkPlaneParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.work_plane", "Work Plane", crate::checked!("cam.work_plane", work_plane))
    .icon("plane")
    .contract(&WORK_PLANE)
    .output(output_schema_for::<WorkPlaneResult>)
    .noundo()
    .read_only()
    .params("setup: id; face?: flat face ref (tool along its outward normal); angles?: [first, second] rotary angles in degrees (B and C) that set the tool axis; x_edge?: straight edge ref for X; flip?: bool (turn X round); plane?: {origin, x_axis, z_axis} to check; exactly one of face, angles and plane → origin, x_axis, z_axis (WCS), rotary [{address, degrees}], note? (refused when the setup's machine can't reach it)")];

/// A work plane in a setup's WCS: origin, X axis, Z axis.
pub type Plane = ([f64; 3], [f64; 3], [f64; 3]);

/// How far from level (as the sine of the angle) still counts as level: the toolpath resolver's
/// own test.
const LEVEL: f64 = 1e-9;
/// Edge points this far apart along the tool axis (mm) are not level.
const LEVEL_MM: f64 = 1e-6;
/// Shorter than this (mm, or as a unit vector's length) is no direction.
const TINY: f64 = 1e-6;
/// Chamfer faces whose angles differ by no more than this (radians) are one chamfer.
const SAME_ANGLE: f64 = 1e-6;
/// More faces than this in one chamfer chain: the pick is refused rather than cut short.
const MAX_CHAMFER_FACES: usize = 10_000;

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: [f64; 3], min: f64) -> Option<[f64; 3]> {
    let l = dot(a, a).sqrt();
    (l.is_finite() && l > min).then(|| scale(a, 1.0 / l))
}
fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}
/// `v` with its part along unit `n` taken out.
fn flatten(v: [f64; 3], n: [f64; 3]) -> [f64; 3] {
    sub(v, scale(n, dot(v, n)))
}
/// Components this close to 0 or ±1 read as exactly that, so a plane square to the WCS saves as
/// clean numbers.
fn tidy(v: [f64; 3]) -> [f64; 3] {
    v.map(|c| {
        if c.abs() < 1e-12 {
            0.0
        } else if (c.abs() - 1.0).abs() < 1e-12 {
            c.signum()
        } else {
            c
        }
    })
}

/// The frame of `plane` in `setup` (design coordinates), or of the WCS for `None`.
pub(super) fn frame_of(setup: &Setup, plane: Option<&Plane>) -> Option<Frame> {
    let wcs = Frame::of_wcs(&setup.wcs).ok()?;
    match plane {
        Some((o, x, z)) => Frame::new(wcs.point_out(*o), wcs.dir_out(*x), wcs.dir_out(*z)).ok(),
        None => Some(wcs),
    }
}

/// A point given in `plane`'s coordinates (in `setup`; `None` = its WCS), in design coordinates:
/// for drawing a work plane's axes or an engraving's box.
pub fn plane_to_design(s: &Session, setup: &str, plane: Option<&Plane>, p: [f64; 3]) -> Option<Vec3> {
    let f = frame_of(s.doc.manufacture.setup(setup)?, plane)?;
    let d = f.point_out(p);
    Some(Vec3::new(d[0], d[1], d[2]))
}

/// Where a design ray (the viewport's pick ray) meets the plane `Z = z` of `plane`, as the plane's
/// X and Y. `None` for an unknown setup, a ray along the plane, or one meeting it behind its start.
pub fn plane_ray(s: &Session, setup: &str, plane: Option<&Plane>, origin: Vec3, direction: Vec3, z: f64) -> Option<[f64; 2]> {
    let f = frame_of(s.doc.manufacture.setup(setup)?, plane)?;
    let o = f.point_in(arr(origin));
    let d = [dot(arr(direction), f.x), dot(arr(direction), f.y), dot(arr(direction), f.z)];
    if d[2].abs() < 1e-12 || !z.is_finite() {
        return None;
    }
    let t = (z - o[2]) / d[2];
    (t.is_finite() && t >= 0.0).then(|| [o[0] + d[0] * t, o[1] + d[1] * t])
}

/// How a face sits against a work plane's tool axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceLevel {
    /// A flat face whose outward normal is the tool axis: a floor or top the tool faces.
    Facing,
    /// A cylinder whose axis is the tool axis: a hole's wall.
    Along,
    /// Anything else.
    Other,
}

/// How face `face` of `body` sits against `plane` (in `setup`; `None` = its WCS).
pub fn face_level(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> FaceLevel {
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return FaceLevel::Other };
    let Some(f) = frame_of(su, plane) else { return FaceLevel::Other };
    match true_shape::face_surface(&b.body, face) {
        Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), f.z) > 1.0 - LEVEL => FaceLevel::Facing,
        Some(FaceSurface::Cylinder { axis, .. }) if dot(arr(axis.vec()), f.z).abs() > 1.0 - LEVEL => FaceLevel::Along,
        _ => FaceLevel::Other,
    }
}

/// How far (radians, 0 to pi) the outward normal of flat face `face` of `body` is from `plane`'s
/// tool axis (in `setup`; `None` = its WCS): 0 for a floor the tool looks straight down on, pi
/// for a face underneath. `None` when the face is not flat or can't be read. For telling a person
/// why a click was not taken.
pub fn face_tilt(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> Option<f64> {
    let (su, b) = (s.doc.manufacture.setup(setup)?, st.body(body)?);
    let f = frame_of(su, plane)?;
    match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Plane { normal, .. } => Some(dot(arr(normal.vec()), f.z).clamp(-1.0, 1.0).det_acos()),
        _ => None,
    }
}

/// How far (radians, 0 to half pi) the axis of round face `face` of `body` is from `plane`'s tool
/// axis, either way along it. `None` when the face is no cylinder. For the same as [`face_tilt`].
pub fn wall_tilt(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> Option<f64> {
    let (su, b) = (s.doc.manufacture.setup(setup)?, st.body(body)?);
    let f = frame_of(su, plane)?;
    match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Cylinder { axis, .. } => Some(dot(arr(axis.vec()), f.z).abs().min(1.0).det_acos()),
        _ => None,
    }
}

/// How far (radians) the least tilted of the setup's holes of `diameter` mm, give or take `within`,
/// is from `plane`'s tool axis, of those not along it. `None` when there is none.
pub fn tilted_hole(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, diameter: f64, within: f64) -> Option<f64> {
    let bodies = &s.doc.manufacture.setup(setup)?.part_bodies;
    let faces =
        bodies.iter().filter_map(|name| Some((name, st.body(name)?))).flat_map(|(name, b)| (0..b.body.face_count()).map(move |f| (name, b, f)));
    let mut tilted: Vec<(f64, &ModelBody, usize)> = faces
        .filter_map(|(name, b, f)| {
            // Its size first: the rest takes longer to read.
            let Some(FaceSurface::Cylinder { radius, .. }) = true_shape::face_surface(&b.body, f) else { return None };
            if (2.0 * radius - diameter).abs() > within {
                return None;
            }
            Some((wall_tilt(st, s, setup, plane, name, f).filter(|t| *t > WALL_LEAN)?, b, f))
        })
        .collect();
    tilted.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Only up to the first that is a hole, which takes longest to tell; the round of an inside corner is none.
    let hole =
        |b: &ModelBody, f: usize| super::manufacture_casting::hole_wall(st, b, f).is_some() && super::manufacture_fixture_edit::is_hole(&b.body, f);
    tilted.into_iter().find(|(_, b, f)| hole(b, *f)).map(|(tilt, _, _)| tilt)
}

/// The heights along `plane`'s tool axis (in `setup`; `None` = its WCS) of the part's flat faces
/// the tool faces, floors and tops, lowest first: where a height dragged in the view snaps to.
/// Read from each face's exact plane.
pub fn facing_heights(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>) -> Vec<f64> {
    let Some(su) = s.doc.manufacture.setup(setup) else { return Vec::new() };
    let Some(f) = frame_of(su, plane) else { return Vec::new() };
    let mut out = Vec::new();
    for b in su.part_bodies.iter().filter_map(|name| st.body(name)) {
        for face in 0..b.body.face_count() {
            if let Some(FaceSurface::Plane { normal, point }) = true_shape::face_surface(&b.body, face)
                && dot(arr(normal.vec()), f.z) > 1.0 - LEVEL
            {
                let z = f.point_in(arr(point))[2];
                if z.is_finite() {
                    out.push(z);
                }
            }
        }
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() <= LEVEL_MM);
    out
}

/// What a person clicks to say which way passes run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunsAlong {
    Edge(usize),
    Face(usize),
}

/// The way passes run to follow `pick` of `body`, as an angle from `plane`'s X (in `setup`; `None` =
/// its WCS), radians over minus to plus a quarter turn: along a straight edge as seen down the
/// tool axis; along a flat wall or a slope, level across it; along the axis of a round face lying
/// down; along the longest straight edge of a face the tool faces. `None` when that gives no way:
/// a curve, or what stands along the tool axis.
pub fn pass_angle(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, pick: RunsAlong) -> Option<f64> {
    let (su, b) = (s.doc.manufacture.setup(setup)?, st.body(body)?);
    let f = frame_of(su, plane)?;
    let edges = b.edge_points();
    // Where a straight edge goes, from end to end.
    let straight = |points: &[Vec3]| {
        let (a, e) = (arr(*points.first()?), arr(*points.last()?));
        let along = sub(e, a);
        let way = unit(along, TINY)?;
        let off = |q: &Vec3| flatten(sub(arr(*q), a), way);
        points.iter().all(|q| dot(off(q), off(q)) <= TINY * TINY).then_some(along)
    };
    let way = match pick {
        RunsAlong::Edge(i) => straight(&edges.get(i)?.1)?,
        RunsAlong::Face(i) => match true_shape::face_surface(&b.body, i)? {
            FaceSurface::Plane { normal, .. } if dot(arr(normal.vec()), f.z).abs() > 1.0 - LEVEL => {
                let own = edges.iter().filter(|(on, _)| on.iter().any(|x| *x as usize == i)).filter_map(|(_, points)| straight(points));
                own.fold(None, |best: Option<[f64; 3]>, w| match best {
                    Some(b) if dot(w, w) <= dot(b, b) * (1.0 + LEVEL_MM) => Some(b),
                    _ => Some(w),
                })?
            }
            FaceSurface::Plane { normal, .. } => cross(f.z, arr(normal.vec())),
            FaceSurface::Cylinder { axis, .. } => arr(axis.vec()),
            _ => return None,
        },
    };
    let flat = unit(flatten(unit(way, TINY)?, f.z), TINY)?;
    // Passes run both ways along a line: one angle for the two.
    let (x, y) = (dot(flat, f.x), dot(flat, f.y));
    let turn = if x.abs() < LEVEL { std::f64::consts::FRAC_PI_2 } else { (y / x).det_atan() };
    Some(if turn.abs() < LEVEL { 0.0 } else { turn })
}

/// Whether face `face` of `body` is a flat wall along `plane`'s tool axis (in `setup`; `None` =
/// its WCS): its normal square to the axis, as a slot's or pocket's straight side is. Bore takes
/// these as well as round walls.
pub fn is_flat_wall(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> bool {
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return false };
    let Some(f) = frame_of(su, plane) else { return false };
    flat_wall(&b.body, face, f.z)
}

/// How far (the sine of the lean) a flat wall's normal may lean off square to the tool axis and
/// still be a wall: 1e-6, a tenth of a micron over a 100 mm wall. An imported part's walls come
/// within it, where the exactness of a modelled one (`LEVEL`) is too tight to ask of them.
pub const WALL_LEAN: f64 = 1e-6;

/// `faces` of `b`, and every other piece of the round surfaces among them: a hole, a cone or a
/// boss often comes in as two half faces, and a pick of one means the whole of it. Pieces join
/// where they share an edge and lie on the same exact surface; flat faces add nothing, and pieces
/// split on purpose (Split Face) stay apart.
#[must_use]
pub fn whole_round_faces(b: &ModelBody, faces: &[usize]) -> Vec<usize> {
    let mut out = faces.to_vec();
    let mut pieces = None;
    for f in faces {
        if matches!(true_shape::face_surface(&b.body, *f), Some(FaceSurface::Plane { .. })) {
            continue;
        }
        let all = pieces.get_or_insert_with(|| b.face_pieces());
        for p in all.get(*f).into_iter().flatten() {
            if !out.contains(p) {
                out.push(*p);
            }
        }
    }
    out
}

/// Every piece of the wall face `face` of `b` is on, itself first: [`whole_round_faces`], and for a
/// hole or boss a STEP file drew free-form, the pieces round it, each the same cylinder as the
/// piece it shares an edge with within [`true_shape`]'s .0001 in, over the same length of it. (Two
/// opposite quarters, each up to .0001 in off round its own way, can read further apart than that.)
/// For counting and lighting picks: the engine works the same hole out from any one of them.
#[must_use]
pub fn whole_wall(b: &ModelBody, face: usize) -> Vec<usize> {
    let mut out = whole_round_faces(b, &[face]);
    if solidcraft_kernel::face_surface(&b.body, face).is_some() {
        return out;
    }
    let edges = b.edge_points();
    // A free-form round piece: a point on its axis, the axis, the radius.
    let round = |f: usize| {
        if solidcraft_kernel::face_surface(&b.body, f).is_some() {
            return None;
        }
        let Some(FaceSurface::Cylinder { origin, axis, radius }) = true_shape::face_surface(&b.body, f) else { return None };
        Some((arr(origin), arr(axis.vec()), radius))
    };
    let Some((at, z, radius)) = round(face) else { return out };
    // Where a face starts and ends along the axis.
    let ends = |f: usize| -> Option<(f64, f64)> {
        let on = edges.iter().filter(|(fs, _)| fs.iter().any(|x| *x as usize == f));
        let along = on.flat_map(|(_, pts)| pts).map(|p| dot(sub(arr(*p), at), z));
        along.fold(None, |s: Option<(f64, f64)>, h| Some(s.map_or((h, h), |(lo, hi)| (lo.min(h), hi.max(h)))))
    };
    let near = |a: f64, b: f64| (a - b).abs() <= solidcraft_cam_toolpath::resolve::TRUE_SHAPE;
    let Some((lo, hi)) = ends(face) else { return out };
    // A piece's radius, and its axis where the wall starts and ends.
    type Piece = (f64, [[f64; 3]; 2]);
    let piece = |(o, a, r): ([f64; 3], [f64; 3], f64)| -> Option<Piece> {
        let up = dot(a, z);
        (up.abs() >= 0.5).then(|| (r, [lo, hi].map(|h| add(o, scale(a, (h - dot(sub(o, at), z)) / up)))))
    };
    let apart = |a: [f64; 3], b: [f64; 3]| dot(sub(a, b), sub(a, b)).max(0.0).sqrt();
    let same = |(r, [a, b]): &Piece, (s, [c, d]): &Piece| near(*r, *s) && near(apart(*a, *c), 0.0) && near(apart(*b, *d), 0.0);
    let Some(first) = piece((at, z, radius)) else { return out };
    let mut from = vec![(face, first)];
    let mut k = 0;
    while let Some((f, own)) = from.get(k).copied() {
        k += 1;
        for (fs, _) in edges.iter().filter(|(fs, _)| fs.iter().any(|x| *x as usize == f)) {
            for g in fs.iter().map(|g| *g as usize) {
                if from.iter().any(|(on, _)| *on == g) || !ends(g).is_some_and(|(l, h)| near(l, lo) && near(h, hi)) {
                    continue;
                }
                if let Some(p) = round(g).and_then(piece)
                    && same(&own, &p)
                {
                    from.push((g, p));
                }
            }
        }
    }
    for (f, _) in from {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// Whether face `face` of `body` is flat with its normal square to `z` (within [`WALL_LEAN`]
/// and the kernel's proved bound). A plane is read as such; a face whose surface is not a plane
/// but is flat (an imported part's flat side kept as a spline: Bill, 2026-12-16, a closed slot's
/// straight wall picked nothing) by the kernel's own flatness test and normal.
pub fn flat_wall(body: &solidcraft_kernel::Body, face: usize, z: [f64; 3]) -> bool {
    match true_shape::face_surface(body, face) {
        Some(FaceSurface::Plane { normal, .. }) => dot(arr(normal.vec()), z).abs() < WALL_LEAN,
        Some(_) => false,
        None => match body.face_plane_normal(face) {
            Ok(Some(n)) => dot(n.value, z).abs() < WALL_LEAN + n.bound,
            _ => false,
        },
    }
}

/// Whether edge `edge` of `body` lies at one height along `plane`'s tool axis (a contour's or a
/// slot's edge must).
pub fn edge_is_level(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> bool {
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return false };
    let Some(f) = frame_of(su, plane) else { return false };
    let all = b.edge_points();
    let Some((_, pts)) = all.get(edge) else { return false };
    let heights: Vec<f64> = pts.iter().map(|p| f.point_in(arr(*p))[2]).collect();
    match heights.first() {
        Some(h0) => heights.iter().all(|h| (h - h0).abs() <= LEVEL_MM),
        None => false,
    }
}

/// Whether body edge `edge` runs straight along `plane`'s tool axis (in `setup`; `None` = its WCS):
/// a wall's upright corner, a point as the tool sees it.
pub fn edge_is_upright(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> bool {
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return false };
    let Some(f) = frame_of(su, plane) else { return false };
    let all = b.edge_points();
    let Some((_, pts)) = all.get(edge) else { return false };
    let mut seen = pts.iter().map(|p| f.point_in(arr(*p)));
    let Some(first) = seen.next() else { return false };
    seen.all(|p| (p[0] - first[0]).abs() <= LEVEL_MM && (p[1] - first[1]).abs() <= LEVEL_MM)
}

/// The edges one click on contour edge `edge` stands for: the whole loop it lies in, round a
/// face beside it (the face the tool looks at first), when every edge of that loop lies level
/// to the plane; else the edge alone. Alt-click asks for the edge alone and skips this.
pub fn edge_loop(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Vec<usize> {
    let Some(b) = st.body(body) else { return vec![edge] };
    let all = b.edge_points();
    let Some((faces, _)) = all.get(edge) else { return vec![edge] };
    let mut faces: Vec<usize> = faces.iter().map(|f| *f as usize).collect();
    faces.sort_by_key(|f| face_level(st, s, setup, plane, body, *f) != FaceLevel::Facing);
    for f in faces {
        for lp in b.body.topology().face_edge_loops(f).unwrap_or_default() {
            let edges: Vec<usize> = lp.iter().map(|(e, _)| *e as usize).collect();
            if edges.contains(&edge) && edges.iter().all(|e| edge_is_level(st, s, setup, plane, body, *e)) {
                return edges;
            }
        }
    }
    vec![edge]
}

/// How far (radians) one edge's direction may turn into the next's at the point they share and
/// still be one smooth chain: half a degree. A modelled round or a tangent line runs on within
/// the kernel's tolerance; a corner turns much further.
pub const CHAIN_TANGENT: f64 = 0.5 * std::f64::consts::PI / 180.0;

/// Edge ends this close (mm) are one vertex.
const JOIN_MM: f64 = 1e-5;

/// The most edges one click's chain takes (Verify Vera on the selection plan): a hostile model
/// can't walk for ever. A chain that reaches it ends there, marked [`Chain::capped`].
pub const CHAIN_CAP: usize = 4096;

/// One edge's two ends for walking a chain: where each end is, and the direction the edge leaves
/// that end in (along the edge, away from the end; not of unit length).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainEnds {
    /// The start's and the end's points.
    pub at: [[f64; 3]; 2],
    /// The direction leaving the start, and leaving the end (back along the edge).
    pub out: [[f64; 3]; 2],
    /// Which side of the edge, walked start to end, the metal under its wall lies: `1` left, `-1` right (seen
    /// down the tool axis); `None` when not asked (a trace) or it can't be read. A level chain
    /// keeps the clicked edge's side, so the tool stays on one side all along it.
    pub side: Option<i8>,
}

impl ChainEnds {
    /// Whether the edge ends where it starts, as a whole circle does.
    fn comes_round(&self) -> bool {
        same_vertex(self.at[0], self.at[1])
    }
}

/// Whether two edge ends are one vertex ([`JOIN_MM`]).
fn same_vertex(a: [f64; 3], b: [f64; 3]) -> bool {
    dot(sub(a, b), sub(a, b)) <= JOIN_MM * JOIN_MM
}

/// One click's chain of edges ([`walk_chain`], [`edge_chain`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chain {
    /// The edges in order along the chain.
    pub edges: Vec<usize>,
    /// For each edge, whether the chain runs along it from its end to its start.
    pub reversed: Vec<bool>,
    /// Whether the chain comes back round to where it began (a loop: whole-loop meaning).
    pub closed: bool,
    /// Whether the walk stopped at [`CHAIN_CAP`] edges.
    pub capped: bool,
}

impl Chain {
    /// A chain of edge `e` alone, run start to end.
    #[must_use]
    pub fn one(e: usize) -> Chain {
        Chain { edges: vec![e], reversed: vec![false], closed: false, capped: false }
    }
}

/// Edge `e`'s [`ChainEnds`], from its exact curve's derivative at its ends; from its first and
/// last two points when the kernel holds no tangent (a traced intersection curve). `side` is
/// left `None`.
fn chain_ends(q: &solidcraft_kernel::query::Query<'_>, pts: Option<&Vec<Vec3>>, e: usize) -> Option<ChainEnds> {
    let exact = q.edge_interval(e).and_then(|[t0, t1]| Some((q.edge_at(e, t0)?, q.edge_at(e, t1)?)));
    if let Some(((p0, d0), (p1, d1))) = exact
        && unit(arr(d0), TINY).is_some()
        && unit(arr(d1), TINY).is_some()
    {
        return Some(ChainEnds { at: [arr(p0), arr(p1)], out: [arr(d0), scale(arr(d1), -1.0)], side: None });
    }
    let pts = pts?;
    let (a, b) = (arr(*pts.first()?), arr(*pts.get(1)?));
    let (z, y) = (arr(*pts.last()?), arr(*pts.get(pts.len().checked_sub(2)?)?));
    Some(ChainEnds { at: [a, z], out: [sub(b, a), sub(y, z)], side: None })
}

/// Which side of edge `e`, walked start to end, its wall stands, seen down `f`'s tool axis
/// ([`ChainEnds::side`]): the wall is the face beside it whose normal (out of the metal, at the
/// edge's middle) leans furthest off the axis; the metal lies opposite that normal. `None`
/// when the middle, its direction or a face's normal can't be read, or the wall is flat.
fn wall_side(q: &solidcraft_kernel::query::Query<'_>, e: usize, f: &Frame) -> Option<i8> {
    let [t0, t1] = q.edge_interval(e)?;
    let (p, d) = q.edge_at(e, 0.5 * (t0 + t1))?;
    let mut faces = q.edge_faces(e);
    faces.dedup();
    let wall = faces
        .into_iter()
        .filter_map(|fc| {
            let n = q.face_normal(fc, q.face_uv(fc, p, 1e-3)?)?;
            Some(f.dir_in(arr(n)))
        })
        .max_by(|a, b| (1.0 - a[2].abs()).total_cmp(&(1.0 - b[2].abs())))?;
    let along = f.dir_in(arr(d));
    // Left of travel, down the axis: z x along.
    let left = [-along[1], along[0], 0.0];
    let s = -dot([wall[0], wall[1], 0.0], left);
    (s.abs() > TINY).then_some(if s > 0.0 { 1 } else { -1 })
}

/// Whether two directions run on from each other within [`CHAIN_TANGENT`].
fn smooth(arrive: [f64; 3], leave: [f64; 3]) -> bool {
    match (unit(arrive, TINY), unit(leave, TINY)) {
        (Some(a), Some(l)) => dot(a, l) >= CHAIN_TANGENT.det_cos(),
        _ => false,
    }
}

/// The chain of edges one click on `start` stands for, in order along it: walking both ways
/// from `start`, the next edge is taken when exactly one other edge leaves the shared end
/// smoothly ([`smooth`]; counted before `ok` is asked, so a second smooth way is a fork even
/// when `ok` would refuse it), `ok` takes it, and its wall stands on the clicked edge's side
/// when the clicked edge's side is known ([`ChainEnds::side`]). It stops at a sharp corner, a
/// fork, a free end, an edge `ok` refuses, a wall changing sides, an edge already taken, on
/// coming back round to `start` (closed) or at [`CHAIN_CAP`] edges. `edges[i]` is edge `i`'s
/// ends, `None` for one that can't be read or is never to be taken (a seam). Clicking either
/// end of a chain gives the same edges.
pub fn walk_chain(edges: &[Option<ChainEnds>], start: usize, ok: impl Fn(usize) -> bool) -> Chain {
    let Some(Some(first)) = edges.get(start) else { return Chain::one(start) };
    let mut seen = vec![false; edges.len()];
    seen[start] = true;
    let mut count = 1;
    let (mut closed, mut capped) = (first.comes_round(), false);
    // Each half: (edge, whether the chain runs along it end to start).
    let mut ways: [Vec<(usize, bool)>; 2] = [Vec::new(), Vec::new()];
    for (way, end) in [(0, 1usize), (1, 0usize)] {
        if closed || capped {
            break;
        }
        let (mut cur, mut point, mut arrive) = (start, first.at[end], scale(first.out[end], -1.0));
        loop {
            let mut next = None;
            let mut smooth_ways = 0;
            for (c, ends) in edges.iter().enumerate() {
                let Some(ends) = ends else { continue };
                if c == cur || ends.comes_round() {
                    continue;
                }
                for s in 0..2 {
                    if same_vertex(ends.at[s], point) && smooth(arrive, ends.out[s]) {
                        smooth_ways += 1;
                        next = Some((c, s));
                    }
                }
            }
            let Some((c, s)) = next.filter(|_| smooth_ways == 1) else { break };
            if c == start {
                closed = true;
                break;
            }
            if seen[c] || !ok(c) {
                break;
            }
            let Some(ends) = edges[c] else { break };
            // Walked from end `s`: along the chain that is end to start ahead of the click, and
            // start to end behind it (the behind half is read backwards).
            let reversed = if way == 0 { s == 1 } else { s == 0 };
            if let Some(want) = first.side {
                let sense = if reversed { -1 } else { 1 };
                if ends.side.map(|v| v * sense) != Some(want) {
                    break;
                }
            }
            if count >= CHAIN_CAP {
                capped = true;
                break;
            }
            seen[c] = true;
            count += 1;
            ways[way].push((c, reversed));
            cur = c;
            point = ends.at[1 - s];
            arrive = scale(ends.out[1 - s], -1.0);
        }
    }
    let [ahead, behind] = ways;
    let all: Vec<(usize, bool)> = behind.into_iter().rev().chain(std::iter::once((start, false))).chain(ahead).collect();
    Chain { edges: all.iter().map(|(e, _)| *e).collect(), reversed: all.iter().map(|(_, r)| *r).collect(), closed, capped }
}

/// The edges one click on edge `edge` of `body` stands for, in `plane`'s frame (in `setup`;
/// `None` = its WCS) (George, 2026-12-20: an open slot, a boss into a wall or a trace along a
/// round takes one click): the whole level loop round a face beside it when there is one
/// ([`edge_loop`], today's; closed), else the smooth chain through it ([`walk_chain`]). With
/// `level` (contour, slot, chamfer) every edge of the chain lies within [`LEVEL_MM`] of the
/// clicked edge's height and keeps its wall on the clicked edge's side; without (trace) it may
/// climb. Seam edges (one face on both sides) are never taken. [`Chain::one`] when nothing
/// joins it.
pub fn edge_chain(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize, level: bool) -> Chain {
    let Some(b) = st.body(body) else { return Chain::one(edge) };
    chain_by(&BodyQuery::of(&b.body), st, s, setup, plane, b, edge, level)
}

/// [`edge_chain`] on the queries of the body, made once for all the edges asked about: making them
/// reads every face.
#[allow(clippy::too_many_arguments)]
fn chain_by(q: &BodyQuery<'_>, st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, b: &ModelBody, edge: usize, level: bool) -> Chain {
    let lp = edge_loop(st, s, setup, plane, &b.name, edge);
    let Some(su) = s.doc.manufacture.setup(setup) else { return Chain::one(edge) };
    let all = b.edge_points();
    if lp.len() > 1 {
        let ends: Vec<Option<ChainEnds>> = lp.iter().map(|e| chain_ends(q, all.get(*e).map(|(_, p)| p), *e)).collect();
        return Chain { reversed: loop_senses(&ends), edges: lp, closed: true, capped: false };
    }
    run_by(q, su, plane, b, edge, level)
}

/// The edges of `body` that run on smoothly from edge `edge` both ways, whatever their height:
/// one click's worth of a curve on a surface (Blend's start and end curves). Never a whole loop
/// round a face with corners in it, which would hold both curves.
pub fn smooth_chain(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Vec<usize> {
    run_through(st, s, setup, plane, body, edge, false).edges
}

/// The level edges that run on smoothly from edge `edge`, its wall kept on the one side: one
/// click's worth of an open chain, never the whole loop round a face with corners in it.
pub fn open_run(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Vec<usize> {
    run_through(st, s, setup, plane, body, edge, true).edges
}

/// [`open_run`] as seen from above: it also goes on over a step of the wall, along the upright edge
/// there to the edge above or below that runs on from it, and along edges that climb. The upright
/// edges passed are in it. An upright `edge` gives the run that goes along it, or only itself where none does.
pub fn stepped_run(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Vec<usize> {
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return vec![edge] };
    let Some(f) = frame_of(su, plane) else { return vec![edge] };
    let (q, all) = (BodyQuery::of(&b.body), b.edge_points());
    let flat = |d: [f64; 3]| [d[0], d[1], 0.0];
    let on_plan = |a: [f64; 3], b: [f64; 3]| same_vertex(flat(a), flat(b));
    // In the toolpath's own axes.
    let read = |e: usize| -> Option<ChainEnds> {
        let mut faces = q.edge_faces(e);
        faces.dedup();
        let seam = faces.len() < q.edge_faces(e).len();
        let ends = chain_ends(&q, all.get(e).map(|(_, p)| p), e).filter(|_| !seam || e == edge)?;
        Some(ChainEnds { at: ends.at.map(|p| f.point_in(p)), out: ends.out.map(|d| f.dir_in(d)), side: wall_side(&q, e, &f) })
    };
    let real: Vec<Option<ChainEnds>> = (0..all.len()).map(read).collect();
    let upright = |c: &ChainEnds| !c.comes_round() && on_plan(c.at[0], c.at[1]);
    let posts: Vec<(usize, [[f64; 3]; 2])> = real.iter().enumerate().filter_map(|(e, c)| c.filter(upright).map(|c| (e, c.at))).collect();
    // The posts from one corner to another over or under it, one on the other where there are two.
    let climb = |from: [f64; 3], to: [f64; 3]| -> Option<Vec<usize>> {
        let (mut at, mut over) = (from, Vec::new());
        while !same_vertex(at, to) {
            let nearer = |p: [f64; 3]| (p[2] - to[2]).abs() < (at[2] - to[2]).abs();
            let step = |(e, [a, b]): &(usize, [[f64; 3]; 2])| {
                let other = if same_vertex(*a, at) { *b } else if same_vertex(*b, at) { *a } else { return None };
                nearer(other).then_some((*e, other))
            };
            let (e, next) = posts.iter().find_map(step)?;
            over.push(e);
            at = next;
        }
        Some(over)
    };
    let walk = |edge: usize| -> Vec<usize> {
        let Some(first) = real.get(edge).copied().flatten().filter(|c| !c.comes_round()) else { return vec![edge] };
        // Both ways from the edge: at a corner the one edge that runs on from it, seen from above; where
        // there is none, the nearest one over or under it.
        let mut taken = vec![edge];
        let mut halves: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
        for (half, end) in halves.iter_mut().zip([1usize, 0]) {
            let (mut point, mut arrive, mut cur) = (first.at[end], scale(first.out[end], -1.0), edge);
            while taken.len() < CHAIN_CAP {
                let ways: Vec<(usize, usize, f64)> = real
                    .iter()
                    .enumerate()
                    .filter_map(|(c, ends)| Some((c, ends.as_ref().filter(|x| c != cur && !upright(x) && !x.comes_round())?)))
                    .flat_map(|(c, ends)| [0usize, 1].map(|s| (c, s, ends)))
                    .filter(|(_, s, ends)| on_plan(ends.at[*s], point) && smooth(flat(arrive), flat(ends.out[*s])))
                    .map(|(c, s, ends)| (c, s, (ends.at[s][2] - point[2]).abs()))
                    .collect();
                let here: Vec<&(usize, usize, f64)> = ways.iter().filter(|w| w.2 <= JOIN_MM).collect();
                let (next, over) = match here.as_slice() {
                    [one] => (**one, Vec::new()),
                    [] => {
                        let mut reached: Vec<_> = ways.iter().filter_map(|w| Some((*w, climb(point, real.get(w.0)?.as_ref()?.at[w.1])?))).collect();
                        reached.sort_by(|a, b| a.0.2.total_cmp(&b.0.2));
                        let fork = matches!(reached.as_slice(), [a, b, ..] if (a.0.2 - b.0.2).abs() <= JOIN_MM);
                        match reached.into_iter().next().filter(|_| !fork) {
                            Some(found) => found,
                            None => break,
                        }
                    }
                    _ => break,
                };
                let (c, s, _) = next;
                let Some(ends) = real.get(c).copied().flatten() else { break };
                // The metal stays on the clicked edge's side.
                let reversed = (s == 1) == (end == 1);
                let sense = if reversed { -1 } else { 1 };
                if first.side.is_some_and(|want| ends.side.map(|v| v * sense) != Some(want)) {
                    break;
                }
                // Round to where it began: the posts on the way belong to it still.
                let round = taken.contains(&c);
                for e in over.into_iter().chain((!round).then_some(c)) {
                    if !taken.contains(&e) {
                        taken.push(e);
                        half.push(e);
                    }
                }
                if round {
                    break;
                }
                (point, arrive, cur) = (ends.at[1 - s], scale(ends.out[1 - s], -1.0), c);
            }
        }
        let [ahead, behind] = halves;
        behind.into_iter().rev().chain([edge]).chain(ahead).collect()
    };
    let Some((_, [foot, _])) = posts.iter().find(|(e, _)| *e == edge) else { return walk(edge) };
    // The runs that begin or pass where it stands: the one that climbs it.
    let beside = |c: &ChainEnds| !upright(c) && !c.comes_round() && c.at.iter().any(|p| on_plan(*p, *foot));
    let runs = real.iter().enumerate().filter(|(_, c)| c.as_ref().is_some_and(beside)).map(|(e, _)| walk(e));
    runs.into_iter().find(|run| run.contains(&edge)).unwrap_or_else(|| vec![edge])
}

/// Whether a contour round the closed level loop edge `edge` lies in runs inside it, going by the
/// wall that meets that edge: the tool keeps to the wall's air side, so a pocket or a window is
/// cut inside its edges and a boss or the part's outside round them. `None` where the edges don't
/// close, the wall can't be read, or `edge` meets no wall.
pub fn contours_inside(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Option<bool> {
    contours_inside_each(st, s, setup, plane, &[(body, edge)]).pop()?
}

/// [`contours_inside`] for each of `picks` (a body and an edge of it), reading each body once.
pub fn contours_inside_each(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, picks: &[(&str, usize)]) -> Vec<Option<bool>> {
    let Some(f) = s.doc.manufacture.setup(setup).and_then(|su| frame_of(su, plane)) else { return vec![None; picks.len()] };
    let mut asked: std::collections::HashMap<&str, (&ModelBody, BodyQuery<'_>)> = std::collections::HashMap::new();
    let mut inside = |body: &str, edge: usize| {
        let b = st.body(body)?;
        let (b, q) = asked.entry(b.name.as_str()).or_insert_with(|| (b, BodyQuery::of(&b.body)));
        loop_inside(q, &chain_by(q, st, s, setup, plane, b, edge, true), b, edge, &f)
    };
    picks.iter().map(|(body, edge)| inside(body, *edge)).collect()
}

/// [`contours_inside`] for the `chain` that edge `edge` lies in.
fn loop_inside(q: &BodyQuery<'_>, chain: &Chain, b: &ModelBody, edge: usize, f: &Frame) -> Option<bool> {
    if !chain.closed {
        return None;
    }
    let all = b.edge_points();
    let mut round: Vec<[f64; 3]> = Vec::new();
    for (e, reversed) in chain.edges.iter().zip(&chain.reversed) {
        let points = all.get(*e)?.1.iter().map(|p| f.point_in(arr(*p)));
        if *reversed { round.extend(points.rev()) } else { round.extend(points) }
    }
    let area: f64 = round.iter().zip(round.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
    if area.abs() <= TINY {
        return None;
    }
    // The metal's side of the loop as it is walked, against the side its inside is on.
    let backwards = chain.edges.iter().position(|e| *e == edge).and_then(|i| chain.reversed.get(i)).copied()?;
    let metal_left = (wall_side(q, edge, f)? > 0) != backwards;
    Some(metal_left != (area > 0.0))
}

/// How low the upright walls that hang from the `edges` go: where the first of them ends, and in a
/// wall that ends at several heights the highest, so cutting down to it goes through no floor
/// beside them. `None` unless every one of `edges` is level and is the top of such a wall.
pub fn walls_foot(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, edges: &[String]) -> Option<f64> {
    let su = s.doc.manufacture.setup(setup)?;
    let picks = edges.iter().map(|reference| locate(st, &su.part_bodies, reference, RefKind::Edge).ok()).collect::<Option<Vec<_>>>()?;
    feet(&picks, &frame_of(su, plane)?)
}

/// [`walls_foot`] of the walls that hang round `faces` together, as an outline of them is cut: an
/// edge two of them share is not on it, nor is the rim of a hole or a pocket inside it. `None` where
/// one of the edges it does go along has no such wall.
pub fn faces_foot(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, faces: &[String]) -> Option<f64> {
    let su = s.doc.manufacture.setup(setup)?;
    let f = frame_of(su, plane)?;
    let mut on: std::collections::BTreeMap<&str, (&ModelBody, Vec<usize>)> = std::collections::BTreeMap::new();
    for reference in faces {
        let (b, face) = locate(st, &su.part_bodies, reference, RefKind::Face).ok()?;
        on.entry(b.name.as_str()).or_insert_with(|| (b, Vec::new())).1.push(face);
    }
    let mut picks = Vec::new();
    for (b, faces) in on.into_values() {
        let q = BodyQuery::of(&b.body);
        let picked = |face: &u32| faces.contains(&(*face as usize));
        let all = b.edge_points();
        let edges = all.iter().enumerate().filter(|(_, (beside, _))| beside.iter().any(picked) && !beside.iter().all(picked));
        // A loop is walked once, for all its edges.
        let mut inside: std::collections::HashMap<usize, bool> = std::collections::HashMap::new();
        for (e, _) in edges {
            let within = inside.get(&e).copied().unwrap_or_else(|| {
                let chain = chain_by(&q, st, s, setup, plane, b, e, true);
                let within = loop_inside(&q, &chain, b, e, &f) == Some(true);
                inside.extend(chain.edges.iter().map(|e| (*e, within)));
                within
            });
            if !within {
                picks.push((b, e));
            }
        }
    }
    feet(&picks, &f)
}

/// [`walls_foot`] of edges already found, each by its body.
fn feet(edges: &[(&ModelBody, usize)], f: &Frame) -> Option<f64> {
    let mut foot = None;
    // Each body's queries, and its edges by the faces they bound, made once: an outline can have
    // hundreds of edges.
    type Round = std::collections::HashMap<usize, Vec<usize>>;
    let mut asked: std::collections::HashMap<&str, (solidcraft_kernel::query::Query, Round)> = std::collections::HashMap::new();
    for (b, e) in edges.iter().copied() {
        let all = b.edge_points();
        let (q, round) = asked.entry(b.name.as_str()).or_insert_with(|| {
            let mut round = Round::new();
            for (i, (faces, _)) in all.iter().enumerate() {
                for face in faces {
                    round.entry(*face as usize).or_default().push(i);
                }
            }
            (solidcraft_kernel::query::Query::of(&b.body), round)
        });
        let [low, high] = edge_height_range(&b.body, e, f)?;
        if high - low > LEVEL_MM {
            return None;
        }
        let [t0, t1] = q.edge_interval(e)?;
        let (p, _) = q.edge_at(e, 0.5 * (t0 + t1))?;
        let upright = |face: usize| {
            // A flat face says it itself, without looking for the point on it.
            if let Some(FaceSurface::Plane { normal, .. }) = true_shape::face_surface(&b.body, face) {
                return f.dir_in(arr(normal.vec()))[2].abs() < WALL_LEAN;
            }
            let n = q.face_uv(face, p, 1e-3).and_then(|uv| q.face_normal(face, uv));
            n.is_some_and(|n| f.dir_in(arr(n))[2].abs() < WALL_LEAN)
        };
        // Where each wall beside the edge starts and ends.
        let mut own: Option<f64> = None;
        for face in q.edge_faces(e).into_iter().filter(|face| upright(*face)) {
            let (mut lo, mut hi, mut step) = (f64::MAX, f64::MIN, f64::MIN);
            for (_, pts) in round.get(&face).into_iter().flatten().filter_map(|i| all.get(*i)) {
                let pts: Vec<[f64; 3]> = pts.iter().map(|p| f.point_in(arr(*p))).collect();
                let (l, h) = pts.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p[2]), h.max(p[2])));
                (lo, hi) = (lo.min(l), hi.max(h));
                // An end of the wall below the picked one: level, or straight and not up the wall
                // (a round hole through the wall is neither).
                if h < low - LEVEL_MM && (h - l <= LEVEL_MM || climbs_straight(&pts)) {
                    step = step.max(h);
                }
            }
            if hi > high + LEVEL_MM {
                return None;
            }
            let lo = lo.max(step);
            if lo < low - LEVEL_MM {
                own = Some(own.map_or(lo, |o| o.max(lo)));
            }
        }
        let own = own?;
        foot = Some(foot.map_or(own, |z: f64| z.max(own)));
    }
    foot
}

/// How far out from a wall's foot, mm, a floor beside it is looked for.
const BESIDE_FOOT: f64 = 0.02;

/// The highest of `edges` that is the foot of a wall: a flat floor looks up the tool axis beside it,
/// on the wall's air side, where the tool goes. Its height; `None` where no edge is one. The rim of
/// a step has its flat on the metal's side, and the part's lower outside edges have none looking up.
pub fn highest_foot(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, edges: &[String]) -> Option<f64> {
    let su = s.doc.manufacture.setup(setup)?;
    let f = frame_of(su, plane)?;
    let mut asked: std::collections::HashMap<&str, BodyQuery<'_>> = std::collections::HashMap::new();
    let mut foot = |reference: &String| {
        let (b, e) = locate(st, &su.part_bodies, reference, RefKind::Edge).ok()?;
        let q = asked.entry(b.name.as_str()).or_insert_with(|| BodyQuery::of(&b.body));
        let faces = q.edge_faces(e);
        let up = |face: usize| match true_shape::face_surface(&b.body, face) {
            Some(FaceSurface::Plane { normal, .. }) => f.dir_in(arr(normal.vec()))[2] > 1.0 - LEVEL,
            _ => false,
        };
        let floor = faces.iter().copied().find(|face| up(*face))?;
        let [t0, t1] = q.edge_interval(e)?;
        let (p, _) = q.edge_at(e, 0.5 * (t0 + t1))?;
        let beside = |face: &usize| {
            let n = q.face_uv(*face, p, 1e-3).and_then(|uv| q.face_normal(*face, uv))?;
            let level = f.dir_in(arr(n))[2];
            // Out from the wall along the floor.
            let out = unit(sub(arr(n), scale(f.z, level)), TINY)?;
            let [x, y, z] = add(arr(p), scale(out, BESIDE_FOOT));
            Some(q.face_contains(floor, Vec3::new(x, y, z), 0.1 * BESIDE_FOOT))
        };
        let is_foot = faces.iter().filter(|face| **face != floor).filter_map(beside).any(|on| on);
        is_foot.then(|| f.point_in(arr(p))[2])
    };
    edges.iter().filter_map(&mut foot).reduce(f64::max)
}

/// Whether `pts` lie on one straight line that isn't up the tool axis.
fn climbs_straight(pts: &[[f64; 3]]) -> bool {
    let (Some(first), Some(last)) = (pts.first(), pts.last()) else { return false };
    let Some(along) = unit(sub(*last, *first), TINY) else { return false };
    let off = |p: &[f64; 3]| {
        let c = cross(along, sub(*p, *first));
        dot(c, c)
    };
    along[2].abs() < 1.0 - LEVEL && pts.iter().all(|p| off(p) <= TINY * TINY)
}

/// [`edge_chain`]'s smooth chain through `edge`.
fn run_through(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize, level: bool) -> Chain {
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return Chain::one(edge) };
    run_by(&BodyQuery::of(&b.body), su, plane, b, edge, level)
}

/// [`run_through`] on the queries of the body.
fn run_by(q: &BodyQuery<'_>, su: &Setup, plane: Option<&Plane>, b: &ModelBody, edge: usize, level: bool) -> Chain {
    let all = b.edge_points();
    let Some(f) = frame_of(su, plane) else { return Chain::one(edge) };
    let range = |e: usize| edge_height_range(&b.body, e, &f).or_else(|| sampled_heights(&all, e, &f));
    let Some([lo0, hi0]) = range(edge) else { return Chain::one(edge) };
    if level && hi0 - lo0 > LEVEL_MM {
        return Chain::one(edge);
    }
    let ends_of = |e: usize| chain_ends(q, all.get(e).map(|(_, p)| p), e);
    // A whole circle goes nowhere, so the body's other edges aren't read for it: a plate has
    // hundreds of holes, each asked about by itself.
    if ends_of(edge).is_some_and(|c| c.comes_round()) {
        return Chain { closed: true, ..Chain::one(edge) };
    }
    let seam = |e: usize| {
        let mut fs = q.edge_faces(e);
        let n = fs.len();
        fs.sort_unstable();
        fs.dedup();
        n > fs.len()
    };
    let ends: Vec<Option<ChainEnds>> = (0..all.len())
        .map(|e| {
            if e != edge && seam(e) {
                return None;
            }
            let mut c = ends_of(e)?;
            if level {
                c.side = wall_side(q, e, &f);
            }
            Some(c)
        })
        .collect();
    let z0 = lo0;
    walk_chain(&ends, edge, |e| !level || range(e).is_some_and(|r| level_with(r, z0)))
}

/// Whether an edge whose height runs over `range` lies level with a chain started at height
/// `z0`: within [`LEVEL_MM`] of it end to end, so a run of nearly level edges can't drift
/// down a gentle slope one edge at a time (Verify Vera on #566).
#[must_use]
pub fn level_with(range: [f64; 2], z0: f64) -> bool {
    range.iter().all(|z| (z - z0).abs() <= LEVEL_MM)
}

/// For a loop of edges in order (`ends[i]` = the i-th edge's ends), whether the loop runs along
/// each from its end to its start: an edge runs backwards when its start is not where the edge
/// before it ended (the first is judged by where the second begins). `false` where an edge
/// can't be read.
fn loop_senses(ends: &[Option<ChainEnds>]) -> Vec<bool> {
    let near = |a: [f64; 3], b: [f64; 3]| dot(sub(a, b), sub(a, b)) <= JOIN_MM * JOIN_MM;
    let n = ends.len();
    let mut out = vec![false; n];
    for i in 0..n {
        let Some(e) = ends[i] else { continue };
        let prev = ends[(i + n - 1) % n];
        let next = ends[(i + 1) % n];
        out[i] = match (prev, next) {
            (Some(p), _) if i > 0 => {
                let ended = if out[i - 1] { p.at[0] } else { p.at[1] };
                !near(e.at[0], ended)
            }
            (_, Some(nx)) => near(e.at[0], nx.at[0]) || near(e.at[0], nx.at[1]),
            _ => false,
        };
    }
    out
}

/// Edge `edge` of `body`'s lowest and highest height along `plane`'s tool axis (in `setup`;
/// `None` = its WCS), mm, read from its exact curve ([`edge_height_range`]), from its sampled
/// points when that can't be read. For the pick list's words ("Loop 1: 4 edges at Z ...").
pub fn edge_height(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Option<[f64; 2]> {
    let (su, b) = (s.doc.manufacture.setup(setup)?, st.body(body)?);
    let f = frame_of(su, plane)?;
    edge_height_range(&b.body, edge, &f).or_else(|| sampled_heights(&b.edge_points(), edge, &f))
}

/// The height along `plane`'s tool axis (in `setup`; `None` = its WCS), mm, of flat face `face`
/// of `body` square to it (a floor, or a face looking away); `None` for any other face.
pub fn face_height(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> Option<f64> {
    let (su, b) = (s.doc.manufacture.setup(setup)?, st.body(body)?);
    let f = frame_of(su, plane)?;
    match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Plane { normal, point } if dot(arr(normal.vec()), f.z).abs() > 1.0 - LEVEL => Some(f.point_in(arr(point))[2]),
        _ => None,
    }
}

/// Steps along a curve that is neither a line nor a circle when finding its height range.
const HEIGHT_STEPS: usize = 256;

/// Edge `edge`'s lowest and highest height along `f`'s tool axis (mm), read from its exact curve:
/// a line at its ends, a circle at its ends and wherever it turns over inside its arc; any other
/// curve at [`HEIGHT_STEPS`] even steps along it (a sample). `None` when the curve can't be read.
fn edge_height_range(b: &solidcraft_kernel::Body, edge: usize, f: &Frame) -> Option<[f64; 2]> {
    use solidcraft_kernel::api::eval::CurveEval as _;
    use solidcraft_kernel::api::record::brep::Curve;
    let e = true_shape::edge_exact(b, edge)?;
    let c = solidcraft_kernel::record_curve(e.parameters()).ok()?;
    let [t0, t1] = e.interval;
    if !(t0.is_finite() && t1.is_finite() && t1 >= t0) {
        return None;
    }
    let mut ts = vec![t0, t1];
    match (&e.curve, &e.form) {
        (Curve::Line { .. }, None) => {}
        (Curve::Circle { frame, .. }, None) => {
            // Height along the arc: r (a cos t + b sin t), turning over where t = atan2(b, a) + k pi.
            let (a, b) = (f.dir_in(frame.x_axis)[2], f.dir_in(frame.y_axis)[2]);
            let turn = b.det_atan2(a);
            let pi = std::f64::consts::PI;
            let k0 = ((t0 - turn) / pi).floor();
            for k in 0..=4 {
                let t = turn + (k0 + f64::from(k)) * pi;
                if t > t0 && t < t1 {
                    ts.push(t);
                }
            }
        }
        _ => ts.extend((1..HEIGHT_STEPS).map(|k| t0 + (t1 - t0) * k as f64 / HEIGHT_STEPS as f64)),
    }
    let mut range: Option<[f64; 2]> = None;
    for t in ts {
        let z = f.point_in(arr(c.point(t)?))[2];
        range = Some(range.map_or([z, z], |[lo, hi]| [lo.min(z), hi.max(z)]));
    }
    range
}

/// Edge `edge`'s height range along `f`'s tool axis from its sampled points: for an edge whose
/// exact curve can't be read.
fn sampled_heights(all: &[(Vec<u32>, Vec<Vec3>)], edge: usize, f: &Frame) -> Option<[f64; 2]> {
    all.get(edge)?.1.iter().map(|p| f.point_in(arr(*p))[2]).fold(None, |r, z| Some(r.map_or([z, z], |[lo, hi]: [f64; 2]| [lo.min(z), hi.max(z)])))
}

/// How far a wall clicked for its loop may lean off the tool axis: 30 degrees, so it stands at
/// least 60 degrees from flat (Verify Vera on the picking plan). A face leaning further is a slope.
pub const WALL_DRAFT_MAX: f64 = std::f64::consts::FRAC_PI_6;

/// How far (radians) a wall's normal may lean either way off square to the tool axis and still
/// count as straight up and down, so either of its level edges is safe to follow.
const WALL_SQUARE: f64 = 1e-6;

/// Why a face clicked where an operation cuts along walls stands for no loop of edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotAWall {
    /// A floor the tool looks straight down on.
    Floor,
    /// A face looking away from the tool.
    Underside,
    /// Leaning more than [`WALL_DRAFT_MAX`] off the tool axis, or both ways at once.
    Slope,
    /// The edge to follow (lowest for a contour, highest for a chamfer) is not level.
    EdgeNotLevel,
    /// Level edges at that height lead round more than one loop: which one is meant is the
    /// person's to say by clicking an edge.
    TwoLoops,
}

/// The range `[lo, hi]` of angles (radians) between face `face`'s outward normal and `z`: proved
/// over the whole face when the kernel can, else from its exact surface (a plane, or a cylinder
/// along `z`), else from the kernel's flatness test.
fn normal_range(b: &solidcraft_kernel::Body, face: usize, z: [f64; 3]) -> Option<[f64; 2]> {
    if let Ok(Some(r)) = b.face_normal_angle_interval(face, Vec3::new(z[0], z[1], z[2])) {
        return Some(r);
    }
    let at = |n: [f64; 3]| {
        let a = dot(n, z).clamp(-1.0, 1.0).det_acos();
        Some([a, a])
    };
    match true_shape::face_surface(b, face) {
        Some(FaceSurface::Plane { normal, .. }) => at(arr(normal.vec())),
        Some(FaceSurface::Cylinder { axis, .. }) if dot(arr(axis.vec()), z).abs() > 1.0 - LEVEL => {
            Some([std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2])
        }
        Some(_) => None,
        None => match b.face_plane_normal(face) {
            Ok(Some(n)) => at(n.value),
            _ => None,
        },
    }
}

/// The loop of edges one click on wall `face` of `body` stands for (George, 2026-12-19: one wall
/// gives the whole loop), in `plane`'s frame (in `setup`; `None` = its WCS). A wall is a face
/// whose normal is sideways to the tool axis, leaning at most [`WALL_DRAFT_MAX`]. The edge taken
/// never lets the tool gouge the wall (Verify Vera): a chamfer (`chamfer`) and an overhanging
/// wall take the highest level edge, a straight or drafted-open wall the lowest; then that edge's
/// whole level loop as [`edge_loop`] goes round it. Why not, otherwise.
pub fn wall_click(
    st: &ModelState,
    s: &Session,
    setup: &str,
    plane: Option<&Plane>,
    body: &str,
    face: usize,
    chamfer: bool,
) -> std::result::Result<Vec<usize>, NotAWall> {
    use std::f64::consts::FRAC_PI_2;
    let (Some(su), Some(b)) = (s.doc.manufacture.setup(setup), st.body(body)) else { return Err(NotAWall::Slope) };
    let Some(f) = frame_of(su, plane) else { return Err(NotAWall::Slope) };
    let [lo, hi] = normal_range(&b.body, face, f.z).ok_or(NotAWall::Slope)?;
    if hi < FRAC_PI_2 - WALL_DRAFT_MAX {
        return Err(if hi < WALL_SQUARE { NotAWall::Floor } else { NotAWall::Slope });
    }
    if lo > FRAC_PI_2 + WALL_DRAFT_MAX {
        return Err(NotAWall::Underside);
    }
    let open = hi <= FRAC_PI_2 + WALL_SQUARE;
    let overhang = lo >= FRAC_PI_2 - WALL_SQUARE;
    if lo < FRAC_PI_2 - WALL_DRAFT_MAX || hi > FRAC_PI_2 + WALL_DRAFT_MAX || !(open || overhang) {
        return Err(NotAWall::Slope);
    }
    let top = chamfer || !open;
    let all = b.edge_points();
    let edges: Vec<usize> = b.body.topology().face_edge_loops(face).unwrap_or_default().iter().flatten().map(|(e, _)| *e as usize).collect();
    // Each edge's height range read exactly (Verify Vera on #551): an edge of the wall reaching
    // past the level edges (a dip in a curved bottom edge) leaves no level edge at the extreme,
    // while a side edge only touching it at its end leaves them there.
    let ranges: Vec<(usize, [f64; 2])> =
        edges.iter().filter_map(|e| edge_height_range(&b.body, *e, &f).or_else(|| sampled_heights(&all, *e, &f)).map(|r| (*e, r))).collect();
    let ends = ranges.iter().map(|(_, [lo, hi])| if top { *hi } else { *lo });
    let Some(extreme) = (if top { ends.reduce(f64::max) } else { ends.reduce(f64::min) }) else { return Err(NotAWall::EdgeNotLevel) };
    let at_extreme: Vec<usize> =
        ranges.iter().filter(|(_, [lo, hi])| hi - lo <= LEVEL_MM && (lo - extreme).abs() < LEVEL_MM).map(|(e, _)| *e).collect();
    let mut loops: Vec<Vec<usize>> = Vec::new();
    for e in at_extreme {
        let mut lp = edge_loop(st, s, setup, plane, body, e);
        let key = {
            let mut k = lp.clone();
            k.sort_unstable();
            k
        };
        if !loops.iter().any(|l| {
            let mut k = l.clone();
            k.sort_unstable();
            k == key
        }) {
            loops.push(std::mem::take(&mut lp));
        }
    }
    match loops.len() {
        0 => Err(NotAWall::EdgeNotLevel),
        1 => Ok(loops.remove(0)),
        _ => Err(NotAWall::TwoLoops),
    }
}

/// A chamfer already modelled on the part, as a 2D chamfer would cut it: `width` across the top,
/// `height` down the wall (mm), and `angle` the face's slope from the tool axis (radians), which a
/// chamfer mill's half angle must match.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChamferFace {
    pub width: f64,
    pub height: f64,
    pub angle: f64,
}

/// Face `face` of `body` read as a modelled chamfer against `plane` (in `setup`; `None` = its
/// WCS): a flat face sloped up toward the tool, or a cone round the tool axis (a hole's or a
/// boss's chamfer). `None` for any other face (George, 2026-12-07: pick a modelled chamfer).
pub fn chamfer_face(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> Option<ChamferFace> {
    let f = frame_of(s.doc.manufacture.setup(setup)?, plane)?;
    chamfer_at(st.body(body)?, &f, face).map(|(c, _)| c)
}

/// [`chamfer_face`] in frame `f`, with the height of its lower (wall) side.
fn chamfer_at(b: &solidcraft_doc::ModelBody, f: &Frame, face: usize) -> Option<(ChamferFace, f64)> {
    let angle = match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Plane { normal, .. } => {
            let c = dot(arr(normal.vec()), f.z);
            if !(c > LEVEL && c < 1.0 - LEVEL) {
                return None;
            }
            c.clamp(-1.0, 1.0).asin()
        }
        FaceSurface::Cone { axis, half_angle, .. } if dot(arr(axis.vec()), f.z).abs() > 1.0 - LEVEL => {
            if !faces_tool(b, f, face) {
                return None;
            }
            half_angle
        }
        _ => return None,
    };
    if !(angle.is_finite() && angle > LEVEL && angle < std::f64::consts::FRAC_PI_2 - LEVEL) {
        return None;
    }
    let all = b.edge_points();
    let heights: Vec<f64> = b
        .body
        .topology()
        .face_edge_loops(face)
        .unwrap_or_default()
        .iter()
        .flatten()
        .filter_map(|(e, _)| all.get(*e as usize))
        .flat_map(|(_, pts)| pts.iter().map(|p| f.point_in(arr(*p))[2]))
        .collect();
    let low = heights.iter().copied().fold(f64::INFINITY, f64::min);
    let high = heights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let height = high - low;
    if !(height.is_finite() && height > TINY) {
        return None;
    }
    Some((ChamferFace { width: height * angle.det_tan(), height, angle }, low))
}

/// Whether every point of face `face` has an outward normal with a part along the tool axis
/// (frame `f`'s Z), so a tool coming down that axis can reach it: a countersink or a boss's top
/// chamfer, never the underside of a lip (Vera, #237). Proved over the whole face when the kernel
/// can; else read at a point on the face's boundary.
fn faces_tool(b: &solidcraft_doc::ModelBody, f: &Frame, face: usize) -> bool {
    let z = Vec3::new(f.z[0], f.z[1], f.z[2]);
    if let Ok(Some([_, hi])) = b.body.face_normal_angle_interval(face, z) {
        return hi < std::f64::consts::FRAC_PI_2 - LEVEL;
    }
    let all = b.edge_points();
    let Some(p) = b
        .body
        .topology()
        .face_edge_loops(face)
        .unwrap_or_default()
        .iter()
        .flatten()
        .filter_map(|(e, _)| all.get(*e as usize))
        .find_map(|(_, pts)| pts.get(pts.len() / 2).copied())
    else {
        return false;
    };
    matches!(b.body.face_normal_at(face, p), Ok(Some(n)) if dot(arr(n), f.z) > LEVEL)
}

/// The wall-side edges of the modelled chamfer face `face` is part of (George, 2026-12-07): the
/// level edges along its lower side, across every neighbouring face of the same chamfer (the
/// same slope and height), which a 2D chamfer follows as the sharp edge the chamfer replaced.
/// With the chamfer's size. `None` when `face` is no chamfer.
pub fn chamfer_edges(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> Option<(Vec<usize>, ChamferFace)> {
    let f = frame_of(s.doc.manufacture.setup(setup)?, plane)?;
    let b = st.body(body)?;
    let (first, low) = chamfer_at(b, &f, face)?;
    let same = |g: usize| {
        chamfer_at(b, &f, g).is_some_and(|(c, l)| {
            (c.angle - first.angle).abs() <= SAME_ANGLE && (l - low).abs() <= LEVEL_MM && (c.height - first.height).abs() <= LEVEL_MM
        })
    };
    let all = b.edge_points();
    let topology = b.body.topology();
    let (mut seen, mut queue, mut edges) = (vec![face], vec![face], Vec::new());
    while let Some(at) = queue.pop() {
        for (e, _) in topology.face_edge_loops(at).unwrap_or_default().into_iter().flatten() {
            let e = e as usize;
            let Some((faces, pts)) = all.get(e) else { continue };
            for g in faces.iter().map(|g| *g as usize).filter(|g| *g != at) {
                if seen.contains(&g) {
                    continue;
                }
                if same(g) {
                    seen.push(g);
                    queue.push(g);
                } else if !pts.is_empty() && pts.iter().all(|p| (f.point_in(arr(*p))[2] - low).abs() <= LEVEL_MM) && !edges.contains(&e) {
                    edges.push(e);
                }
            }
        }
        if seen.len() > MAX_CHAMFER_FACES {
            return None;
        }
    }
    edges.sort_unstable();
    (!edges.is_empty()).then_some((edges, first))
}

/// The countersink modelled at a hole a drilling picks (Vera, 2026-12-07): a cone chamfer
/// facing the tool beside the hole's wall face `face`, or beside the hole's top edge `edge`,
/// with its size (its `width` is measured out from the wall, as a drill's hole chamfer width is).
/// `None` when no such chamfer is there.
pub fn hole_countersink(
    st: &ModelState,
    s: &Session,
    setup: &str,
    plane: Option<&Plane>,
    body: &str,
    face: Option<usize>,
    edge: Option<usize>,
) -> Option<ChamferFace> {
    let f = frame_of(s.doc.manufacture.setup(setup)?, plane)?;
    let b = st.body(body)?;
    let all = b.edge_points();
    let mut beside: Vec<usize> = Vec::new();
    if let Some((faces, _)) = edge.and_then(|e| all.get(e)) {
        beside.extend(faces.iter().map(|g| *g as usize));
    }
    if let Some(face) = face {
        for (e, _) in b.body.topology().face_edge_loops(face).unwrap_or_default().into_iter().flatten() {
            if let Some((faces, _)) = all.get(e as usize) {
                beside.extend(faces.iter().map(|g| *g as usize).filter(|g| *g != face));
            }
        }
    }
    beside.into_iter().find_map(|g| {
        let cone = matches!(true_shape::face_surface(&b.body, g), Some(FaceSurface::Cone { .. }));
        if cone { chamfer_at(b, &f, g).map(|(c, _)| c) } else { None }
    })
}

/// What a 2D chamfer of a hole goes round ([`hole_top`]).
#[derive(Clone, Debug, PartialEq)]
pub struct HoleTop {
    /// The edges of its loop.
    pub edges: Vec<usize>,
    /// The chamfer already modelled there.
    pub modelled: Option<ChamferFace>,
}

/// The edges at the top of the hole whose round wall is `face` of `body`, as `plane`'s tool comes to
/// it (in `setup`; `None` = its WCS). `None` where they are not at one height, or metal over the hole
/// shuts it to the tool: one drilled from the other side.
pub fn hole_top(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, face: usize) -> Option<HoleTop> {
    let edges = wall_click(st, s, setup, plane, body, face, true).ok()?;
    let b = st.body(body)?;
    let all = b.edge_points();
    let wall = whole_wall(b, face);
    let under = |g: usize| face_tilt(st, s, setup, plane, body, g).is_some_and(|t| t > std::f64::consts::FRAC_PI_2 + WALL_SQUARE);
    let beside = |e: &usize| all.get(*e).into_iter().flat_map(|(faces, _)| faces.iter().map(|g| *g as usize)).filter(|g| !wall.contains(g));
    if edges.iter().flat_map(beside).any(under) {
        return None;
    }
    let modelled = edges.iter().find_map(|e| hole_countersink(st, s, setup, plane, body, None, Some(*e)));
    Some(HoleTop { edges, modelled })
}

/// The round wall of the hole whose modelled countersink is at face `face`, or beside edge `edge`
/// (its wide rim): from above the countersink is what there is to click. `None` when there is no
/// countersink there, or it goes round a boss, or no round wall along the tool axis is under it.
pub fn countersunk_wall(
    st: &ModelState,
    s: &Session,
    setup: &str,
    plane: Option<&Plane>,
    body: &str,
    face: Option<usize>,
    edge: Option<usize>,
) -> Option<usize> {
    let b = st.body(body)?;
    let all = b.edge_points();
    let beside = |e: usize| all.get(e).into_iter().flat_map(|(faces, _)| faces.iter().map(|g| *g as usize));
    let cone = |g: &usize| matches!(true_shape::face_surface(&b.body, *g), Some(FaceSurface::Cone { .. }));
    let sunk = face.into_iter().chain(edge.into_iter().flat_map(beside)).find(cone)?;
    let (low, _) = chamfer_edges(st, s, setup, plane, body, sunk)?;
    let wall = low.into_iter().flat_map(beside).find(|g| face_level(st, s, setup, plane, body, *g) == FaceLevel::Along)?;
    let Some(FaceSurface::Cylinder { origin, axis, radius }) = true_shape::face_surface(&b.body, wall) else { return None };
    // A hole's opens out over its wall; a boss's goes in.
    let out = |p: &Vec3| {
        let v = flatten(sub(arr(*p), arr(origin)), arr(axis.vec()));
        dot(v, v).sqrt() - radius
    };
    let rims = b.body.topology().face_edge_loops(sunk).unwrap_or_default();
    let widest = rims.iter().flatten().filter_map(|(e, _)| all.get(*e as usize)).flat_map(|(_, pts)| pts.iter().map(out)).fold(0.0, f64::max);
    (widest > LEVEL_MM).then_some(wall)
}

/// [`chamfer_edges`] for a click on edge `edge`: the chamfer chain of a modelled chamfer face
/// beside it, when the edge is on that chain's wall side.
pub fn chamfer_of_edge(
    st: &ModelState,
    s: &Session,
    setup: &str,
    plane: Option<&Plane>,
    body: &str,
    edge: usize,
) -> Option<(Vec<usize>, ChamferFace)> {
    let b = st.body(body)?;
    let all = b.edge_points();
    let (faces, _) = all.get(edge)?;
    faces.iter().find_map(|f| chamfer_edges(st, s, setup, plane, body, *f as usize).filter(|(edges, _)| edges.contains(&edge)))
}

/// The plane a flat face gives in the setup's WCS: Z its outward normal, the WCS origin moved
/// onto it along Z, X from `x_edge` or the WCS X (else Y) laid into the plane, turned round by
/// `flip`.
fn plane_of_face(st: &ModelState, setup: &Setup, face: &str, x_edge: Option<&str>, flip: bool) -> std::result::Result<Plane, String> {
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let (b, index) = locate(st, &setup.part_bodies, face, RefKind::Face)?;
    let Some(FaceSurface::Plane { normal, point }) = true_shape::direction_surface(&b.body, index).map_err(|e| format!("`{face}`: {e}"))? else {
        return Err(format!("`{face}` is not a flat face: the tool axis is taken square to a flat face"));
    };
    let n = arr(normal.vec());
    let z = unit([dot(n, wcs.x), dot(n, wcs.y), dot(n, wcs.z)], TINY).ok_or_else(|| format!("`{face}` has no normal"))?;
    let on = wcs.point_in(arr(point));
    let origin = scale(z, dot(on, z));
    let x = x_across(st, setup, &wcs, z, x_edge, flip)?;
    Ok((tidy(origin), tidy(x), tidy(z)))
}

/// The plane's X for the tool axis `z` (WCS): along `x_edge`, or the WCS X (else Y) laid into the
/// plane, turned round by `flip`.
fn x_across(st: &ModelState, setup: &Setup, wcs: &Frame, z: [f64; 3], x_edge: Option<&str>, flip: bool) -> std::result::Result<[f64; 3], String> {
    let x = match x_edge {
        Some(edge) => {
            let (eb, ei) = locate(st, &setup.part_bodies, edge, RefKind::Edge)?;
            let all = eb.edge_points();
            let pts: Vec<[f64; 3]> = all.get(ei).map(|(_, p)| p.iter().map(|q| wcs.point_in(arr(*q))).collect()).unwrap_or_default();
            let (Some(a), Some(e)) = (pts.first().copied(), pts.last().copied()) else {
                return Err(format!("`{edge}`: the edge could not be read"));
            };
            let along = sub(e, a);
            let l = dot(along, along).sqrt();
            if !(l > TINY) || pts.iter().any(|p| dot(cross(sub(*p, a), along), cross(sub(*p, a), along)).sqrt() / l > TINY) {
                return Err(format!("`{edge}` is not a straight edge: X is taken along a straight edge"));
            }
            unit(flatten(along, z), TINY * l.max(1.0))
                .ok_or_else(|| format!("`{edge}` runs along the tool axis: pick an edge that crosses it for X"))?
        }
        None => match unit(flatten([1.0, 0.0, 0.0], z), TINY) {
            Some(x) => x,
            None => unit(flatten([0.0, 1.0, 0.0], z), TINY).ok_or("the tool axis could not be read")?,
        },
    };
    Ok(if flip { scale(x, -1.0) } else { x })
}

/// The table's kinematics that typed rotary angles are read by: the setup's machine's, or the
/// shop's usual B and C trunnion where the setup names none. `None` on a machine that has no two
/// rotary table axes to type.
fn turned_by(machine: Option<&Machine>) -> Option<TableTable> {
    match machine {
        Some(m) => TableTable::new(m, WorkOffset::default()).ok(),
        None => TableTable::new(&solidcraft_cam_kinematics::umc_750(), WorkOffset::default()).ok(),
    }
}

/// The addresses of the rotary axes a tool axis can be typed by in `setup`, in the order
/// `cam.work_plane` takes their `angles`: B and C on the shop's trunnions. `None` where there is
/// nothing to type.
#[must_use]
pub fn rotary_addresses(m: &solidcraft_doc::manufacture::Manufacture, setup: &str) -> Option<[char; 2]> {
    let machine = m.setup(setup)?.machine.as_deref();
    let machine = machine.and_then(|id| m.machines.iter().find(|x| x.id == id));
    match turned_by(machine)?.addresses().as_slice() {
        [.., a, b] => Some([*a, *b]),
        _ => None,
    }
}

/// The plane with the tool where the machine's rotaries at `angles` (degrees) put it: Z that tool
/// axis, the origin the WCS origin, X as for a face.
fn plane_at_angles(
    st: &ModelState,
    setup: &Setup,
    machine: Option<&Machine>,
    angles: [f64; 2],
    x_edge: Option<&str>,
    flip: bool,
) -> std::result::Result<Plane, String> {
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let kin = turned_by(machine).ok_or("this machine has no two rotary axes to set the tool axis by: pick a flat face")?;
    if angles.iter().any(|a| !a.is_finite()) {
        return Err("an angle is not a number".into());
    }
    let axis = kin.tool_axis_at(&angles.map(f64::to_radians)).map_err(|e| e.to_string())?;
    let z = tidy(unit(axis, TINY).ok_or("the tool axis could not be read")?);
    let x = x_across(st, setup, &wcs, z, x_edge, flip)?;
    Ok(([0.0; 3], tidy(x), z))
}

/// Degrees, rounded to a thousandth, for messages.
fn deg(r: f64) -> String {
    format!("{:.3}", r.to_degrees()).trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Where `machine` turns the part for `plane` (WCS): the rotary positions and a note on what
/// was not checked, or why it can't (`Err`, in words). The WCS is taken square to the table at
/// the all-zero pose (the usual probed G54).
/// Why a tool axis pointing down is refused where no machine model says otherwise.
const DOWN: &str = "this tool axis points down: no tool reaches a face from below. Give the setup a five-axis machine that tilts that far, or set up the part the other way up";

pub(super) fn reach(machine: &Machine, (origin, x, z): Plane) -> std::result::Result<(Vec<RotaryPosition>, Option<String>), String> {
    if machine.table_axes.is_empty() && machine.head_axes.iter().all(|a| a.kind == solidcraft_doc::manufacture::model::AxisKind::Linear) {
        if dot(z, [0.0, 0.0, 1.0]) > 1.0 - LEVEL {
            return Ok((Vec::new(), None));
        }
        return Err(format!(
            "{} has no rotary axes, so the tool can only point along the setup's Z: use the setup's WCS, or set up the part on this face",
            machine.name
        ));
    }
    let kin = match TableTable::new(machine, WorkOffset::default()) {
        Ok(k) => k,
        // Not a machine we can model: the limits go unchecked, but a tool pointing down is
        // still refused, as with no machine.
        Err(_) if z[2] < -LEVEL => return Err(DOWN.to_string()),
        Err(e) => return Ok((Vec::new(), Some(format!("not checked against {}: {e}", machine.name)))),
    };
    let addresses = kin.addresses();
    let rotaries = &addresses[addresses.len().saturating_sub(2)..];
    match kin.tilted_plane(origin, x, z, None) {
        Ok(tilted) => Ok((
            rotaries
                .iter()
                .zip(&tilted.angles)
                .map(|(a, r)| RotaryPosition { address: a.to_string(), degrees: (r.to_degrees() * 1000.0).round() / 1000.0 })
                .collect(),
            None,
        )),
        Err(KinematicsError::OutOfLimits { solutions, .. }) => {
            let tried: Vec<String> =
                solutions.iter().map(|s| rotaries.iter().zip(s).map(|(a, r)| format!("{a}{}", deg(*r))).collect::<Vec<_>>().join(" ")).collect();
            Err(format!("{} can't reach this tool axis: it needs {}, outside the rotary limits", machine.name, tried.join(" or ")))
        }
        Err(KinematicsError::Unreachable { .. }) => Err(format!("{} can't turn the part to this tool axis", machine.name)),
        Err(e) => Err(format!("{}: {e}", machine.name)),
    }
}

fn work_plane(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.work_plane";
    let r: CamWorkPlaneParams = crate::schema::read(CMD, p)?;
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?.clone();
    let machine = setup.machine.as_ref().and_then(|id| s.doc.manufacture.machines.iter().find(|m| &m.id == id)).cloned();
    let (origin, x_axis, z_axis) = match (&r.face, &r.angles, &r.plane) {
        (Some(face), None, None) => {
            let st = s.world_state()?;
            plane_of_face(&st, &setup, face, r.x_edge.as_deref(), r.flip.unwrap_or(false)).map_err(|e| bad(CMD, e))?
        }
        (None, Some(angles), None) => {
            let st = s.world_state()?;
            plane_at_angles(&st, &setup, machine.as_ref(), *angles, r.x_edge.as_deref(), r.flip.unwrap_or(false)).map_err(|e| bad(CMD, e))?
        }
        (None, None, Some(pl)) => {
            if r.x_edge.is_some() || r.flip.is_some() {
                return Err(bad(CMD, "`x_edge` and `flip` go with `face` or `angles`"));
            }
            Frame::new(pl.origin, pl.x_axis, pl.z_axis).map_err(|e| bad(CMD, e))?;
            let z = unit(pl.z_axis, TINY).ok_or_else(|| bad(CMD, "the plane's Z axis has no length"))?;
            let x = unit(pl.x_axis, TINY).ok_or_else(|| bad(CMD, "the plane's X axis has no length"))?;
            (pl.origin, x, z)
        }
        _ => return Err(bad(CMD, "give exactly one of `face`, `angles` and `plane`")),
    };
    // A plane the machine can't turn to is still given, with why (George's go-through rule,
    // 2026-12-08: the programmer decides; the setup's machine may still change, and Post leaves
    // out an operation it can't turn to, with a red warning). Only unusable input is refused.
    let reached = match &machine {
        Some(m) => reach(m, (origin, x_axis, z_axis)),
        None if z_axis[2] < -LEVEL => Err(DOWN.to_string()),
        None => Ok((Vec::new(), Some("the setup has no machine, so its rotary limits were not checked".to_string()))),
    };
    let (rotary, note, reachable) = match reached {
        Ok((rotary, note)) => (rotary, note, true),
        Err(why) => (Vec::new(), Some(why), false),
    };
    Ok(json!(WorkPlaneResult { origin, x_axis, z_axis, rotary, note, reachable }))
}

#[cfg(test)]
#[path = "manufacture_plane_tests.rs"]
mod tests;
