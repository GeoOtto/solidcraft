//! 3+2 work planes for the operation forms: `cam.work_plane` makes one from a picked flat face
//! (the tool along its outward normal) and checks that the setup's machine can turn the part to
//! it, and the helpers here place points and pick rays in a work plane and say which faces and
//! edges sit level to it, so the form never does geometry maths itself.
//!
//! A work plane is given in the setup's WCS, as `OperationKind::Positional` stores it: origin,
//! X axis and Z axis (the tool axis, from the tip to the spindle). `None` is the WCS itself.

use serde_json::{Value, json};

use solidcraft_cam_kinematics::{KinematicsError, TableTable, WorkOffset};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Machine, Setup};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel_api::Vec3;

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, RefKind, locate};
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
    .params("setup: id; face?: flat face ref (tool along its outward normal); x_edge?: straight edge ref for X; flip?: bool (turn X round); plane?: {origin, x_axis, z_axis} to check; exactly one of face and plane → origin, x_axis, z_axis (WCS), rotary [{address, degrees}], note? (refused when the setup's machine can't reach it)")];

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
fn frame_of(setup: &Setup, plane: Option<&Plane>) -> Option<Frame> {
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
    match solidcraft_kernel::face_surface(&b.body, face) {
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
    match solidcraft_kernel::face_surface(&b.body, face)? {
        FaceSurface::Plane { normal, .. } => Some(dot(arr(normal.vec()), f.z).clamp(-1.0, 1.0).acos()),
        _ => None,
    }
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
            if let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, face)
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

/// Whether face `face` of `body` is flat with its normal square to `z` (within [`WALL_LEAN`]
/// and the kernel's proved bound). A plane is read as such; a face whose surface is not a plane
/// but is flat (an imported part's flat side kept as a spline: Bill, 2026-12-16, a closed slot's
/// straight wall on 2-10865 picked nothing) by the kernel's own flatness test and normal.
pub fn flat_wall(body: &solidcraft_kernel::Body, face: usize, z: [f64; 3]) -> bool {
    match solidcraft_kernel::face_surface(body, face) {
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
    let all = b.body.edge_faces_and_points();
    let Some((_, pts)) = all.get(edge) else { return false };
    let heights: Vec<f64> = pts.iter().map(|p| f.point_in(arr(*p))[2]).collect();
    match heights.first() {
        Some(h0) => heights.iter().all(|h| (h - h0).abs() <= LEVEL_MM),
        None => false,
    }
}

/// The edges one click on contour edge `edge` stands for: the whole loop it lies in, round a
/// face beside it (the face the tool looks at first), when every edge of that loop lies level
/// to the plane; else the edge alone. Alt-click asks for the edge alone and skips this.
pub fn edge_loop(st: &ModelState, s: &Session, setup: &str, plane: Option<&Plane>, body: &str, edge: usize) -> Vec<usize> {
    let Some(b) = st.body(body) else { return vec![edge] };
    let all = b.body.edge_faces_and_points();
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
        let a = dot(n, z).clamp(-1.0, 1.0).acos();
        Some([a, a])
    };
    match solidcraft_kernel::face_surface(b, face) {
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
    let all = b.body.edge_faces_and_points();
    let edges: Vec<usize> = b.body.topology().face_edge_loops(face).unwrap_or_default().iter().flatten().map(|(e, _)| *e as usize).collect();
    let height = |e: usize| -> Vec<f64> { all.get(e).map(|(_, pts)| pts.iter().map(|p| f.point_in(arr(*p))[2]).collect()).unwrap_or_default() };
    let heights = edges.iter().flat_map(|e| height(*e));
    let Some(extreme) = (if top { heights.reduce(f64::max) } else { heights.reduce(f64::min) }) else { return Err(NotAWall::EdgeNotLevel) };
    let at_extreme: Vec<usize> = edges
        .iter()
        .copied()
        .filter(|e| edge_is_level(st, s, setup, plane, body, *e) && height(*e).first().is_some_and(|h| (h - extreme).abs() < LEVEL_MM))
        .collect();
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
    let angle = match solidcraft_kernel::face_surface(&b.body, face)? {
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
    let all = b.body.edge_faces_and_points();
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
    Some((ChamferFace { width: height * angle.tan(), height, angle }, low))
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
    let all = b.body.edge_faces_and_points();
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
    let all = b.body.edge_faces_and_points();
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
    let all = b.body.edge_faces_and_points();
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
        let cone = matches!(solidcraft_kernel::face_surface(&b.body, g), Some(FaceSurface::Cone { .. }));
        if cone { chamfer_at(b, &f, g).map(|(c, _)| c) } else { None }
    })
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
    let all = b.body.edge_faces_and_points();
    let (faces, _) = all.get(edge)?;
    faces.iter().find_map(|f| chamfer_edges(st, s, setup, plane, body, *f as usize).filter(|(edges, _)| edges.contains(&edge)))
}

/// The plane a flat face gives in the setup's WCS: Z its outward normal, the WCS origin moved
/// onto it along Z, X from `x_edge` or the WCS X (else Y) laid into the plane, turned round by
/// `flip`.
fn plane_of_face(st: &ModelState, setup: &Setup, face: &str, x_edge: Option<&str>, flip: bool) -> std::result::Result<Plane, String> {
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let (b, index) = locate(st, &setup.part_bodies, face, RefKind::Face)?;
    let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, index) else {
        return Err(format!("`{face}` is not a flat face: the tool axis is taken square to a flat face"));
    };
    let n = arr(normal.vec());
    let z = unit([dot(n, wcs.x), dot(n, wcs.y), dot(n, wcs.z)], TINY).ok_or_else(|| format!("`{face}` has no normal"))?;
    let on = wcs.point_in(arr(point));
    let origin = scale(z, dot(on, z));
    let x = match x_edge {
        Some(edge) => {
            let (eb, ei) = locate(st, &setup.part_bodies, edge, RefKind::Edge)?;
            let all = eb.body.edge_faces_and_points();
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
            None => unit(flatten([0.0, 1.0, 0.0], z), TINY).ok_or("the face's normal could not be read")?,
        },
    };
    let x = if flip { scale(x, -1.0) } else { x };
    Ok((tidy(origin), tidy(x), tidy(z)))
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

fn reach(machine: &Machine, (origin, x, z): Plane) -> std::result::Result<(Vec<RotaryPosition>, Option<String>), String> {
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
    let (origin, x_axis, z_axis) = match (&r.face, &r.plane) {
        (Some(face), None) => {
            let st = s.world_state()?;
            plane_of_face(&st, &setup, face, r.x_edge.as_deref(), r.flip.unwrap_or(false)).map_err(|e| bad(CMD, e))?
        }
        (None, Some(pl)) => {
            if r.x_edge.is_some() || r.flip.is_some() {
                return Err(bad(CMD, "`x_edge` and `flip` go with `face`"));
            }
            Frame::new(pl.origin, pl.x_axis, pl.z_axis).map_err(|e| bad(CMD, e))?;
            let z = unit(pl.z_axis, TINY).ok_or_else(|| bad(CMD, "the plane's Z axis has no length"))?;
            let x = unit(pl.x_axis, TINY).ok_or_else(|| bad(CMD, "the plane's X axis has no length"))?;
            (pl.origin, x, z)
        }
        _ => return Err(bad(CMD, "give exactly one of `face` and `plane`")),
    };
    let machine = setup.machine.as_ref().and_then(|id| s.doc.manufacture.machines.iter().find(|m| &m.id == id));
    // A plane the machine can't turn to is still given, with why (George's go-through rule,
    // 2026-12-08: the programmer decides; the setup's machine may still change, and Post leaves
    // out an operation it can't turn to, with a red warning). Only unusable input is refused.
    let reached = match machine {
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
