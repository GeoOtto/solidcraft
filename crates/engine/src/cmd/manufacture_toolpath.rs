//! Toolpath commands: `cam.operation.generate` makes the toolpaths of the machining program's
//! operations with the 2.5D strategies (`solidcraft-cam-toolpath`), `cam.toolpath` reads one back
//! with its figures, and `cam.geometry.measure` gives the heights of the faces, edges and holes
//! an operation names, in a setup's WCS, so a form can fill its defaults.
//!
//! Toolpaths are not saved: they live in this session's toolpath store, each kept with what it
//! was made from (the operation, its tool, its setup and the exact shapes of the bodies it read),
//! and are made again only when one of those changes. Undoing an edit brings the earlier
//! toolpath back without generating it again.
//!
//! Every decision reads exact geometry: faces, planes and cylinders from the B-rep, regions from
//! `kernel-api`'s [`Regions`]. The display paths ([`shown_toolpaths`]) are only for drawing.
//!
//! Geometry references (the strings in a strategy's `faces`, `edges` and `holes`) are
//! `<body>::<name>`, split at the last `::` ([`parse_geometry_ref`]), the name being the face's
//! name as `naming::face_names` gives it, or the edge's as `naming::edge_names` gives it. A
//! bare name is looked up on the setup's part bodies and refused when more than one has it. A
//! hole is named by its cylindrical wall face.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use solidcraft_cam_toolpath::{Geometry, Hole, Loop2, Region2, Seg2, Vec2, resolve};
use solidcraft_doc::manufacture::model::{Finding, FindingKind, Operation, OperationKind, Setup, Stock, Strategy, Tool, Toolpath, Wcs};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::{Body, FaceSurface, Solidcore};
use solidcraft_kernel_api::Vec3;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_toolpath::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const GENERATE: TypedContract<GenerateParams> = TypedContract::new();
const TOOLPATH: TypedContract<ToolpathParams> = TypedContract::new();
const MEASURE: TypedContract<MeasureParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.operation.generate", "Generate Toolpath", crate::checked!("cam.operation.generate", generate))
        .contract(&GENERATE)
        .output(output_schema_for::<GenerateResult>)
        .noundo()
        .read_only()
        .params("operation?: id; setup?: id (every operation not suppressed); exactly one → generated: [{operation, reused, stats}], failed: [{operation, error}] (a setup only)"),
    CommandSpec::new("cam.toolpath", "Toolpath", crate::checked!("cam.toolpath", toolpath))
        .contract(&TOOLPATH)
        .output(output_schema_for::<ToolpathResult>)
        .noundo()
        .read_only()
        .params("operation: id; moves?: bool (true) → operation, stats {moves, cutting_length, rapid_length, holes, feed_time_s, z_min, z_max}, toolpath (refused until generated, or once what it was made from changed)"),
    CommandSpec::new("cam.geometry.measure", "Measure Machining Geometry", crate::checked!("cam.geometry.measure", measure))
        .contract(&MEASURE)
        .output(output_schema_for::<MeasureResult>)
        .noundo()
        .read_only()
        .params("setup: id; refs: [\"<body>::<face or edge name>\" or a bare name on the part bodies] → items [{ref, kind: plane|cylinder|edge|other, z_min, z_max, diameter?}], part_top, stock_top, stock_bottom (mm in the setup's WCS)"),
];

// ---------------------------------------------------------------------------------------------
// Geometry references

/// A geometry reference split into its body (when it names one) and the face or edge name:
/// `"Body1::F5:top"` → `(Some("Body1"), "F5:top")`, `"F5:top"` → `(None, "F5:top")`. Split at the
/// last `::`, since persistent names never hold one and body names might.
pub fn parse_geometry_ref(s: &str) -> (Option<&str>, &str) {
    match s.rfind("::") {
        Some(i) => (Some(&s[..i]), &s[i + 2..]),
        None => (None, s),
    }
}

/// The reference [`parse_geometry_ref`] reads back as `body` and `name`.
pub fn format_geometry_ref(body: &str, name: &str) -> String {
    format!("{body}::{name}")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefKind {
    Face,
    Edge,
}

/// The body and the face or edge index a reference names. Bare names are looked up on `bodies`.
pub(crate) fn locate<'a>(
    st: &'a ModelState,
    bodies: &[String],
    reference: &str,
    kind: RefKind,
) -> std::result::Result<(&'a ModelBody, usize), String> {
    let (body, name) = parse_geometry_ref(reference);
    if name.is_empty() {
        return Err(format!("`{reference}` names no face or edge"));
    }
    let index_on = |b: &ModelBody| -> Option<usize> {
        if b.body.is_mesh() {
            return None;
        }
        match kind {
            RefKind::Face => solidcraft_doc::naming::face_names(b).iter().position(|n| n == name),
            RefKind::Edge => solidcraft_doc::naming::edge_names(b).iter().position(|n| n == name),
        }
    };
    let what = if kind == RefKind::Face { "face" } else { "edge" };
    if let Some(body) = body {
        let b = st.body(body).ok_or_else(|| format!("`{reference}`: no body named {body:?}"))?;
        if b.body.is_mesh() {
            return Err(format!("`{reference}`: body {body:?} is a mesh, which has no exact faces to machine"));
        }
        return index_on(b).map(|i| (b, i)).ok_or_else(|| format!("`{reference}`: body {body:?} has no {what} named {name:?}"));
    }
    let mut found = None;
    for b in bodies.iter().filter_map(|n| st.body(n)) {
        if let Some(i) = index_on(b) {
            if let Some((other, _)) = found {
                let other: &ModelBody = other;
                return Err(format!(
                    "`{reference}` is a {what} of both {:?} and {:?}: name the body as `{}`",
                    other.name,
                    b.name,
                    format_geometry_ref(&b.name, name)
                ));
            }
            found = Some((b, i));
        }
    }
    found.ok_or_else(|| format!("no part body of the setup has a {what} named {name:?}"))
}

// ---------------------------------------------------------------------------------------------
// Frames

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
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
fn len(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: [f64; 3]) -> Option<[f64; 3]> {
    let l = len(a);
    (l.is_finite() && l > 1e-12).then(|| scale(a, 1.0 / l))
}
fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// An orthonormal frame in design coordinates: the setup's WCS, or a 3+2 work plane in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub(crate) origin: [f64; 3],
    pub(crate) x: [f64; 3],
    pub(crate) y: [f64; 3],
    pub(crate) z: [f64; 3],
}

impl Frame {
    pub(crate) fn new(origin: [f64; 3], x: [f64; 3], z: [f64; 3]) -> std::result::Result<Frame, String> {
        let z = unit(z).ok_or("the frame's Z axis has no length")?;
        let x = unit(x).ok_or("the frame's X axis has no length")?;
        if dot(x, z).abs() > 1e-6 || origin.iter().any(|c| !c.is_finite()) {
            return Err("the frame's X and Z axes are not at right angles".into());
        }
        Ok(Frame { origin, x, y: cross(z, x), z })
    }

    pub(crate) fn of_wcs(w: &Wcs) -> std::result::Result<Frame, String> {
        Frame::new(w.origin, w.x_axis, w.z_axis)
    }

    /// The frame an operation's toolpath is in: the WCS, or its work plane given in the WCS.
    fn of_operation(w: &Wcs, op: &Operation) -> std::result::Result<Frame, String> {
        let wcs = Frame::of_wcs(w)?;
        match &op.kind {
            OperationKind::Positional { origin, x_axis, z_axis, .. } => {
                Frame::new(wcs.point_out(*origin), wcs.dir_out(*x_axis), wcs.dir_out(*z_axis))
            }
            _ => Ok(wcs),
        }
    }

    /// A design point in this frame's coordinates.
    pub(crate) fn point_in(&self, p: [f64; 3]) -> [f64; 3] {
        let d = sub(p, self.origin);
        [dot(d, self.x), dot(d, self.y), dot(d, self.z)]
    }

    /// A point in this frame's coordinates in design coordinates.
    pub(crate) fn point_out(&self, p: [f64; 3]) -> [f64; 3] {
        add(self.origin, self.dir_out(p))
    }

    pub(crate) fn dir_out(&self, d: [f64; 3]) -> [f64; 3] {
        add(add(scale(self.x, d[0]), scale(self.y, d[1])), scale(self.z, d[2]))
    }

    fn height(&self, p: Vec3) -> f64 {
        self.point_in(arr(p))[2]
    }

    fn plane_at(&self, z: f64) -> std::result::Result<solidcraft_kernel_api::Plane, String> {
        resolve::frame_plane(self.origin, self.x, self.z, z).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// Resolving what an operation cuts

/// The points of the edges bounding `face` of `body`, on the exact curves.
fn face_edge_points(body: &Body, face: usize) -> Vec<Vec3> {
    body.edge_faces_and_points().into_iter().filter(|(fs, _)| fs.iter().any(|f| *f as usize == face)).flat_map(|(_, pts)| pts).collect()
}

fn span(heights: impl IntoIterator<Item = f64>) -> Option<(f64, f64)> {
    heights.into_iter().fold(None, |acc, z| match acc {
        None => Some((z, z)),
        Some((lo, hi)) => Some((lo.min(z), hi.max(z))),
    })
}

/// A planar face whose outward normal is along `frame`'s +Z: a pocket floor. Its regions.
fn floor(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<Vec<Region2>, String> {
    let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, face) else {
        return Err(format!("`{reference}` is not a flat face"));
    };
    if dot(arr(normal.vec()), frame.z) < 1.0 - 1e-9 {
        return Err(format!("`{reference}` does not face up the tool axis: pick a flat floor facing the spindle"));
    }
    let plane = frame.plane_at(frame.height(point))?;
    let regions = resolve::floor_regions(&Solidcore, &b.body, &plane, Some(&[face])).map_err(|e| format!("`{reference}`: {e}"))?;
    if regions.is_empty() {
        return Err(format!("`{reference}`: the face's outline could not be read"));
    }
    Ok(regions)
}

fn seg_reversed(s: &Seg2) -> Option<Seg2> {
    match *s {
        Seg2::Line { a, b } => Some(Seg2::Line { a: b, b: a }),
        Seg2::Arc { center, radius, start, sweep } => Some(Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep }),
        _ => None,
    }
}

/// The areas enclosed by the loops the picked `edges` run along. Each edge lies on a flat face at
/// right angles to the tool axis (the floor, top or bottom it bounds); the loop of that face
/// holding the edge is kept, a hole's loop turned round so it encloses the hole. An edge along the
/// bottom of a chamfer already modelled on the part (a tilted flat face or a cone round the tool
/// axis, above a wall) stands for the sharp edge the chamfer replaced: its loop is the wall's
/// outline, read from a section of the part at the edge's height, and the height is the chamfer
/// face's top.
struct EdgeLoops {
    /// The loops' regions, each with whether it is a hole's loop (turned round) and its height
    /// (the flat face's, or the top of the modelled chamfer the edge is under).
    loops: Vec<(Region2, bool, f64)>,
    /// The bodies they came from.
    used: Vec<String>,
    /// The height of the first edge, or of the top of the first modelled chamfer.
    top: Option<f64>,
    /// Edges whose loop could not be closed, said as findings (where, in words).
    findings: Vec<Finding>,
    /// Modelled chamfers the picks stand on: where, and the face's angle from the tool axis
    /// (radians), to check against the tool.
    chamfers: Vec<([f64; 3], f64)>,
}

/// A modelled chamfer along an edge: the chamfer face, its angle from the tool axis (radians),
/// when the edge borders such a face and a wall along the tool axis.
fn modelled_chamfer(b: &ModelBody, frame: &Frame, faces: &[u32]) -> Option<(usize, f64)> {
    let along = |v: Vec3| dot(arr(v), frame.z);
    let mut chamfer = None;
    let mut wall = false;
    for f in faces.iter().map(|f| *f as usize) {
        match solidcraft_kernel::face_surface(&b.body, f) {
            // A flat face tilted toward the spindle: its angle from the axis is asin(n . z).
            Some(FaceSurface::Plane { normal, .. }) => {
                let c = along(normal.vec());
                if c.abs() <= 1e-9 {
                    wall = true;
                } else if c > 1e-9 && c < 1.0 - 1e-9 {
                    chamfer = Some((f, c.clamp(-1.0, 1.0).asin()));
                }
            }
            Some(FaceSurface::Cylinder { axis, .. }) if along(axis.vec()).abs() > 1.0 - 1e-9 => wall = true,
            Some(FaceSurface::Cone { axis, half_angle, .. }) if along(axis.vec()).abs() > 1.0 - 1e-9 => chamfer = Some((f, half_angle)),
            _ => {}
        }
    }
    chamfer.filter(|_| wall)
}

fn edge_loops(st: &ModelState, bodies: &[String], frame: &Frame, edges: &[String]) -> std::result::Result<EdgeLoops, String> {
    let mut found = EdgeLoops { loops: Vec::new(), used: Vec::new(), top: None, findings: Vec::new(), chamfers: Vec::new() };
    let mut picked: Vec<(String, Option<usize>, u64, usize, usize)> = Vec::new();
    for reference in edges {
        let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
        let all = b.body.edge_faces_and_points();
        let (faces, pts) =
            all.get(index).ok_or_else(|| format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"))?;
        let (lo, hi) = span(pts.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}`: the edge has no points"))?;
        if hi - lo > 1e-6 {
            return Err(format!("`{reference}` is not level: a 2D contour follows edges at right angles to the tool axis"));
        }
        let z = (lo + hi) / 2.0;
        let local: Vec<Vec2> = pts
            .iter()
            .map(|p| {
                let q = frame.point_in(arr(*p));
                Vec2::new(q[0], q[1])
            })
            .collect();
        let level = faces.iter().map(|f| *f as usize).find(|f| {
            matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9)
        });
        // The loops to look in: the flat face's own outline, or for an edge under a modelled
        // chamfer, the part's section at the edge's height (the wall's outline there), then a
        // hair below it should the section through the edge itself not be read.
        let (face, regions, loop_top): (Option<usize>, Vec<Region2>, f64) = match level {
            Some(face) => {
                let plane = frame.plane_at(z)?;
                let on = Solidcore.planar_faces_on(&b.body, &plane, resolve::ON_PLANE).map_err(|e| format!("`{reference}`: {e}"))?;
                (Some(face), on.into_iter().filter(|f| f.face == face).flat_map(|f| f.regions).collect(), z)
            }
            None => {
                let Some((chamfer, angle)) = modelled_chamfer(b, frame, faces) else {
                    return Err(format!(
                        "`{reference}` is not on a flat face square to the tool axis or along the bottom of a modelled chamfer: pick an edge of a flat face"
                    ));
                };
                let mut regions = Vec::new();
                for at in [z, z - 1e-3] {
                    regions =
                        frame.plane_at(at).ok().and_then(|plane| resolve::section_regions(&Solidcore, &b.body, &plane).ok()).unwrap_or_default();
                    if regions.iter().any(|r| {
                        std::iter::once(&r.outer)
                            .chain(r.holes.iter())
                            .any(|lp| edge_on_loop(&Region2 { outer: lp.clone(), holes: Vec::new() }, &local))
                    }) {
                        break;
                    }
                }
                let top = span(face_edge_points(&b.body, chamfer).into_iter().map(|p| frame.height(p))).map_or(z, |(_, top)| top);
                found.top.get_or_insert(top);
                let first = pts.first().map(|p| frame.point_in(arr(*p))).unwrap_or([0.0; 3]);
                found.chamfers.push(([first[0], first[1], top], angle));
                (None, regions, top)
            }
        };
        found.top.get_or_insert(z);
        let mut hit = false;
        for (ri, region) in regions.iter().enumerate() {
            for (li, lp) in std::iter::once(&region.outer).chain(region.holes.iter()).enumerate() {
                // The area the loop encloses: a hole's loop turned round.
                let outer = if li == 0 {
                    lp.clone()
                } else {
                    match lp.segs.iter().rev().map(seg_reversed).collect::<Option<Vec<Seg2>>>() {
                        Some(segs) => Loop2 { segs },
                        None => continue,
                    }
                };
                let alone = Region2 { outer, holes: Vec::new() };
                // Each of the edge's points lies on this loop.
                if !edge_on_loop(&alone, &local) {
                    continue;
                }
                hit = true;
                // One loop once, however many of its edges are picked.
                let key = (b.name.clone(), face, if face.is_some() { 0 } else { z.to_bits() }, ri, li);
                if picked.contains(&key) {
                    continue;
                }
                picked.push(key);
                found.loops.push((alone, li > 0, loop_top));
            }
        }
        if !hit {
            // Said where it is, and the rest of the picks still cut (George's rule: a toolpath
            // with warnings, never a refusal).
            let at = pts.first().map(|p| frame.point_in(arr(*p))).unwrap_or([0.0; 3]);
            found.findings.push(Finding {
                at,
                kind: FindingKind::note("A picked edge was left out: the edges don't join into a closed loop (spline edges can't be used here yet): pick the edges round a flat face", &[]),
            });
            continue;
        }
        found.used.push(b.name.clone());
    }
    // Every pick left out leaves nothing to cut: said once, in shop words.
    if found.loops.is_empty() && !edges.is_empty() {
        return Err("the edges don't join into a closed loop (spline edges can't be used here yet): pick the edges round a flat face".into());
    }
    Ok(found)
}

/// A tool's included angle as its label gives it: whole degrees bare (90), else to 0.1° (82.5).
fn included_degrees(angle: f64) -> String {
    let d = (angle.to_degrees() * 10.0).round() / 10.0;
    if d.fract() == 0.0 { format!("{d:.0}") } else { format!("{d:.1}") }
}

/// Whether every point of an edge (in the loop's plane) lies on `alone`'s outline: exactly, as the
/// kernel decides, or within the plane tolerance, since points read back from a body carry
/// rounding noise (about 1e-13 mm on George's plate) that can read as just inside or outside.
fn edge_on_loop(alone: &Region2, points: &[Vec2]) -> bool {
    points
        .iter()
        .all(|p| matches!(Solidcore.region_place(alone, *p), Ok(RegionPlace::Boundary)) || resolve::near_loop(&alone.outer, *p, resolve::ON_PLANE))
}

/// A hole's (or a boss's) round rim picked as an edge: a circle or arc round the tool axis, read
/// off the edge's own exact curve. Its centre in `frame`'s XY plane, its height and diameter. For
/// a drill that chamfers a hole's top edge (Toolpath Theo's hole chamfer); anything else is
/// refused by name.
#[allow(dead_code)]
pub(crate) fn hole_rim(frame: &Frame, b: &ModelBody, index: usize, reference: &str) -> std::result::Result<(Vec2, f64, f64), String> {
    use solidcraft_kernel::api::record::brep::Curve;
    let exact =
        b.body.edge_exact(index).ok_or_else(|| format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"))?;
    let Curve::Circle { frame: c, radius } = &exact.curve else {
        return Err(format!("`{reference}` is not round: pick a hole's round top edge"));
    };
    let axis = unit(cross(c.x_axis, c.y_axis))
        .ok_or_else(|| format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"))?;
    if (dot(axis, frame.z).abs() - 1.0).abs() > 1e-9 {
        return Err(format!(
            "`{reference}`: this hole's top edge is tilted to the tool: pick a hole that goes straight down the tool, or use a 3+2 setup"
        ));
    }
    let centre = frame.point_in(c.origin);
    Ok((Vec2::new(centre[0], centre[1]), centre[2], 2.0 * radius))
}

/// A straight, level edge as a line in `frame`'s XY plane, from its end points (vertices of the
/// B-rep). A curved edge is refused: slots along arcs are not wired up yet.
fn straight_edge(frame: &Frame, b: &ModelBody, index: usize, reference: &str) -> std::result::Result<Seg2, String> {
    let all = b.body.edge_faces_and_points();
    let pts: Vec<[f64; 3]> = all.get(index).map(|(_, p)| p.iter().map(|q| frame.point_in(arr(*q))).collect()).unwrap_or_default();
    let (Some(a), Some(e)) = (pts.first().copied(), pts.last().copied()) else {
        return Err(format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"));
    };
    let along = sub(e, a);
    let l = len(along);
    if !(l > 1e-9) {
        if pts.iter().any(|p| len(sub(*p, a)) > 1e-6) {
            return Err(format!("`{reference}` is a closed curved edge: slots along curved edges are not wired up yet"));
        }
        return Err(format!("`{reference}` is a zero-length edge: a slot follows a straight edge"));
    }
    if pts.iter().any(|p| (p[2] - a[2]).abs() > 1e-6 || len(cross(sub(*p, a), along)) / l > 1e-6) {
        return Err(format!("`{reference}` is not a straight, level edge: slots along curved edges are not wired up yet"));
    }
    Ok(Seg2::Line { a: Vec2::new(a[0], a[1]), b: Vec2::new(e[0], e[1]) })
}

/// A cylindrical face along the tool axis as a hole: its axis, top and depth in `frame`.
fn hole(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<(Hole, f64), String> {
    let Some(FaceSurface::Cylinder { origin, axis, radius }) = solidcraft_kernel::face_surface(&b.body, face) else {
        return Err(format!("`{reference}` is not a cylindrical hole wall"));
    };
    if dot(arr(axis.vec()), frame.z).abs() < 1.0 - 1e-9 {
        return Err(format!("`{reference}`: the hole is not along the tool axis"));
    }
    let (lo, hi) = span(face_edge_points(&b.body, face).into_iter().map(|p| frame.height(p)))
        .ok_or_else(|| format!("`{reference}`: the hole's ends could not be read"))?;
    let at = frame.point_in(arr(origin));
    Ok((Hole { at: Vec2::new(at[0], at[1]), top: hi, depth: hi - lo }, 2.0 * radius))
}

/// The geometry `strategy` cuts, in `frame`, and the bodies it was read from.
fn geometry(
    st: &ModelState,
    setup: &Setup,
    frame: &Frame,
    strategy: &Strategy,
    tool: &Tool,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    let bodies = &setup.part_bodies;
    let mut used = Vec::new();
    let mut findings = Vec::new();
    let mut g = Geometry::default();
    match strategy {
        Strategy::Face { .. } => {}
        Strategy::Pocket2d { faces, .. } | Strategy::Adaptive2d { faces, .. } => {
            if faces.is_empty() {
                return Err("pick the pocket's floor faces".into());
            }
            for reference in faces {
                let (b, i) = locate(st, bodies, reference, RefKind::Face)?;
                g.regions.extend(floor(frame, b, i, reference)?);
                used.push(b.name.clone());
            }
        }
        Strategy::Contour2d { edges, .. } | Strategy::Chamfer2d { edges, .. } => {
            if edges.is_empty() {
                return Err("pick the edges to follow".into());
            }
            let found = edge_loops(st, bodies, frame, edges)?;
            // A chamfer cuts a picked hole's loop from inside (an opening: material outside
            // it); a contour follows every loop as an area, its side chosen by the operation.
            // Each loop keeps its own height: a chamfer cuts every pick at the height of the face
            // its edges are on (a modelled chamfer's top), so picks at several heights are each
            // cut at theirs (George, 2026-12-07).
            for (region, hole, z) in found.loops {
                match strategy {
                    Strategy::Chamfer2d { .. } if hole => {
                        g.openings.push(region);
                        g.opening_tops.push(z);
                    }
                    _ => {
                        g.regions.push(region);
                        g.region_tops.push(z);
                    }
                }
            }
            g.top = found.top;
            used.extend(found.used);
            findings.extend(found.findings);
            // A chamfer mill on a modelled chamfer of another angle cuts a different chamfer.
            // On a tilted (3+2) work plane "vertical" is not the tool's way (Vera).
            let upright = Frame::of_wcs(&setup.wcs).is_ok_and(|w| dot(w.z, frame.z) > 1.0 - 1e-9);
            if let (Strategy::Chamfer2d { .. }, Some(tool_half)) = (strategy, tool.tip_angle.map(|a| a / 2.0)) {
                for (at, angle) in found.chamfers {
                    if (angle - tool_half).abs() > 0.5_f64.to_radians() {
                        findings.push(Finding {
                            at,
                            kind: FindingKind::note(
                                format!(
                                    "The chamfer in the model is {:.1}° from {}; this {}° chamfer mill cuts {:.1}°, so the chamfer won't match the model, and it may cut into the face beside it. Check it in Simulate.",
                                    angle.to_degrees(),
                                    if upright { "vertical" } else { "the tool" },
                                    included_degrees(2.0 * tool_half),
                                    tool_half.to_degrees()
                                ),
                                &[],
                            ),
                        });
                    }
                }
            }
        }
        Strategy::Slot { edges, .. } => {
            if edges.is_empty() {
                return Err("pick the edges along the slot's centre".into());
            }
            for reference in edges {
                let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
                g.paths.push(vec![straight_edge(frame, b, index, reference)?]);
                used.push(b.name.clone());
            }
        }
        Strategy::Drill { holes, .. } | Strategy::ThreadMill { holes, .. } => {
            if holes.is_empty() {
                return Err("pick the holes".into());
            }
            for reference in holes {
                let (b, i) = locate(st, bodies, reference, RefKind::Face)?;
                g.holes.push(hole(frame, b, i, reference)?.0);
                used.push(b.name.clone());
            }
        }
        // 3D strategies: their crate is not written yet, and generating says so.
        _ => {}
    }
    Ok((g, used, findings))
}

// ---------------------------------------------------------------------------------------------
// The session's toolpaths

/// A segment of a toolpath drawn in the design: points in design coordinates (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayPath {
    /// A rapid (drawn dashed) rather than a move at feed.
    pub rapid: bool,
    /// The feed of its moves, mm/min (0 for a rapid): a path holds moves at one feed.
    pub feed: f64,
    pub points: Vec<Vec3>,
}

/// A generated toolpath that is current, for the viewport.
#[derive(Clone, Debug)]
pub struct ShownToolpath {
    pub operation: String,
    pub setup: String,
    pub paths: Arc<Vec<DisplayPath>>,
    /// Where the tool starts and its axis there (tip to shank, unit), in design coordinates: a
    /// tilted (3+2) operation's axis is its work plane's Z.
    pub axis: Option<(Vec3, Vec3)>,
    /// What the strategy reported about this toolpath (the toolpath's findings), each placed in
    /// design coordinates.
    pub findings: Arc<Vec<ShownFinding>>,
}

/// One of a toolpath's findings, at its point in design coordinates.
#[derive(Clone, Debug)]
pub struct ShownFinding {
    pub at: Vec3,
    pub kind: solidcraft_doc::manufacture::model::FindingKind,
}

struct Entry {
    session: u64,
    operation: String,
    setup: String,
    /// Hash of the operation, its tool and its setup (operations left out).
    key: u64,
    /// The bodies read, with the shapes they had.
    bodies: Vec<(String, Body)>,
    /// The design revision it was last found current at.
    checked: Option<u64>,
    toolpath: Arc<Toolpath>,
    stats: ToolpathStats,
    paths: Arc<Vec<DisplayPath>>,
    axis: Option<(Vec3, Vec3)>,
    findings: Arc<Vec<ShownFinding>>,
}

/// Toolpaths kept, for every open design together; the oldest go first.
const MAX_KEPT: usize = 256;

static STORE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

fn store() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What an operation's toolpath depends on, besides the bodies' shapes.
fn key_of(s: &Session, op_id: &str) -> Option<(u64, String)> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id)?;
    let setup = mfg.setups.get(si)?;
    let op = setup.operations.get(oi)?;
    let tool = mfg.tool(&op.tool);
    let mut bare = setup.clone();
    bare.operations.clear();
    let mut h = DefaultHasher::new();
    serde_json::to_string(op).ok()?.hash(&mut h);
    serde_json::to_string(&tool).ok()?.hash(&mut h);
    serde_json::to_string(&bare).ok()?.hash(&mut h);
    Some((h.finish(), setup.id.clone()))
}

fn bodies_unchanged(st: &ModelState, bodies: &[(String, Body)]) -> bool {
    bodies.iter().all(|(name, shape)| st.body(name).is_some_and(|b| b.body.same_shape(shape)))
}

/// Whether `e` still matches the design as it is now (and remembers the answer for this revision).
fn current(s: &Session, st: Option<&ModelState>, e: &mut Entry) -> bool {
    if e.checked == Some(s.doc_revision()) {
        return true;
    }
    let ok = key_of(s, &e.operation).is_some_and(|(k, setup)| k == e.key && setup == e.setup) && st.is_some_and(|st| bodies_unchanged(st, &e.bodies));
    if ok {
        e.checked = Some(s.doc_revision());
    }
    ok
}

/// Every generated toolpath of this session's design that is still current, in program order.
pub fn shown_toolpaths(s: &Session) -> Vec<ShownToolpath> {
    let st = s.world_state().ok();
    let mut kept = store();
    let mut out: Vec<(usize, ShownToolpath)> = Vec::new();
    let order: Vec<String> =
        s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().filter(|o| !o.suppressed).map(|o| o.id.clone())).collect();
    for e in kept.iter_mut().filter(|e| e.session == s.uid) {
        let Some(at) = order.iter().position(|id| *id == e.operation) else { continue };
        if out.iter().any(|(i, _)| *i == at) || !current(s, st.as_deref(), e) {
            continue;
        }
        out.push((
            at,
            ShownToolpath {
                operation: e.operation.clone(),
                setup: e.setup.clone(),
                paths: e.paths.clone(),
                axis: e.axis,
                findings: e.findings.clone(),
            },
        ));
    }
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, t)| t).collect()
}

fn cached(s: &Session, st: &ModelState, op_id: &str) -> Option<(Arc<Toolpath>, ToolpathStats)> {
    let mut kept = store();
    kept.iter_mut()
        .filter(|e| e.session == s.uid && e.operation == op_id)
        .find_map(|e| current(s, Some(st), e).then(|| (e.toolpath.clone(), e.stats.clone())))
}

/// The toolpath of operation `op_id`, made now or taken from the session's toolpaths when nothing
/// it depends on changed (`true`). An error says why it could not be made, in the person's words.
fn toolpath_of(s: &Session, st: &ModelState, op_id: &str) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    if let Some((t, stats)) = cached(s, st, op_id) {
        return Ok((t, stats, true));
    }
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id).ok_or_else(|| format!("no operation {op_id:?}"))?;
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).ok_or_else(|| format!("its tool {:?} is not in the program", op.tool))?;
    let frame = Frame::of_operation(&setup.wcs, op)?;
    let strategy = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(_) => return Err("simultaneous multi-axis strategies are not written yet".into()),
    };
    let (geometry, mut used, picks) = geometry(st, setup, &frame, strategy, tool)?;
    let mut toolpath = match strategy {
        // Engraving has its own crate: the text's font and the control's engraving cycle.
        Strategy::Engrave(_) => solidcraft_cam_engrave::toolpath(op).map_err(|e| e.to_string())?,
        _ => solidcraft_cam_toolpath::generate(&Solidcore, setup, op, tool, &geometry).map_err(|e| e.to_string())?,
    };
    // What reading the picks found (an edge left out, a modelled chamfer the tool won't match).
    toolpath.findings.extend(picks);
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let paths = Arc::new(display_paths(&wcs, &toolpath));
    let axis = tool_axis(&wcs, &toolpath);
    let findings = Arc::new(placed_findings(&wcs, &toolpath));
    let stats = stats_of(&toolpath);
    let toolpath = Arc::new(toolpath);
    used.extend(setup.part_bodies.iter().cloned());
    used.sort();
    used.dedup();
    let bodies = used.into_iter().filter_map(|n| st.body(&n).map(|b| (n, b.body.clone()))).collect();
    if let Some((key, setup_id)) = key_of(s, op_id) {
        let mut kept = store();
        kept.retain(|e| !(e.session == s.uid && e.operation == op_id && e.key == key));
        if kept.len() >= MAX_KEPT {
            let extra = kept.len() + 1 - MAX_KEPT;
            kept.drain(..extra);
        }
        kept.push(Entry {
            session: s.uid,
            operation: op_id.to_string(),
            setup: setup_id,
            key,
            bodies,
            checked: Some(s.doc_revision()),
            toolpath: toolpath.clone(),
            stats: stats.clone(),
            paths,
            axis,
            findings,
        });
    }
    Ok((toolpath, stats, false))
}

/// The toolpath of every operation of `setup` that is not suppressed, in program order, made
/// where it is missing or out of date. The first that can't be made fails the call, naming it.
/// For the simulation and post commands.
#[allow(dead_code)]
pub(crate) fn setup_toolpaths(s: &mut Session, setup: &str) -> Result<Vec<(String, Arc<Toolpath>)>> {
    const CMD: &str = "cam.operation.generate";
    let su = s.doc.manufacture.setup(setup).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
    let ops: Vec<(String, String)> = su.operations.iter().filter(|o| !o.suppressed).map(|o| (o.id.clone(), o.name.clone())).collect();
    let st = s.world_state()?;
    let mut out = Vec::with_capacity(ops.len());
    for (id, name) in ops {
        let (t, _, _) = toolpath_of(s, &st, &id).map_err(|e| bad(CMD, format!("operation {name:?}: {e}")))?;
        out.push((id, t));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Figures and the drawn paths (worked out by the toolpath crate, placed in the design here)

/// Points drawn for one toolpath at most; past this the rest is left undrawn.
const MAX_DRAWN_POINTS: usize = 2_000_000;

pub(crate) fn stats_of(t: &Toolpath) -> ToolpathStats {
    let f = solidcraft_cam_toolpath::figures::figures(t);
    ToolpathStats {
        moves: f.moves,
        cutting_length: f.cutting_length,
        rapid_length: f.rapid_length,
        holes: f.holes,
        feed_time_s: f.feed_time_s,
        z_min: f.z_min,
        z_max: f.z_max,
    }
}

/// The toolpath's moves as polylines in design coordinates, rapids apart from feed moves.
/// The frame a toolpath's moves are in, in design coordinates: its work plane, else the WCS.
pub(crate) fn toolpath_frame(wcs: &Frame, t: &Toolpath) -> Frame {
    match t.work_plane {
        Some((o, x, z)) => Frame::new(wcs.point_out(o), wcs.dir_out(x), wcs.dir_out(z)).unwrap_or(*wcs),
        None => *wcs,
    }
}

/// The first move's end and the tool axis there, in design coordinates.
fn tool_axis(wcs: &Frame, t: &Toolpath) -> Option<(Vec3, Vec3)> {
    let frame = toolpath_frame(wcs, t);
    let m = t.moves.iter().find(|m| !matches!(m.kind, solidcraft_doc::manufacture::model::MoveKind::Section { .. }))?;
    let at = frame.point_out(m.to);
    let axis = unit(frame.dir_out(m.axis))?;
    Some((Vec3::new(at[0], at[1], at[2]), Vec3::new(axis[0], axis[1], axis[2])))
}

/// The toolpath's findings, each at its point in design coordinates.
fn placed_findings(wcs: &Frame, t: &Toolpath) -> Vec<ShownFinding> {
    let frame = toolpath_frame(wcs, t);
    t.findings
        .iter()
        .map(|f| {
            let d = frame.point_out(f.at);
            ShownFinding { at: Vec3::new(d[0], d[1], d[2]), kind: f.kind.clone() }
        })
        .collect()
}

fn display_paths(wcs: &Frame, t: &Toolpath) -> Vec<DisplayPath> {
    let frame = toolpath_frame(wcs, t);
    solidcraft_cam_toolpath::figures::polylines(t, MAX_DRAWN_POINTS)
        .into_iter()
        .map(|p| DisplayPath {
            rapid: p.rapid,
            feed: p.feed,
            points: p
                .points
                .into_iter()
                .map(|q| {
                    let d = frame.point_out(q);
                    Vec3::new(d[0], d[1], d[2])
                })
                .collect(),
        })
        .collect()
}

/// A point given in `setup`'s WCS, in design coordinates (for drawing CAM marks such as an
/// engraving's text box). `None` for an unknown setup or a WCS that is not a frame.
pub fn wcs_to_design(s: &Session, setup: &str, p: [f64; 3]) -> Option<Vec3> {
    let su = s.doc.manufacture.setup(setup)?;
    let d = Frame::of_wcs(&su.wcs).ok()?.point_out(p);
    Some(Vec3::new(d[0], d[1], d[2]))
}

/// Where a design ray (`origin`, `direction`, as the viewport's pick ray gives it) meets the plane
/// `Z = z` of `setup`'s WCS, as WCS X and Y (for dragging a CAM mark). `None` for an unknown
/// setup, a ray along the plane or one that meets it behind its origin.
pub fn wcs_ray_on_plane(s: &Session, setup: &str, origin: Vec3, direction: Vec3, z: f64) -> Option<[f64; 2]> {
    let su = s.doc.manufacture.setup(setup)?;
    let f = Frame::of_wcs(&su.wcs).ok()?;
    let o = f.point_in(arr(origin));
    let d = [dot(arr(direction), f.x), dot(arr(direction), f.y), dot(arr(direction), f.z)];
    if d[2].abs() < 1e-12 || !z.is_finite() {
        return None;
    }
    let t = (z - o[2]) / d[2];
    (t.is_finite() && t >= 0.0).then(|| [o[0] + d[0] * t, o[1] + d[1] * t])
}

// ---------------------------------------------------------------------------------------------
// Commands

fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.generate";
    let r: GenerateParams = crate::schema::read(CMD, p)?;
    let st = s.world_state()?;
    match (r.operation, r.setup) {
        (Some(op), None) => {
            let name = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone());
            let Some(name) = name else { return Err(bad(CMD, format!("no operation {op:?}"))) };
            let (t, stats, reused) = toolpath_of(s, &st, &op).map_err(|e| bad(CMD, format!("operation {name:?}: {e}")))?;
            Ok(json!({ "generated": [Generated { operation: op, reused, stats, findings: t.findings.clone() }], "failed": [] }))
        }
        (None, Some(setup)) => {
            let su = s.doc.manufacture.setup(&setup).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
            let ops: Vec<String> = su.operations.iter().filter(|o| !o.suppressed).map(|o| o.id.clone()).collect();
            let mut generated = Vec::new();
            let mut failed = Vec::new();
            for op in ops {
                match toolpath_of(s, &st, &op) {
                    Ok((t, stats, reused)) => generated.push(Generated { operation: op, reused, stats, findings: t.findings.clone() }),
                    Err(error) => failed.push(GenerateFailure { operation: op, error }),
                }
            }
            Ok(json!({ "generated": generated, "failed": failed }))
        }
        _ => Err(bad(CMD, "give exactly one of `operation` and `setup`")),
    }
}

fn toolpath(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath";
    let r: ToolpathParams = crate::schema::read(CMD, p)?;
    if s.doc.manufacture.find_operation(&r.operation).is_none() {
        return Err(bad(CMD, format!("no operation {:?}", r.operation)));
    }
    let st = s.world_state()?;
    let (t, stats) =
        cached(s, &st, &r.operation).ok_or_else(|| bad(CMD, "this operation has no current toolpath: generate it first (cam.operation.generate)"))?;
    let mut value = serde_json::to_value(&*t).map_err(|e| bad(CMD, e.to_string()))?;
    if r.moves == Some(false)
        && let Some(m) = value.get_mut("moves")
    {
        *m = json!([]);
    }
    Ok(json!(ToolpathResult { operation: r.operation, stats, toolpath: value }))
}

fn stock_heights(stock: &Stock) -> (Option<f64>, Option<f64>) {
    match stock {
        Stock::Box { min, max, .. } => (Some(min[2].max(max[2])), Some(min[2].min(max[2]))),
        Stock::Cylinder { z_min, z_max, .. } | Stock::Tube { z_min, z_max, .. } => (Some(z_min.max(*z_max)), Some(z_min.min(*z_max))),
        Stock::Body { .. } | Stock::FromSetup { .. } => (None, None),
    }
}

fn measure_one(st: &ModelState, setup: &Setup, frame: &Frame, reference: &str) -> std::result::Result<MeasuredItem, String> {
    let item = |kind, (z_min, z_max): (f64, f64), diameter| MeasuredItem { reference: reference.to_string(), kind, z_min, z_max, diameter };
    match locate(st, &setup.part_bodies, reference, RefKind::Face) {
        Ok((b, face)) => {
            let zs = span(face_edge_points(&b.body, face).into_iter().map(|p| frame.height(p)));
            match solidcraft_kernel::face_surface(&b.body, face) {
                Some(FaceSurface::Plane { normal, point }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9 => {
                    let z = frame.height(point);
                    Ok(item(MeasuredKind::Plane, (z, z), None))
                }
                Some(FaceSurface::Plane { .. }) => {
                    Ok(item(MeasuredKind::Plane, zs.ok_or_else(|| format!("`{reference}` could not be measured"))?, None))
                }
                Some(FaceSurface::Cylinder { radius, .. }) => {
                    Ok(item(MeasuredKind::Cylinder, zs.ok_or_else(|| format!("`{reference}` could not be measured"))?, Some(2.0 * radius)))
                }
                _ => Ok(item(MeasuredKind::Other, zs.ok_or_else(|| format!("`{reference}` could not be measured"))?, None)),
            }
        }
        Err(face_error) => {
            let (b, edge) = locate(st, &setup.part_bodies, reference, RefKind::Edge).map_err(|_| face_error)?;
            let all = b.body.edge_faces_and_points();
            let pts = all.get(edge).map(|(_, p)| p.as_slice()).unwrap_or(&[]);
            let zs = span(pts.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}` could not be measured"))?;
            Ok(item(MeasuredKind::Edge, zs, None))
        }
    }
}

fn measure(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.geometry.measure";
    let r: MeasureParams = crate::schema::read(CMD, p)?;
    if r.refs.len() > 10_000 {
        return Err(bad(CMD, "`refs` names too many faces and edges"));
    }
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?.clone();
    let wcs = Frame::of_wcs(&setup.wcs).map_err(|e| bad(CMD, e))?;
    // A 3+2 operation's heights are along its work plane's Z.
    let frame = match &r.work_plane {
        Some(wp) => Frame::new(wcs.point_out(wp.origin), wcs.dir_out(wp.x_axis), wcs.dir_out(wp.z_axis))
            .map_err(|e| bad(CMD, format!("`work_plane`: {e}")))?,
        None => wcs,
    };
    let st = s.world_state()?;
    let items = r
        .refs
        .iter()
        .map(|reference| measure_one(&st, &setup, &frame, reference))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| bad(CMD, e))?;
    let mut part_top: Option<f64> = None;
    for b in setup.part_bodies.iter().filter_map(|n| st.body(n)) {
        let bx = b.body.exact_bounds().map_err(|e| bad(CMD, format!("can't measure body {:?}: {e}", b.name)))?;
        for corner in 0..8 {
            let q = [
                if corner & 1 == 0 { bx.min.x } else { bx.max.x },
                if corner & 2 == 0 { bx.min.y } else { bx.max.y },
                if corner & 4 == 0 { bx.min.z } else { bx.max.z },
            ];
            let z = frame.point_in(q)[2];
            part_top = Some(part_top.map_or(z, |t| t.max(z)));
        }
    }
    let (stock_top, stock_bottom) = if r.work_plane.is_some() { (None, None) } else { stock_heights(&setup.stock) };
    Ok(json!(MeasureResult { items, part_top, stock_top, stock_bottom }))
}

#[cfg(test)]
#[path = "manufacture_toolpath_tests.rs"]
pub(crate) mod tests;
