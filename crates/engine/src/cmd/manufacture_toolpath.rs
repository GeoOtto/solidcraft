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

/// How many times the cutting feed an adaptive's light cuts run at the most.
pub use solidcraft_cam_toolpath::adaptive::{FEED_UP_MAX as LIGHT_CUTS_UP_TO, link_feed};
pub use solidcraft_cam_toolpath::{FLUTE_SLACK, floor_over, flute_passes};
use solidcraft_kernel::api::eval::CurveEval as _;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cad_geom::det::DetMath;
use serde_json::{Value, json};

use solidcraft_cam_sim::process::{OperationRun, ProcessEnds, ProcessOptions, SetupRun, StockModel};
use solidcraft_cam_surface::Stop;
use solidcraft_cam_toolpath::bore::BoreHole;
use solidcraft_cam_toolpath::bore_cone::{self, Cone};
pub use solidcraft_cam_toolpath::drill::{DrillFit, drill_fit};
pub use solidcraft_cam_toolpath::fit::ToolFit;
use solidcraft_cam_toolpath::fit::{outline_length, tool_fit};
use solidcraft_cam_toolpath::fixtures::{OwnSection, corner_heights};
use solidcraft_cam_toolpath::probe::{self, Obstacle, ObstacleKind, ProbeFeature, ProbeTarget};
use solidcraft_cam_toolpath::remaining::Remaining;
pub use solidcraft_cam_toolpath::stock_beside::rough_passes;
use solidcraft_cam_toolpath::stock_beside::StockShape;
use solidcraft_cam_toolpath::thread::ThreadHole;
/// What a thread mill cuts when no depth is typed, for the form that shows it.
pub use solidcraft_cam_toolpath::thread::{EXTERNAL_DEPTH_PER_PITCH, INTERNAL_DEPTH_PER_PITCH, PROFILE_ANGLE_TOLERANCE_DEG};
use solidcraft_cam_toolpath::{Feet, FloorSides, Geometry, Hole, Loop2, Region2, Seg2, Vec2, resolve};
use solidcraft_doc::manufacture::model::{ProbeAxis, ProbeKind};
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, HeightFrom, Move, MoveKind, Operation, OperationKind, Passes, Setup, SetupFinding, Side, Stock, Strategy, Tabs, Tool, Toolpath,
    Wcs,
};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::query::Query as BodyQuery;
use solidcraft_kernel::{Body, FaceSurface, Solidcore};
use solidcraft_kernel_api::Vec3;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};

use super::manufacture_true_shape as true_shape;
use super::CommandSpec;
use super::manufacture_fixture_files::{Stamps, folder_of, stamps_now};
use super::manufacture_floor_openings::with_openings_beside;
use super::manufacture_generate_order::Order;
use super::manufacture_looks::{Looks, looks_of};
use super::manufacture_same_part::{Picks, same_part};
use super::manufacture_under_edges::under_edges;
use crate::params::bad;
use crate::schema::manufacture_toolpath::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

#[path = "manufacture_status.rs"]
mod status;
pub use status::{Has, MadeFrom, MadeFromAll, Status, Statuses, ToPost, made_from, statuses, statuses_to_post};

const GENERATE: TypedContract<GenerateParams> = TypedContract::new();
const TOOLPATH: TypedContract<ToolpathParams> = TypedContract::new();
const MEASURE: TypedContract<MeasureParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.operation.generate", "Generate Toolpath", crate::checked!("cam.operation.generate", generate))
        .icon("cam_generate")
        .contract(&GENERATE)
        .output(output_schema_for::<GenerateResult>)
        .noundo()
        .read_only()
        .params("operation?: id; setup?: id (every operation not suppressed); exactly one; dependents?: bool (false; with operation, also the rest roughing after it); also?: [operation id] (more made with it, failures listed) → generated: [{operation, reused, stats}], failed: [{operation, error}] (a setup, or dependents)"),
    CommandSpec::new("cam.toolpath", "Toolpath", crate::checked!("cam.toolpath", toolpath))
        .icon("cam_generate")
        .contract(&TOOLPATH)
        .output(output_schema_for::<ToolpathResult>)
        .noundo()
        .read_only()
        .params("operation: id; moves?: bool (true) → operation, stats {moves, cutting_length, rapid_length, holes, feed_time_s, z_min, z_max, generate_time_s}, toolpath (refused until generated, or once what it was made from changed)"),
    CommandSpec::new("cam.geometry.measure", "Measure Machining Geometry", crate::checked!("cam.geometry.measure", measure))
        .icon("measure")
        .contract(&MEASURE)
        .output(output_schema_for::<MeasureResult>)
        .noundo()
        .read_only()
        .params("setup: id; refs: [\"<body>::<face or edge name>\" or a bare name on the part bodies] → items [{ref, kind: plane|cylinder|edge|other, z_min, z_max, diameter?}], part_top, stock_top, stock_bottom (mm in the setup's WCS); clear?: bool (also what its clearance and retract must stand over; before?: operation id, fixtures_ignored?: [name]); tip_radius?: mm (a ball or corner radius: also each face's tip_low, how low that tool's tip goes to touch all of it) → clear {clearance, retract: {top, by: part|stock|fixture, fixture?}, stock: left|raw|raw_for_now|unread, ignored?, unread: [{name, why}]}"),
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

/// The edge called `name` in `names`. An edge is named by the two faces it lies between, in
/// alphabetical order (`A|B`, numbered `A|B~2` when several edges lie between them). A name
/// written the other way round (`B|A`) is the same edge, not a changed model (Fusion comparison
/// part 2, 2026-12-22).
fn edge_named(names: &[String], name: &str) -> Option<usize> {
    if let Some(i) = names.iter().position(|n| n == name) {
        return Some(i);
    }
    let mut turned = Vec::new();
    for (at, _) in name.match_indices('|') {
        let (Some(a), Some(b)) = (name.get(..at), name.get(at + 1..)) else { continue };
        turned.push(format!("{b}|{a}"));
        // A number at the end is the edge's (or the last face's own, above).
        if let Some((face, number)) = b.rsplit_once('~')
            && number.parse::<u32>().is_ok()
        {
            turned.push(format!("{face}|{a}~{number}"));
        }
    }
    let mut hits = names.iter().enumerate().filter(|(_, n)| turned.contains(n)).map(|(i, _)| i);
    let first = hits.next();
    // Two edges it could be: neither.
    if hits.next().is_some() { None } else { first }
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
            RefKind::Edge => edge_named(&solidcraft_doc::naming::edge_names(b), name),
        }
    };
    let what = if kind == RefKind::Face { "face" } else { "edge" };
    if let Some(body) = body {
        let b = st.body(body).ok_or_else(|| format!("`{reference}`: body {body:?} is no longer in the design"))?;
        if b.body.is_mesh() {
            return Err(format!("`{reference}`: body {body:?} is a mesh, which has no exact faces to machine"));
        }
        return index_on(b).map(|i| (b, i)).ok_or_else(|| {
            format!("`{reference}`: that {what} ({name}) is no longer on body {body:?}; the model changed since it was picked, so pick it again")
        });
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
    found.ok_or_else(|| format!("no part body of the setup has that {what} ({name}); the model changed since it was picked, so pick it again"))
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
pub(super) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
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
pub(super) fn arr(v: Vec3) -> [f64; 3] {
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
    pub(crate) fn of_operation(w: &Wcs, op: &Operation) -> std::result::Result<Frame, String> {
        let wcs = Frame::of_wcs(w)?;
        match &op.kind {
            OperationKind::Positional { origin, x_axis, z_axis, .. } => {
                Frame::new(wcs.point_out(*origin), wcs.dir_out(*x_axis), wcs.dir_out(*z_axis))
            }
            _ => Ok(wcs),
        }
    }

    /// Whether its axes are the design's own, wherever its origin is.
    pub(crate) fn along_design_axes(&self) -> bool {
        self.x[0] > 1.0 - 1e-12 && self.z[2] > 1.0 - 1e-12
    }

    /// A design point as read from this frame's zero: [`Frame::point_in`] with what is only
    /// rounding taken as 0, so a point at zero never reads "-0.000".
    pub(crate) fn seen_from_zero(&self, p: Vec3) -> [f64; 3] {
        self.point_in([p.x, p.y, p.z]).map(|v| if v.abs() < 1e-9 { 0.0 } else { v })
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

    /// A design direction in this frame's coordinates.
    pub(crate) fn dir_in(&self, d: [f64; 3]) -> [f64; 3] {
        [dot(d, self.x), dot(d, self.y), dot(d, self.z)]
    }

    pub(crate) fn dir_out(&self, d: [f64; 3]) -> [f64; 3] {
        add(add(scale(self.x, d[0]), scale(self.y, d[1])), scale(self.z, d[2]))
    }

    pub(super) fn height(&self, p: Vec3) -> f64 {
        self.point_in(arr(p))[2]
    }

    pub(super) fn plane_at(&self, z: f64) -> std::result::Result<solidcraft_kernel_api::Plane, String> {
        resolve::frame_plane(self.origin, self.x, self.z, z).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// Resolving what an operation cuts

/// The points of the edges bounding `face` of `body`, on the exact curves.
fn face_edge_points(b: &ModelBody, face: usize) -> Vec<Vec3> {
    b.edge_points().iter().filter(|(fs, _)| fs.iter().any(|f| *f as usize == face)).flat_map(|(_, pts)| pts.iter().copied()).collect()
}

fn span(heights: impl IntoIterator<Item = f64>) -> Option<(f64, f64)> {
    heights.into_iter().fold(None, |acc, z| match acc {
        None => Some((z, z)),
        Some((lo, hi)) => Some((lo.min(z), hi.max(z))),
    })
}

/// A planar face whose outward normal is along `frame`'s +Z: a pocket floor. Its regions.
pub(crate) fn floor(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<Vec<Region2>, String> {
    let Some(FaceSurface::Plane { normal, point }) = true_shape::face_surface(&b.body, face) else {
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

/// The whole disc an arc runs round.
fn disc_of(s: &Seg2) -> Option<Region2> {
    let Seg2::Arc { center, radius, .. } = s else { return None };
    Some(Region2 { outer: Loop2::circle(*center, *radius), holes: Vec::new() })
}

/// The areas a pocket or adaptive clears for the picked `face`: the floor's own, straight across the
/// holes and lower pockets that open in it. Before those are cut the stock is solid there, and left
/// round it stands as a post the next tool runs into (SurfCAM round part, 2026-12-23). Only where
/// the part itself stands above the floor (a boss, an island) is kept. A round hole open at the
/// floor's edge (half in a wall) is a bite out of the outline: its disc is cleared too, up to the
/// wall, and nothing beyond it (Verify Vera, 2026-12-23: a curved slot's inner side is such an arc
/// round whatever its middle holds). A slot running out to a wall is cleared the same way, up to an
/// inch wide ([`with_openings_beside`]).
fn cleared_floor(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<Vec<Region2>, String> {
    let regions = floor_over_holes(frame, b, face, reference)?;
    let Some(at) = height_of(frame, b, face) else { return Ok(regions) };
    let up = CLOSED_IN_ABOVE.max(section_clearance(b));
    let section = |up: f64| section_clear(frame, b, &[at + up, at + 3.0 * up, at + 10.0 * up]);
    let with = section(up).and_then(|above| with_openings_beside(regions.clone(), &section_near(&above, &regions), || section(-up)));
    Ok(with.unwrap_or_else(|why| {
        log::warn!("{reference}: the openings beside the floor could not be read: {why}");
        regions
    }))
}

/// The floor's own area, across the holes inside it and the round ones bitten out of its outline.
fn floor_over_holes(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<Vec<Region2>, String> {
    use solidcraft_math::prelude::*;
    let mut regions = floor(frame, b, face, reference)?;
    // An outline runs with its area on the left, so an arc turning right bites into it.
    let bites =
        |r: &Region2| -> Vec<Seg2> { r.outer.segs.iter().filter(|s| matches!(s, Seg2::Arc { sweep, .. } if *sweep < 0.0)).copied().collect() };
    if regions.iter().all(|r| r.holes.is_empty() && bites(r).is_empty()) {
        return Ok(regions);
    }
    let Some(FaceSurface::Plane { point, .. }) = true_shape::face_surface(&b.body, face) else { return Ok(regions) };
    let at = frame.height(point);
    let up = CLOSED_IN_ABOVE.max(section_clearance(b));
    // Nothing of the part above the floor at all reads as an empty section.
    let above = section_clear(frame, b, &[at + up, at + 3.0 * up, at + 10.0 * up]).map_err(|e| format!("`{reference}`: {e}"))?;
    let cut = |x: &[Region2], y: &[Region2], op| Solidcore.region_boolean(x, y, op, 1e-6).map_err(|e| format!("`{reference}`: {e}"));
    let round: Vec<Region2> = regions
        .iter()
        .flat_map(|r| bites(r).into_iter().filter_map(|s| disc_of(&s)).chain([Region2 { outer: r.outer.clone(), holes: Vec::new() }]))
        .collect();
    let above = section_near(&above, &round);
    // The holes of the part just below the floor, read only where an outline is bitten into.
    let below = match regions.iter().all(|r| bites(r).is_empty()) {
        true => Vec::new(),
        false => section_clear(frame, b, &[at - up, at - 3.0 * up, at - 10.0 * up]).map_err(|e| format!("`{reference}`: {e}"))?,
    };
    let mut out = Vec::with_capacity(regions.len());
    for mut region in regions.drain(..) {
        let mut standing = Vec::new();
        let mut open: Vec<Region2> = Vec::new();
        for arc in bites(&region) {
            let Seg2::Arc { center, radius, .. } = arc else { continue };
            if !below.iter().flat_map(|r| &r.holes).any(|lp| fills_disc(lp, center, radius)) {
                continue;
            }
            let Some(disc) = disc_of(&arc).map(|d| [d]) else { continue };
            let pieces = if above.is_empty() { disc.to_vec() } else { cut(&disc, &above, solidcraft_kernel_api::BoolOp::Cut)? };
            // What the wall parts from the floor is not the floor's.
            open.extend(
                pieces.into_iter().filter(|p| matches!(Solidcore.region_place(p, arc.mid()), Ok(RegionPlace::Inside | RegionPlace::Boundary))),
            );
        }
        for lp in std::mem::take(&mut region.holes) {
            let Some(segs) = lp.segs.iter().rev().map(seg_reversed).collect::<Option<Vec<Seg2>>>() else {
                region.holes.push(lp);
                continue;
            };
            let inside = [Region2 { outer: Loop2 { segs }, holes: Vec::new() }];
            // A wall straight up from the loop leaves nothing between it and the section.
            if above.is_empty() {
                continue;
            }
            let part = cut(&inside, &above, solidcraft_kernel_api::BoolOp::Intersect)?;
            if part.is_empty() {
                continue;
            }
            if cut(&inside, &part, solidcraft_kernel_api::BoolOp::Cut)?.is_empty() {
                region.holes.push(lp);
            } else {
                standing.extend(part);
            }
        }
        let mut area = vec![region];
        if !standing.is_empty() {
            area = cut(&area, &standing, solidcraft_kernel_api::BoolOp::Cut)?;
        }
        for disc in open {
            area = cut(&area, &[disc], solidcraft_kernel_api::BoolOp::Union)?;
        }
        out.extend(area);
    }
    Ok(out)
}

/// What a pocket or adaptive clears for a picked edge.
struct ClearedLoop {
    regions: Vec<Region2>,
    /// The body the edge is on.
    body: String,
    sides: FloorSides,
    /// The part stands further in over the opening than it does lower down.
    narrower_above: bool,
    /// The stretches of heights (from, to) over the loop where the part could not be read.
    unread: Vec<(f64, f64)>,
}

/// The areas a pocket or adaptive clears inside the closed loop the picked edge `reference` runs
/// along (a through opening's bottom edge, where there is no floor to pick; George's comparison
/// parts, 2026-12-22): all of it but what the part itself stands in it, at any height the tool
/// comes down through from the top to `depth`, the lowest the operation cuts (an opening smaller
/// higher up, a boss, a ledge below a picked top edge). From outside, a loop round the part is the
/// outline that stays, taken whole; one round an opening or a floor beside the part's walls is
/// cleared as that floor is.
fn cleared_loop(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    tool: &Tool,
    reference: &str,
    from_outside: bool,
    depth: f64,
) -> std::result::Result<ClearedLoop, String> {
    let found = edge_loops(st, bodies, frame, &[reference.to_string()], true)?;
    let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
    let mut area: Vec<Region2> = found.loops.iter().map(|(r, _, _)| r.clone()).collect();
    let mut sides = FloorSides::Closed;
    let mut opening = found.loops.iter().any(|(_, hole, _)| *hole);
    if !opening {
        // The outline of a face turned up is a floor's or a top's, as if the face were picked;
        // any other is the part's own.
        let edges = b.edge_points();
        let up = edges.get(index).and_then(|(faces, _)| faces.iter().map(|f| *f as usize).find(|f| floor(frame, b, *f, reference).is_ok()));
        if let (Some(face), Some(region)) = (up, area.first()) {
            sides = floor_sides(frame, b, face, region, from_outside, tool);
            opening = sides != FloorSides::Outline;
        }
        if from_outside && !opening {
            return Ok(ClearedLoop { regions: area, body: b.name.clone(), sides: FloorSides::Outline, narrower_above: false, unread: Vec::new() });
        }
    }
    let z = found.loops.iter().map(|(_, _, z)| *z).fold(f64::NEG_INFINITY, f64::max);
    let cut = |x: &[Region2], y: &[Region2], op| Solidcore.region_boolean(x, y, op, 1e-6).map_err(|e| format!("`{reference}`: {e}"));
    let mut narrower_above = false;
    let level = z.min(depth);
    let (standing, unread) = standing_over(frame, b, level, tool.corner_radius)?;
    for (i, over) in standing.into_iter().enumerate() {
        // A wall straight up from the loop leaves nothing between it and the section.
        let part = cut(&area, &over.regions, solidcraft_kernel_api::BoolOp::Intersect)?;
        if part.is_empty() {
            continue;
        }
        // The sections go up: one that takes more than those under it narrows the opening.
        narrower_above |= i > 0 && part.iter().any(wider_than_a_sliver);
        area = cut(&area, &over.regions, solidcraft_kernel_api::BoolOp::Cut)?;
        area.retain(wider_than_a_sliver);
        if area.is_empty() {
            return Err(if !opening {
                format!("`{reference}` goes round the part itself, so there is nothing to clear inside it: pick an edge of the opening")
            } else if over.top <= z + THIN_SLAB {
                format!("`{reference}`: the bottom is below the floor inside this edge, so nothing was cut: raise the bottom to that floor")
            } else {
                format!("`{reference}`: the part covers this opening from above, so the tool can't reach it from this side")
            });
        }
    }
    let unread = unread.into_iter().map(|(lo, hi)| (lo - level, hi - level)).collect();
    Ok(ClearedLoop { regions: area, body: b.name.clone(), sides, narrower_above, unread })
}

/// Whether `region` is wider somewhere than what two readings of one wall can leave between them.
pub(crate) fn wider_than_a_sliver(region: &Region2) -> bool {
    solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, std::slice::from_ref(region), -BESIDE).map_or(true, |r| !r.is_empty())
}

/// The area a facing toolpath stays inside of for the picked `reference`, and the body it is on:
/// a flat face's own, or what the loop of a picked edge runs round.
pub(super) fn face_outline(st: &ModelState, bodies: &[String], frame: &Frame, reference: &str) -> std::result::Result<(Vec<Region2>, String), String> {
    if names_edge(st, bodies, reference) {
        let found = edge_loops(st, bodies, frame, &[reference.to_string()], true)?;
        let (b, _) = locate(st, bodies, reference, RefKind::Edge)?;
        return Ok((found.loops.into_iter().map(|(r, _, _)| r).collect(), b.name.clone()));
    }
    let (b, face) = locate(st, bodies, reference, RefKind::Face)?;
    Ok((floor(frame, b, face, reference)?, b.name.clone()))
}

/// Whether a reference a pocket was given is an edge: a loop to clear inside, not a floor.
fn names_edge(st: &ModelState, bodies: &[String], reference: &str) -> bool {
    locate(st, bodies, reference, RefKind::Face).is_err() && locate(st, bodies, reference, RefKind::Edge).is_ok()
}

/// Whether the hole `lp` is the round one of `radius` about `center`, or most of it (a chamfered
/// mouth, a flat).
fn fills_disc(lp: &Loop2, center: Vec2, radius: f64) -> bool {
    use solidcraft_math::prelude::*;
    let near = 1e-2;
    !lp.segs.is_empty()
        && lp.segs.iter().all(|s| [s.start(), s.mid()].iter().all(|p| p.dist(center) <= radius + near))
        && Region2 { outer: lp.clone(), holes: Vec::new() }.area().abs() >= 0.5 * std::f64::consts::PI * radius * radius
}

/// The box round `lp`: its low and its high corner. `None` for a loop of nothing.
fn box_of(lp: &Loop2) -> Option<Window> {
    use solidcraft_math::prelude::*;
    lp.segs
        .iter()
        .map(|s| s.bounds())
        .map(|b| ([b.min.x, b.min.y], [b.max.x, b.max.y]))
        .reduce(|(a, b), (c, d)| ([a[0].min(c[0]), a[1].min(c[1])], [b[0].max(d[0]), b[1].max(d[1])]))
}

/// Whether two boxes stand apart by more than a hair.
fn boxes_apart(a: &Window, b: &Window) -> bool {
    (0..2).any(|k| a.0[k] > b.1[k] + BESIDE || b.0[k] > a.1[k] + BESIDE)
}

/// `section` with only what matters to a boolean that stays inside `at`: without the regions
/// whose boxes stand off all of `at`, nor the holes that do. A plate's section has every pocket of
/// the plate in it, and one floor meets one of them.
pub(super) fn section_near(section: &[Region2], at: &[Region2]) -> Vec<Region2> {
    let near: Vec<Window> = at.iter().filter_map(|r| box_of(&r.outer)).collect();
    let off = |lp: &Loop2| box_of(lp).is_some_and(|bx| near.iter().all(|n| boxes_apart(&bx, n)));
    let kept = section.iter().filter(|r| !off(&r.outer));
    kept.map(|r| Region2 { outer: r.outer.clone(), holes: r.holes.iter().filter(|h| !off(h)).cloned().collect() }).collect()
}

/// Whether `region` lies in `other`: a lower floor picked beside the one it opens in, which already
/// clears it.
fn lies_in(region: &Region2, other: &Region2) -> bool {
    use solidcraft_math::prelude::*;
    if matches!((box_of(&region.outer), box_of(&other.outer)), (Some(a), Some(b)) if boxes_apart(&a, &b)) {
        return false;
    }
    !region.outer.segs.is_empty()
        && region.outer.segs.iter().all(|s| {
            [s.start(), s.mid()].iter().all(|p| matches!(Solidcore.region_place(other, *p), Ok(RegionPlace::Inside | RegionPlace::Boundary)))
        })
}

/// Whether the picked floor `region` (of `face` of `b`) is closed in by the body's own walls: just
/// above the floor, its outline lies on or inside a hole of the body's section (a counterbore's
/// or a closed pocket's floor), never out where the part ends.
fn closed_in(frame: &Frame, b: &ModelBody, face: usize, region: &Region2) -> bool {
    use solidcraft_math::prelude::*;
    let Some(FaceSurface::Plane { point, .. }) = true_shape::face_surface(&b.body, face) else { return false };
    let floor = frame.height(point);
    let up = CLOSED_IN_ABOVE.max(section_clearance(b));
    let heights = [floor + up, floor + 3.0 * up, floor + 10.0 * up];
    let Ok(section) = section_clear(frame, b, &heights) else { return false };
    let section = section_near(&section, std::slice::from_ref(region));
    let points: Vec<Vec2> = region.outer.segs.iter().map(|sg| sg.start()).collect();
    // A free-form wall's outline is read as an arc by itself at the floor and above it.
    let around = b.body.topology().face_edge_loops(face).unwrap_or_default();
    let free = around.into_iter().flatten().any(|(e, _)| true_shape::is_free_form_edge(&b.body, e as usize));
    let loose = if free { resolve::TRUE_SHAPE } else { resolve::ON_PLANE };
    !points.is_empty()
        && section.iter().flat_map(|r| r.holes.iter()).any(|lp| {
            let Some(segs) = lp.segs.iter().rev().map(seg_reversed).collect::<Option<Vec<Seg2>>>() else { return false };
            let inside = Region2 { outer: Loop2 { segs }, holes: Vec::new() };
            points.iter().all(|p| {
                matches!(Solidcore.region_place(&inside, *p), Ok(RegionPlace::Inside | RegionPlace::Boundary))
                    || resolve::near_loop(&inside.outer, *p, loose)
            })
        })
}

/// Whether the part stands up beside the picked face `region` (of `face` of `b`), whatever sides
/// are open: a floor to cut, not a top or an outline the stock round it is cleared from.
fn walls_beside(frame: &Frame, b: &ModelBody, face: usize, region: &Region2) -> bool {
    let Some(FaceSurface::Plane { point, .. }) = true_shape::face_surface(&b.body, face) else { return false };
    let floor = frame.height(point);
    let up = CLOSED_IN_ABOVE.max(section_clearance(b));
    let Ok(section) = section_clear(frame, b, &[floor + up, floor + 3.0 * up, floor + 10.0 * up]) else { return false };
    let one = std::slice::from_ref(region);
    solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, one, BESIDE)
        .ok()
        .and_then(|round| Solidcore.region_boolean(&round, &section_near(&section, &round), solidcraft_kernel_api::BoolOp::Intersect, 1e-6).ok())
        .is_some_and(|met| !met.is_empty())
}

/// How the part's walls meet the floor at `bottom` round the `regions` read off the picked `faces`.
/// `around`: the part is what stays, and the stock round it is cleared. A part that can't be read counts
/// as sharp.
fn feet(st: &ModelState, bodies: &[String], frame: &Frame, faces: &[String], regions: &[Region2], around: bool, bottom: f64) -> Feet {
    use solidcraft_kernel_api::BoolOp;
    // Floors picked to be cut: whether a wall stands right at the edge of one.
    if !around && !faces.iter().any(|r| names_edge(st, bodies, r)) {
        let sharp = |reference: &String| {
            locate(st, bodies, reference, RefKind::Face)
                .and_then(|(b, i)| Ok(floor(frame, b, i, reference)?.iter().any(|r| walls_beside(frame, b, i, r))))
                .unwrap_or(true)
        };
        return if faces.iter().any(sharp) { Feet::Sharp } else { Feet::Drawn };
    }
    // Else whether the part spreads out just under the bottom, in what is cleared.
    let spreads = |b: &ModelBody| -> Option<bool> {
        let up = CLOSED_IN_ABOVE.max(section_clearance(b));
        let read = |way: f64| section_clear(frame, b, &[bottom + way * up, bottom + 3.0 * way * up, bottom + 10.0 * way * up]).ok();
        let (mut under, over) = (read(-1.0)?, read(1.0)?);
        if !around {
            under = Solidcore.region_boolean(&section_near(&under, regions), regions, BoolOp::Intersect, 1e-6).ok()?;
        }
        if !under.is_empty() && !over.is_empty() {
            under = Solidcore.region_boolean(&under, &over, BoolOp::Cut, 1e-6).ok()?;
        }
        Some(!solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, &under, -LEDGE).ok()?.is_empty())
    };
    let bodies: Vec<&ModelBody> = bodies.iter().filter_map(|n| st.body(n)).collect();
    if bodies.is_empty() || bodies.into_iter().any(|b| b.body.is_mesh() || spreads(b).unwrap_or(true)) { Feet::Sharp } else { Feet::NoFloor }
}

/// Half the width (mm) under which a ledge at the bottom of a cut is no floor for a wall to meet.
const LEDGE: f64 = 0.05;

/// The height of the flat face `face` of `b`.
fn height_of(frame: &Frame, b: &ModelBody, face: usize) -> Option<f64> {
    match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Plane { point, .. } => Some(frame.height(point)),
        _ => None,
    }
}

/// How far (mm) under the face `face` of `b` the bottom was set on purpose: measured from that very
/// face, with an offset below it.
fn cut_into(st: &ModelState, bodies: &[String], passes: &Passes, b: &ModelBody, face: usize) -> Option<f64> {
    let bottom = &passes.height_refs.as_deref()?.bottom;
    let HeightFrom::Face { face: from } = &bottom.from else { return None };
    let (of, index) = locate(st, bodies, from, RefKind::Face).ok()?;
    (bottom.offset < 0.0 && index == face && std::ptr::eq(of, b)).then_some(-bottom.offset)
}

/// A note for each picked floor of `cut_into` (its body, height and outline) that the part spreads
/// out from below, past a side no wall stands on: a sloped open end, or a step under the floor. The
/// toolpath stops there as at a wall, which nothing else says. `part` is what the tool is kept off at
/// the depth `bottom`.
fn open_ends_kept(st: &ModelState, frame: &Frame, cut_into: &[(String, f64, Region2)], part: &[Obstacle], bottom: f64) -> Vec<Finding> {
    use solidcraft_cam_toolpath::offset::offset_regions;
    use solidcraft_kernel_api::BoolOp;
    // Past a side by this much (mm) is past the part's own reading, which is never cut as a wall.
    const PAST: f64 = 0.05;
    // Less of it than this (square mm) is a corner, not a side.
    const CORNER: f64 = 0.1;
    let boolean = |a: &[Region2], b: &[Region2], op| Solidcore.region_boolean(a, b, op, 1e-6).ok();
    let kept = |(body, floor, region): &(String, f64, Region2)| -> Option<Finding> {
        let b = st.body(body)?;
        let below: Vec<Region2> = part.iter().filter(|o| o.name == *body && o.top > bottom + 1e-6).flat_map(|o| o.regions.iter().cloned()).collect();
        let outline = [Region2 { outer: region.outer.clone(), holes: Vec::new() }];
        let round = |by: f64| offset_regions(&Solidcore, &outline, by).ok();
        let band = boolean(&boolean(&round(3.0 * PAST)?, &round(PAST)?, BoolOp::Cut)?, &below, BoolOp::Intersect)?;
        if band.is_empty() {
            return None;
        }
        let up = CLOSED_IN_ABOVE.max(section_clearance(b));
        let walls = section_clear(frame, b, &[floor + up, floor + 3.0 * up, floor + 10.0 * up]).ok()?;
        let walls = if walls.is_empty() { walls } else { offset_regions(&Solidcore, &walls, 4.0 * PAST).ok()? };
        let past = if walls.is_empty() { band } else { boolean(&band, &walls, BoolOp::Cut)? };
        let side = past.iter().find(|r| region_area(r) > CORNER)?;
        let at = side.outer.segs.first().map(solidcraft_math::Seg2Geom::start)?;
        let text =
            "Below the floor you picked, the part stands out past this open side, so the side was cut as a wall. Check the stock left along it";
        Some(Finding { at: [at.x, at.y, bottom], kind: FindingKind::note(text, &[]) })
    };
    cut_into.iter().filter_map(kept).collect()
}

/// What the picked floor `region` stands beside. A top too narrow for the tool inside its own
/// outline is run off its sides, not left as "the tool doesn't fit"; from outside, a top is the
/// part that stays.
fn floor_sides(frame: &Frame, b: &ModelBody, face: usize, region: &Region2, from_outside: bool, tool: &Tool) -> FloorSides {
    if walls_beside(frame, b, face, region) {
        return if closed_in(frame, b, face, region) { FloorSides::Closed } else { FloorSides::Open };
    }
    let fits = |r: &Region2| {
        solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, std::slice::from_ref(r), -tool.diameter / 2.0).map_or(true, |c| !c.is_empty())
    };
    if from_outside || fits(region) { FloorSides::Outline } else { FloorSides::Open }
}

/// The picks of a pocket or 2D adaptive, read as areas to clear.
pub(crate) struct FloorPicks {
    /// Each area, and what stands beside it, index for index.
    pub(crate) regions: Vec<Region2>,
    pub(crate) floors: Vec<FloorSides>,
    /// The height of each picked floor; `None` for an area inside an edge.
    pub(crate) heights: Vec<Option<f64>>,
    /// A floor beside the part's walls, read from outside as the part that stays because the
    /// bottom is below it.
    pub(crate) stays: bool,
    /// The bodies they came from.
    used: Vec<String>,
    /// The picks that could not be read, each with why.
    pub(crate) left_out: Vec<(String, String)>,
    /// Openings wider below than the tool reaches from above, each at a point of it.
    narrower_above: Vec<[f64; 3]>,
    /// The red lines for the heights over an opening where the part could not be read, and for the
    /// floors cut into on purpose.
    unread: Vec<Finding>,
    /// How many of `unread` are floors cut into.
    cut_into: usize,
    /// Their open areas: the body, the floor's height and its outline.
    cut_floors: Vec<(String, f64, Region2)>,
}

/// Reads the picked `faces` (floors, or edges of an opening) to clear down to the bottom of `passes`.
pub(crate) fn floor_picks(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    tool: &Tool,
    faces: &[String],
    from_outside: bool,
    passes: &Passes,
) -> FloorPicks {
    sections_once(|| floor_picks_read(st, bodies, frame, tool, faces, from_outside, passes))
}

/// [`floor_picks`], reading every section it asks for.
fn floor_picks_read(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    tool: &Tool,
    faces: &[String],
    from_outside: bool,
    passes: &Passes,
) -> FloorPicks {
    let depth = passes.bottom + passes.axial_stock_to_leave;
    let mut out = FloorPicks {
        regions: Vec::new(),
        floors: Vec::new(),
        heights: Vec::new(),
        stays: false,
        used: Vec::new(),
        left_out: Vec::new(),
        narrower_above: Vec::new(),
        unread: Vec::new(),
        cut_into: 0,
        cut_floors: Vec::new(),
    };
    for reference in faces {
        if names_edge(st, bodies, reference) {
            match cleared_loop(st, bodies, frame, tool, reference, from_outside, depth) {
                Ok(read) => {
                    if read.narrower_above {
                        let start = read.regions.first().and_then(|r| r.outer.segs.first()).map(solidcraft_geom::Seg2Geom::start);
                        let at = start.map_or([0.0; 3], |p| [p.x, p.y, depth]);
                        out.narrower_above.push(at);
                    }
                    out.unread.extend(not_read_over(&read.body, "the bottom of the cut", &read.unread));
                    out.floors.extend(read.regions.iter().map(|_| read.sides));
                    out.heights.extend(read.regions.iter().map(|_| None));
                    out.regions.extend(read.regions);
                    out.used.push(read.body);
                }
                Err(why) => out.left_out.push((reference.clone(), why)),
            }
            continue;
        }
        match locate(st, bodies, reference, RefKind::Face).and_then(|(b, i)| {
            let z = height_of(frame, b, i);
            let over = z.is_some_and(|z| solidcraft_cam_toolpath::floor_over(z, solidcraft_cam_toolpath::lowest_cut(passes)));
            // One the bottom goes below is no floor to cut: from outside it is the part that stays
            // (SurfCAM row 215, 2026-12-24: the middle opening was cleared and the outside left).
            let side = |r: &Region2| match over && from_outside {
                true => FloorSides::Outline,
                false => floor_sides(frame, b, i, r, from_outside, tool),
            };
            let sides = |regions: &[Region2]| -> Vec<FloorSides> { regions.iter().map(side).collect() };
            // A top cleared round from outside is the part that stays, read as it is: filling its
            // holes and inside corners would leave stock there (Verify Vera, 2026-12-23).
            let mut regions = floor(frame, b, i, reference)?;
            let mut found = sides(&regions);
            if found.iter().any(|s| *s != FloorSides::Outline) || !from_outside {
                regions = cleared_floor(frame, b, i, reference)?;
                found = sides(&regions);
            }
            let stays = from_outside && over && regions.iter().any(|r| walls_beside(frame, b, i, r));
            let into = cut_into(st, bodies, passes, b, i).filter(|_| over && !from_outside);
            Ok((regions, found, b, z, stays, into))
        }) {
            Ok((regions, mut sides, b, z, stays, into)) => {
                if let Some(under) = into {
                    out.cut_into += 1;
                    for (side, r) in sides.iter_mut().zip(&regions).filter(|(side, _)| **side == FloorSides::Open) {
                        *side = FloorSides::CutInto;
                        out.cut_floors.extend(z.map(|z| (b.name.clone(), z, r.clone())));
                    }
                    let why = format!("The bottom is set {:.4} in below the floor you picked, so the cut goes into that floor", under / MM_PER_INCH);
                    out.unread.push(Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: b.name.clone(), why } });
                }
                out.heights.extend(regions.iter().map(|_| z.filter(|_| into.is_none())));
                out.stays |= stays;
                // A floor beside the part's walls is cut itself, never read as the part that stays
                // (George's SurfCAM bar, 2026-12-22, and Bill's face 31), off the sides it is open
                // on.
                out.floors.extend(sides);
                out.regions.extend(regions);
                out.used.push(b.name.clone());
            }
            Err(why) => out.left_out.push((reference.clone(), why)),
        }
    }
    // A floor opening in another picked one is cleared with it, where the two go to one height.
    let mut i = 0;
    while i < out.regions.len() {
        let cut = |j: usize| out.floors.get(j).is_some_and(|f| *f != FloorSides::Outline);
        let lies = |a: usize, b: usize| matches!((out.regions.get(a), out.regions.get(b)), (Some(a), Some(b)) if lies_in(a, b));
        let ends = |j: usize| out.heights.get(j).copied().flatten().map_or(passes.bottom, |z| z.max(passes.bottom));
        let within = |j: usize| j != i && cut(j) && !solidcraft_cam_toolpath::floor_over(ends(j), ends(i)) && lies(i, j) && !(j > i && lies(j, i));
        // The part's outline named by two of its edges is one outline.
        let again = |j: usize| !cut(j) && lies(i, j) && lies(j, i);
        if (cut(i) && (0..out.regions.len()).any(within)) || (!cut(i) && (0..i).any(again)) {
            out.regions.remove(i);
            out.floors.remove(i);
            out.heights.remove(i);
        } else {
            i += 1;
        }
    }
    out
}

/// How tool `tool` goes with the picks of `kind` in setup `setup`, for an operation that may not be
/// saved yet: the inside corners it can't reach into, and the places too narrow for it (2D
/// Pocket, 2D Adaptive and 2D Contour, off the picks as Generate reads them), and the tabs a
/// contour round them starts with. Generates nothing.
/// `None`: another operation, an open contour, or picks that can't be read.
pub fn picks_fit(s: &Session, setup: &str, editing: Option<&str>, tool: &str, kind: &OperationKind) -> Option<PicksRead> {
    begin_picks_fit(s, setup, editing, tool, kind)?.run(&AtomicBool::new(false))
}

/// What [`picks_fit`] reads off the picks.
#[derive(Clone, Debug, PartialEq)]
pub struct PicksRead {
    pub fit: ToolFit,
    /// The tabs a 2D Contour round these picks starts with ([`Tabs::starting`]): by the height of
    /// the tallest part body picked on, and the longest outline picked. `None`: another operation.
    pub tabs: Option<Tabs>,
    /// The raw stock standing beside the edges a 2D Contour goes round the outside of (mm, the most
    /// anywhere, square to them): what [`rough_passes`](solidcraft_cam_toolpath::stock_beside::rough_passes)
    /// counts its roughing passes from. `None` where it isn't known, or something before it may have
    /// cut there.
    pub stock_beside: Option<f64>,
}

/// Whether a contour in place `oi` of `setup` meets the raw stock: nothing before it in the setup
/// cuts beside the part. Taking the top down, holes, probing and marking don't.
fn meets_raw_stock(setup: &Setup, oi: usize) -> bool {
    setup.operations.iter().take(oi).filter(|o| !o.suppressed).all(|o| {
        matches!(
            o.kind.strategy(),
            Some(
                Strategy::Face { .. }
                    | Strategy::Drill { .. }
                    | Strategy::ThreadMill { .. }
                    | Strategy::Bore { internal: true, .. }
                    | Strategy::Trace { .. }
                    | Strategy::Scribe { .. }
                    | Strategy::Engrave(..)
                    | Strategy::Probe(..)
                    | Strategy::ManualNc(..)
            )
        )
    })
}

/// What [`picks_fit`] reads, taken off the design so it can be worked out away from the window's
/// thread: the part's sections take long on a big plate (Verify Vera, 2026-12-23).
pub struct PicksFitJob {
    st: Arc<ModelState>,
    bodies: Vec<String>,
    frame: Frame,
    tool: Tool,
    strategy: Strategy,
    stock: Option<StockShape>,
}

/// The read [`picks_fit`] makes, not made yet. `None` where there is none to make.
pub fn begin_picks_fit(s: &Session, setup: &str, editing: Option<&str>, tool: &str, kind: &OperationKind) -> Option<PicksFitJob> {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = kind else { return None };
    if !matches!(strategy, Strategy::Pocket2d { .. } | Strategy::Adaptive2d { .. } | Strategy::Contour2d { .. }) {
        return None;
    }
    let program = &s.doc.manufacture;
    let tool = program.tool(tool)?;
    let setup = match editing {
        Some(op) => program.setups.iter().find(|x| x.operations.iter().any(|o| o.id == op)),
        None => program.setups.iter().find(|x| x.id == setup),
    }?;
    let frame = Frame::of_operation(&setup.wcs, &unsaved(editing, tool, kind)).ok()?;
    let st = s.world_state().ok()?;
    let oi = editing.and_then(|op| setup.operations.iter().position(|o| o.id == op)).unwrap_or(setup.operations.len());
    let plane = match kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let contour = matches!(strategy, Strategy::Contour2d { .. });
    let stock = if contour && meets_raw_stock(setup, oi) { StockShape::of(&super::manufacture::outline_of_stock(s, setup), plane.as_ref()) } else { None };
    let bodies = super::manufacture_own_model::machined_in_form(&st, setup, editing, kind);
    Some(PicksFitJob { st, bodies, frame, tool: tool.clone(), strategy: strategy.clone(), stock })
}

impl PicksFitJob {
    /// The answer; `None` as [`picks_fit`] says, or once `stop` is set.
    pub fn run(&self, stop: &AtomicBool) -> Option<PicksRead> {
        fit_of(&self.st, &self.bodies, &self.frame, &self.tool, &self.strategy, self.stock.as_ref(), stop)
    }
}

fn fit_of(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    tool: &Tool,
    strategy: &Strategy,
    stock: Option<&StockShape>,
    stop: &AtomicBool,
) -> Option<PicksRead> {
    let (Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. } | Strategy::Contour2d { passes, .. }) = strategy else {
        return None;
    };
    // Each area with the side its tool is on, and the heights its open sides are read at.
    let mut areas: Vec<(Region2, Side, Option<f64>)> = Vec::new();
    let mut tabs = None;
    // The most stock beside the edges cut round the outside, once there is one.
    let mut beside: Option<f64> = None;
    let mut more = |mm: f64| beside = Some(beside.map_or(mm, |most: f64| most.max(mm)));
    let starting_tabs = |used: &[String], loops: &mut dyn Iterator<Item = &Region2>| {
        let tall = |id: &String| st.body(id).and_then(|b| span(b.edge_points().iter().flat_map(|(_, pts)| pts.iter().map(|p| frame.height(*p)))));
        let plate = used.iter().filter_map(tall).map(|(lo, hi)| hi - lo).fold(0.0, f64::max);
        Tabs::starting(plate, loops.map(|r| outline_length(&r.outer)).fold(0.0, f64::max))
    };
    match strategy {
        Strategy::Pocket2d { faces, .. } | Strategy::Adaptive2d { faces, .. } => {
            let from_outside = matches!(strategy, Strategy::Adaptive2d { from_outside: true, .. });
            let read = floor_picks(st, bodies, frame, tool, faces, from_outside, passes);
            areas.extend(read.regions.into_iter().zip(read.floors).map(|(r, sides)| match sides {
                FloorSides::Outline if from_outside => (r, Side::Outside, None),
                FloorSides::Open | FloorSides::CutInto => (r, Side::Inside, Some(passes.bottom)),
                _ => (r, Side::Inside, None),
            }));
        }
        Strategy::Contour2d { silhouette: Some(around), .. } => {
            let seen = super::manufacture_silhouette::seen(st, bodies, around, frame, Stop::on(stop)).ok()?;
            if let Some(stock) = stock {
                seen.regions.iter().for_each(|r| more(stock.round(&r.outer)));
            }
            tabs = Some(starting_tabs(&seen.bodies, &mut seen.regions.iter()));
            areas.extend(seen.regions.into_iter().map(|r| (r, Side::Outside, None)));
        }
        Strategy::Contour2d { edges, .. } if !edges.is_empty() => {
            let (by_side, _) = contour_by_side(st, bodies, frame, strategy).ok()?;
            let mut used = Vec::new();
            for one in if by_side.is_empty() { std::slice::from_ref(strategy) } else { &by_side } {
                let Strategy::Contour2d { edges, side, open_chain, .. } = one else { continue };
                if *open_chain {
                    // Whole loops picked with Open chain on are cut round, each on its own air side.
                    let read = edge_chains(st, bodies, frame, edges, *side, None).ok()?;
                    let round = if *side == Side::On { Side::On } else { Side::Outside };
                    if let Some(stock) = stock {
                        read.chains.iter().filter(|c| c.outside_area && !c.on).for_each(|c| more(stock.beside(&c.chain)));
                        read.closed.iter().filter(|_| round == Side::Outside).for_each(|r| more(stock.round(&r.outer)));
                    }
                    areas.extend(read.closed.into_iter().map(|r| (r, round, None)));
                    areas.extend(read.closed_openings.into_iter().map(|r| (r, Side::Inside, None)));
                    used.extend(read.used);
                } else {
                    let read = edge_loops(st, bodies, frame, edges, true).ok()?;
                    if let Some(stock) = stock.filter(|_| *side == Side::Outside) {
                        read.loops.iter().for_each(|(r, _, _)| more(stock.round(&r.outer)));
                    }
                    areas.extend(read.loops.into_iter().map(|(r, _, _)| (r, *side, read.top.filter(|_| *side == Side::Inside))));
                    used.extend(read.used);
                }
            }
            if !areas.is_empty() {
                tabs = Some(starting_tabs(&used, &mut areas.iter().map(|(r, _, _)| r)));
            }
        }
        _ => return None,
    }
    let mut fit = ToolFit::default();
    for (region, side, open_at) in &areas {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let region = std::slice::from_ref(region);
        let open = match open_at {
            Some(z) => open_sides(st, bodies, frame, region, *z).ok()?,
            None => Vec::new(),
        };
        let quit = solidcraft_cam_toolpath::Stop::on(stop);
        let one = tool_fit(&Solidcore, region, *side, tool.diameter / 2.0, passes.radial_stock_to_leave, &open, quit).ok()?;
        fit = fit.with(one);
    }
    (fit.pockets > 0 || tabs.is_some() || beside.is_some()).then_some(PicksRead { fit, tabs, stock_beside: beside })
}

/// How close beside a floor (mm) [`walls_beside`] looks for the part's walls.
const BESIDE: f64 = 0.01;

/// A red finding for every picked floor of a pocket or adaptive that `made` leaves uncut, whatever
/// the cause (George's SurfCAM bar, 2026-12-22: the floor was left whole, nothing said so, and the
/// drills after it came down through it at rapid). A face the operation goes below as an outline
/// from outside the stock (a top with no wall beside it) is meant to stay. A toolpath not made at
/// all already says so in red.
/// Beside them, whether every pick was looked at: only then does no finding mean each got a cut.
fn floors_not_cut(st: &ModelState, bodies: &[String], frame: &Frame, strategy: &Strategy, tool: &Tool, made: &Toolpath) -> (Vec<Finding>, bool) {
    sections_once(|| floors_left(st, bodies, frame, strategy, tool, made))
}

/// [`floors_not_cut`], reading every section it asks for.
fn floors_left(st: &ModelState, bodies: &[String], frame: &Frame, strategy: &Strategy, tool: &Tool, made: &Toolpath) -> (Vec<Finding>, bool) {
    let (faces, passes, from_outside) = match strategy {
        Strategy::Pocket2d { faces, passes, .. } => (faces, passes, false),
        Strategy::Adaptive2d { faces, passes, from_outside, .. } => (faces, passes, *from_outside),
        _ => return (Vec::new(), false),
    };
    // A rest operation leaves what the tool before it cut: read from its own moves that would be a
    // floor left (Verify Vera, 2026-12-23). Whoever wires 2D rest in reads the stock here.
    let rest = matches!(strategy, Strategy::Pocket2d { rest: true, .. } | Strategy::Adaptive2d { rest: true, .. });
    if rest || made.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        return (Vec::new(), false);
    }
    // A fixture or another part in the way is named where it stands: only a floor left whole is
    // said again here.
    let kept_off = made.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. } | FindingKind::PartBlocked { .. }));
    let depth = passes.bottom + passes.axial_stock_to_leave;
    // Read before the loop: with every pick a floor, From outside clears the picks themselves.
    // One the bottom is below is read as the part that stays.
    let over = |(b, face): (&ModelBody, usize)| {
        let z = height_of(frame, b, face).filter(|z| solidcraft_cam_toolpath::floor_over(*z, solidcraft_cam_toolpath::lowest_cut(passes)))?;
        (from_outside || cut_into(st, bodies, passes, b, face).is_none()).then_some(z)
    };
    let beside = |(b, face): (&ModelBody, usize), reference: &str| {
        over((b, face)).is_none() && floor(frame, b, face, reference).is_ok_and(|regions| regions.iter().all(|r| walls_beside(frame, b, face, r)))
    };
    let outside = from_outside && !faces.iter().filter_map(|f| Some((locate(st, bodies, f, RefKind::Face).ok()?, f))).all(|(at, f)| beside(at, f));
    let (mut out, mut all_read) = (Vec::new(), !faces.is_empty());
    for reference in faces {
        if names_edge(st, bodies, reference) {
            let Ok(read) = cleared_loop(st, bodies, frame, tool, reference, from_outside, depth) else {
                all_read = false;
                continue;
            };
            if read.sides == FloorSides::Outline {
                continue;
            }
            for region in &read.regions {
                let Some(left) = solidcraft_cam_toolpath::uncut::uncut(&Solidcore, region, &made.moves, tool.diameter / 2.0, depth) else { continue };
                if !left.most && kept_off {
                    continue;
                }
                let why = match left.most {
                    true => "no pass at the bottom depth goes over the inside of this edge, so its stock is still there",
                    false => "part of the inside of this edge is left: no pass at the bottom depth goes over it here",
                };
                let kind = FindingKind::PickLeftOut { pick: reference.clone(), why: why.to_string() };
                out.push(Finding { at: [left.at.x, left.at.y, depth], kind });
            }
            continue;
        }
        // A pick that could not be read is already named in red.
        let Ok((b, face)) = locate(st, bodies, reference, RefKind::Face) else {
            all_read = false;
            continue;
        };
        let over = over((b, face));
        if outside && over.is_some() {
            continue;
        }
        // A floor over the bottom is cut to itself.
        let depth = over.map_or(depth, |z| z + passes.axial_stock_to_leave);
        // From outside a top is the part that stays, read as it is.
        let Ok(regions) = (if outside && !beside((b, face), reference) { floor(frame, b, face, reference) } else { cleared_floor(frame, b, face, reference) }) else {
            all_read = false;
            continue;
        };
        for region in &regions {
            let Some(left) = solidcraft_cam_toolpath::uncut::uncut(&Solidcore, region, &made.moves, tool.diameter / 2.0, depth) else { continue };
            if (!left.most && kept_off) || (outside && !walls_beside(frame, b, face, region)) {
                continue;
            }
            let why = match (left.most, outside) {
                (true, true) => {
                    "From outside clears the stock around the top you picked, and this floor beside the part's walls was not reached: pick it in a toolpath of its own"
                }
                (true, false) => "no pass at the bottom depth goes over this floor, so its stock is still there",
                (false, _) => "part of this floor is left: no pass at the bottom depth goes over it here",
            };
            let kind = FindingKind::PickLeftOut { pick: reference.clone(), why: why.to_string() };
            out.push(Finding { at: [left.at.x, left.at.y, depth], kind });
        }
    }
    (out, all_read)
}

/// Turns what a roughing says of a stretch or a corner it leaves into plain words that are only
/// worth knowing: a later toolpath cuts there. Only where `all_cut` (every pick was looked at and
/// has a cut over it): a pick left whole, one that couldn't be read, and anything a finish leaves
/// stay as they are.
fn quiet_stretches(strategy: &Strategy, all_cut: bool, made: &mut Toolpath) {
    let roughs = match strategy {
        Strategy::Adaptive2d { rest: false, .. } => true,
        Strategy::Pocket2d { rest: false, passes, .. } => passes.radial_stock_to_leave > 0.0,
        _ => false,
    };
    if !roughs || !all_cut || !made.moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid)) {
        return;
    }
    for f in &mut made.findings {
        let height = f.at[2];
        f.kind = match &f.kind {
            FindingKind::FixtureBlocked { fixture, .. } => {
                FindingKind::note(format!("{fixture} keeps the tool off some of the stock, which is left there at height {{}}"), &[height])
            }
            FindingKind::NoEntry { helix_diameter } => FindingKind::note(ROUGH_NO_ENTRY, &[*helix_diameter]),
            FindingKind::Unreached => FindingKind::note(ROUGH_UNREACHED, &[]),
            FindingKind::TooNarrow { needs } => FindingKind::note(ROUGH_TOO_NARROW, &[*needs]),
            _ => continue,
        };
    }
}

const ROUGH_NO_ENTRY: &str = "No room to come down in this spot, which takes {} across: its stock is left for a smaller tool";
const ROUGH_UNREACHED: &str = "The tool doesn't reach this spot: its stock is left for a smaller tool";
const ROUGH_TOO_NARROW: &str = "This spot is too narrow for the tool, which needs {}: its stock is left for a smaller tool";

/// How far above a floor (mm) [`closed_in`] reads the walls round it.
const CLOSED_IN_ABOVE: f64 = 1e-3;

pub(super) fn seg_reversed(s: &Seg2) -> Option<Seg2> {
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
/// face's top. With `any_level` (a contour) every other level edge is read the same way, at its
/// own height, whatever faces meet there.
pub(crate) struct EdgeLoops {
    /// The loops' regions, each with whether it is a hole's loop (turned round) and its height
    /// (the flat face's, or the top of the modelled chamfer the edge is under).
    pub(crate) loops: Vec<(Region2, bool, f64)>,
    /// How wide the modelled chamfer each of `loops` stands under is across the top (mm, from
    /// the wall), index for index; 0 for an edge of a flat face.
    pub(crate) modelled: Vec<f64>,
    /// The bodies they came from.
    used: Vec<String>,
    /// The height of the first edge, or of the top of the first modelled chamfer.
    top: Option<f64>,
    /// Edges whose loop could not be closed, said as findings (where, in words).
    pub(crate) findings: Vec<Finding>,
    /// Modelled chamfers the picks stand on: where, and the face's angle from the tool axis
    /// (radians), to check against the tool.
    chamfers: Vec<([f64; 3], f64)>,
    /// How much of each of `loops` was picked (mm along its edges), index for index.
    picked_length: Vec<f64>,
    /// Points along the picked edges, each with which of `loops` it is on.
    picked_at: Vec<(usize, Vec2)>,
    /// The body and the whole area of the flat face each of `loops` goes round, its holes left out
    /// of it. `None` for a hole's loop, or one read off a section.
    faces: Vec<Option<(String, Region2)>>,
    /// The picks on each of `loops`, index for index.
    pub(crate) picks: Vec<Vec<String>>,
}

impl EdgeLoops {
    /// The faces a picked outline stands inside, down to `bottom`: a pass round an island in a
    /// moat is kept out of the moat's far wall, which is the face round it, picked too (Verify
    /// Vera, 2026-12-23: nothing stands over the picks there, so nothing else kept it out).
    fn round_the_picks(&self, bottom: f64) -> Vec<OwnSection> {
        let mut out = Vec::new();
        for (i, ((_, _, top), face)) in self.loops.iter().zip(&self.faces).enumerate() {
            let Some((name, face)) = face else { continue };
            let holds = |r: &Region2| solidcraft_cam_toolpath::contour::stands_inside(&Solidcore, r, face).unwrap_or(false);
            if top - bottom >= THIN_SLAB && self.loops.iter().enumerate().any(|(j, (r, _, _))| i != j && holds(r)) {
                out.push(OwnSection { name: name.clone(), regions: vec![face.clone()], bottom, top: *top, over: None });
            }
        }
        out
    }

    /// The note for an outside contour whose picked edge the tool never gets to, `reach` off it
    /// (the tool's radius and the stock left), because another picked outline touches it or
    /// stands closer than the tool: the two are cut round as one (Verify Vera, 2026-12-23: never
    /// silent). Once per operation, at the first such place.
    fn joined_outlines_note(&self, reach: f64) -> Option<Finding> {
        use solidcraft_math::prelude::*;
        let place = |region: &Region2, p: Vec2| Solidcore.region_place(region, p).ok();
        let off = |region: &Region2, p: Vec2| region.outer.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
        self.picked_at.iter().find_map(|(i, p)| {
            let (region, _, z) = self.loops.get(*i)?;
            let seg = region.outer.segs.iter().min_by(|a, b| a.distance_to(*p).total_cmp(&b.distance_to(*p)))?;
            let t = seg.closest_param(*p);
            let at = seg.point_at(t);
            let along = seg.part(t, 1.0).start_tangent().normalized().or_else(|| seg.end_tangent().normalized())?;
            // The area is on the left of its outline.
            let centre = at + Vec2::new(along.y, -along.x) * reach;
            let beside = self.loops.iter().enumerate().filter(|(j, _)| j != i).map(|(_, (other, _, _))| other).find(|other| {
                // An outline round this one (a boss on a picked floor) is cut on its own.
                place(other, at) != Some(RegionPlace::Inside)
                    && (place(other, centre) == Some(RegionPlace::Inside) || off(other, centre) < reach - 1e-3)
            })?;
            let text = if off(beside, at) < 1e-3 {
                "Two picked outlines touch, so they are cut round as one: the wall between them is not cut. Make one Contour for each"
            } else {
                "Two picked outlines stand closer together than the tool, so they are cut round as one: the wall between them is not cut"
            };
            Some(Finding { at: [at.x, at.y, *z], kind: FindingKind::note(text, &[]) })
        })
    }

    /// The note for a loop cut all the way round when only some of its edges were picked, once per
    /// operation, at the first such loop (Integrator Iggy, 2026-12-23: never silent).
    fn whole_loop_note(&self) -> Option<Finding> {
        use solidcraft_math::prelude::*;
        let part = |((region, _, z), picked): (&(Region2, bool, f64), &f64)| {
            let round: f64 = region.outer.segs.iter().map(|s| s.length()).sum();
            let start = region.outer.segs.first()?.start();
            (*picked < round * MOST_OF_A_LOOP).then_some([start.x, start.y, *z])
        };
        let at = self.loops.iter().zip(&self.picked_length).find_map(part)?;
        let text = "Only some edges of an outline are picked, and the whole outline is cut: tick Open chain to cut only the picked edges";
        Some(Finding { at, kind: FindingKind::note(text, &[]) })
    }
}

/// The share of a loop's length that counts as all of it: an arc's edge is measured between points
/// along it, a little short.
const MOST_OF_A_LOOP: f64 = 0.95;

/// A modelled chamfer along an edge: the chamfer face, its angle from the tool axis (radians),
/// when the edge borders such a face and a wall along the tool axis.
fn modelled_chamfer(b: &ModelBody, frame: &Frame, faces: &[u32]) -> Option<(usize, f64)> {
    let along = |v: Vec3| dot(arr(v), frame.z);
    let mut chamfer = None;
    let mut wall = false;
    for f in faces.iter().map(|f| *f as usize) {
        match true_shape::face_surface(&b.body, f) {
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

/// A modelled chamfer one picked edge stands under.
#[derive(Clone, Copy)]
struct Modelled {
    /// The chamfer face's top, and how wide it is across the top (mm).
    top: f64,
    across: f64,
    /// Its angle from the tool axis (radians).
    angle: f64,
    /// Where, for a finding.
    at: [f64; 3],
}

/// What a level edge is to a chamfer.
enum ChamferEdge {
    /// An edge of a flat face square to the tool: chamfered at its own height.
    Flat,
    /// The bottom of a chamfer already modelled.
    Under(Modelled),
    /// Neither (where a wall runs into a radius).
    Other,
}

/// What the level edge `reference`, at height `z`, is to a chamfer.
fn chamfer_edge(st: &ModelState, bodies: &[String], frame: &Frame, reference: &str, z: f64) -> std::result::Result<ChamferEdge, String> {
    let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
    let all = b.edge_points();
    let Some((faces, pts)) = all.get(index) else { return Ok(ChamferEdge::Other) };
    let flat = faces.iter().any(|f| {
        matches!(true_shape::face_surface(&b.body, *f as usize), Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9)
    });
    if flat {
        return Ok(ChamferEdge::Flat);
    }
    Ok(modelled_chamfer(b, frame, faces).map_or(ChamferEdge::Other, |(chamfer, angle)| {
        let top = span(face_edge_points(b, chamfer).into_iter().map(|p| frame.height(p))).map_or(z, |(_, top)| top);
        let first = pts.first().map(|p| frame.point_in(arr(*p))).unwrap_or([0.0; 3]);
        // Across the top: its height over the edge times the tangent of its angle from the tool
        // axis (a 45° chamfer is as wide as it is tall).
        let across = (top - z).max(0.0) * angle.tan();
        ChamferEdge::Under(Modelled { top, across: if across.is_finite() { across } else { 0.0 }, angle, at: [first[0], first[1], top] })
    }))
}

/// An edge whose points lie within this of one height (mm, .00002 in) is level, and edges that near
/// one another in height are at one height: a part stitched from loose faces has no truer ones.
const LOOSE_LEVEL: f64 = 5e-4;

/// The first of `faces` that is flat and square to the tool axis, with its height.
fn level_face(frame: &Frame, b: &ModelBody, faces: &[u32]) -> Option<(usize, f64)> {
    faces.iter().map(|f| *f as usize).find_map(|f| match true_shape::face_surface(&b.body, f) {
        Some(FaceSurface::Plane { point, normal }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9 => Some((f, frame.height(point))),
        _ => None,
    })
}

/// The outlines of `b`'s flat face `face` at height `z`, their corners closed; none where the
/// kernel can't read them.
pub(super) fn face_outlines(frame: &Frame, b: &ModelBody, face: usize, z: f64) -> std::result::Result<Vec<Region2>, String> {
    let plane = frame.plane_at(z)?;
    let on = |tol: f64| -> Vec<Region2> {
        let on = Solidcore.planar_faces_on(&b.body, &plane, tol).unwrap_or_default();
        on.into_iter().filter(|f| f.face == face).flat_map(|f| f.regions).collect()
    };
    let exact = on(resolve::ON_PLANE);
    Ok(resolve::closed(if exact.is_empty() { on(LOOSE_LEVEL) } else { exact }))
}

/// `b`'s outline at height `z`, joined where its edges miss each other by a hair; none where the
/// kernel can't read it.
fn outline_at(frame: &Frame, b: &ModelBody, z: f64) -> Vec<Region2> {
    let Ok(plane) = frame.plane_at(z) else { return Vec::new() };
    let joined = |join| resolve::section_regions_joined(&Solidcore, &b.body, &plane, join).ok();
    resolve::section_regions(&Solidcore, &b.body, &plane).ok().or_else(|| section_joins(frame, b, z).find_map(joined)).unwrap_or_default()
}

/// Why an edge that climbs is left out of a contour.
const NO_UPRIGHT_WALL: &str =
    "is not level and no upright wall runs along it, so it can't be followed as seen from above: pick a level edge of the same wall";

/// Of the bodies with a pick among `edges` that climbs: the heights to look at for the wall their
/// picks run along, clear under the lowest of them and clear over the highest. Seen down the tool
/// axis an edge of an upright wall lies on the wall's own outline, level or not.
fn climbing(st: &ModelState, bodies: &[String], frame: &Frame, edges: &[String]) -> Vec<(String, [f64; 2])> {
    let mut out: Vec<(String, [f64; 2], bool)> = Vec::new();
    for reference in edges {
        let Ok((b, index)) = locate(st, bodies, reference, RefKind::Edge) else { continue };
        let all = b.edge_points();
        let Some((lo, hi)) = all.get(index).and_then(|(_, pts)| span(pts.iter().map(|p| frame.height(*p)))) else { continue };
        let climbs = hi - lo > LOOSE_LEVEL;
        match out.iter_mut().find(|(name, ..)| *name == b.name) {
            Some((_, at, any)) => (*at, *any) = ([at[0].min(lo), at[1].max(hi)], *any || climbs),
            None => out.push((b.name.clone(), [lo, hi], climbs)),
        }
    }
    out.retain(|(.., any)| *any);
    out.into_iter().map(|(name, at, _)| (name, at)).collect()
}

/// The heights to look for the upright wall along an edge from `lo` to `hi` of `b`, one of `climbing`'s
/// bodies: under and over all its picks, so that those round one wall are read as one loop, then under and
/// over the edge itself. None for a body whose picks are all level.
fn beside_climbing(b: &ModelBody, climbing: &[(String, [f64; 2])], lo: f64, hi: f64) -> Vec<f64> {
    let Some((_, [low, high])) = climbing.iter().find(|(name, _)| *name == b.name) else { return Vec::new() };
    let step = 3.0 * CHAIN_PROBE.max(section_clearance(b));
    let mut at = vec![low - step, high + step];
    if hi - lo > LOOSE_LEVEL {
        at.extend([lo - step, hi + step].into_iter().filter(|z| *z != low - step && *z != high + step));
    }
    at
}

/// [`outline_at`] read once for each body and height, however many picks ask.
fn outline_once(had: &mut Vec<(String, u64, Vec<Region2>)>, frame: &Frame, b: &ModelBody, z: f64) -> Vec<Region2> {
    if let Some((.., regions)) = had.iter().find(|(name, at, _)| *name == b.name && *at == z.to_bits()) {
        return regions.clone();
    }
    let regions = outline_at(frame, b, z);
    had.push((b.name.clone(), z.to_bits(), regions.clone()));
    regions
}

pub(crate) fn edge_loops(st: &ModelState, bodies: &[String], frame: &Frame, edges: &[String], any_level: bool) -> std::result::Result<EdgeLoops, String> {
    use solidcraft_math::prelude::*;
    let mut found = EdgeLoops {
        loops: Vec::new(),
        modelled: Vec::new(),
        used: Vec::new(),
        top: None,
        findings: Vec::new(),
        chamfers: Vec::new(),
        picked_length: Vec::new(),
        picked_at: Vec::new(),
        faces: Vec::new(),
        picks: Vec::new(),
    };
    let mut picked: Vec<(String, Option<usize>, u64, usize, usize)> = Vec::new();
    let mut measured: Vec<(String, usize)> = Vec::new();
    let climbing = if any_level { climbing(st, bodies, frame, edges) } else { Vec::new() };
    let mut outlines = Vec::new();
    'picks: for reference in edges {
        let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
        let all = b.edge_points();
        let (faces, pts) =
            all.get(index).ok_or_else(|| format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"))?;
        let (lo, hi) = span(pts.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}`: the edge has no points"))?;
        let climbs = hi - lo > LOOSE_LEVEL;
        if climbs && !any_level {
            return Err(format!("`{reference}` is not level: a 2D contour follows edges at right angles to the tool axis"));
        }
        let level = level_face(frame, b, faces);
        let mut z = level.map(|(_, z)| z).filter(|z| (z - lo).abs() < LOOSE_LEVEL && (z - hi).abs() < LOOSE_LEVEL).unwrap_or((lo + hi) / 2.0);
        let local: Vec<Vec2> = pts
            .iter()
            .map(|p| {
                let q = frame.point_in(arr(*p));
                Vec2::new(q[0], q[1])
            })
            .collect();
        let tol = if true_shape::is_free_form_edge(&b.body, index) { resolve::TRUE_SHAPE } else { resolve::ON_PLANE };
        // A corner that was closed moved by a hair, and the edge's own points didn't.
        let on_loop = |lp: &Region2| edge_on_loop(lp, &local, tol) || edge_on_loop(lp, &local, CHAIN_PROBE);
        // The loops to look in: the flat face's own outline, or for an edge under a modelled
        // chamfer, the part's section at the edge's height (the wall's outline there), then a
        // hair below it should the section through the edge itself not be read.
        let holds = |regions: &[Region2]| {
            let mut loops = regions.iter().flat_map(|r| std::iter::once(&r.outer).chain(&r.holes));
            loops.any(|lp| on_loop(&Region2 { outer: lp.clone(), holes: Vec::new() }))
        };
        // A straight edge is read as its two ends, and one over the part can have both on the outline.
        let middle = if let [p, q] = local[..] { vec![(p + q) * 0.5] } else { Vec::new() };
        let along_wall = |regions: &[Region2]| {
            let mut loops = regions.iter().flat_map(|r| std::iter::once(&r.outer).chain(&r.holes));
            loops.any(|lp| {
                let alone = Region2 { outer: lp.clone(), holes: Vec::new() };
                on_loop(&alone) && (edge_on_loop(&alone, &middle, tol) || edge_on_loop(&alone, &middle, CHAIN_PROBE))
            })
        };
        let (face, regions, loop_top, modelled): (Option<usize>, Vec<Region2>, f64, f64) = 'read: {
            for at in beside_climbing(b, &climbing, lo, hi) {
                let regions = outline_once(&mut outlines, frame, b, at);
                if along_wall(&regions) {
                    z = at;
                    break 'read (None, regions, at, 0.0);
                }
            }
            if climbs {
                let why = format!("`{reference}` {NO_UPRIGHT_WALL}");
                found.findings.push(Finding { at: [0.0; 3], kind: FindingKind::PickLeftOut { pick: reference.clone(), why } });
                continue 'picks;
            }
            match level {
                Some((face, _)) => (Some(face), resolve::lines_and_arcs(face_outlines(frame, b, face, z)?, resolve::TRUE_SHAPE), z, 0.0),
                None => {
                    if !any_level && modelled_chamfer(b, frame, faces).is_none() {
                        return Err(format!(
                            "`{reference}` is not on a flat face square to the tool axis or along the bottom of a modelled chamfer: pick an edge of a flat face"
                        ));
                    }
                    let mut regions = Vec::new();
                    let step = 1e-3_f64.max(section_clearance(b));
                    for at in [z, z - step, z + step] {
                        regions = outline_at(frame, b, at);
                        if holds(&regions) {
                            break;
                        }
                    }
                    // Any other level edge (a circle between a straight cylinder and a radius): the
                    // part's outline there, at the edge's own height.
                    let ChamferEdge::Under(m) = chamfer_edge(st, bodies, frame, reference, z)? else { break 'read (None, regions, z, 0.0) };
                    found.top.get_or_insert(m.top);
                    found.chamfers.push((m.at, m.angle));
                    (None, regions, m.top, m.across)
                }
            }
        };
        found.top.get_or_insert(z);
        // An edge picked twice counts once.
        let again = measured.contains(&(b.name.clone(), index));
        let along: f64 = if again { 0.0 } else { local.windows(2).map(|w| w[0].dist(w[1])).sum() };
        measured.push((b.name.clone(), index));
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
                if !on_loop(&alone) {
                    continue;
                }
                hit = true;
                // One loop once, however many of its edges are picked.
                let key = (b.name.clone(), face, if face.is_some() { 0 } else { z.to_bits() }, ri, li);
                let which = picked.iter().position(|k| *k == key).unwrap_or(picked.len());
                found.picked_at.extend(local.windows(2).flat_map(|w| [0.25, 0.5, 0.75].map(|t| (which, w[0] + (w[1] - w[0]) * t))));
                if let Some(i) = picked.iter().position(|k| *k == key) {
                    if let Some(l) = found.picked_length.get_mut(i) {
                        *l += along;
                    }
                    if let Some(p) = found.picks.get_mut(i) {
                        p.push(reference.clone());
                    }
                    continue;
                }
                picked.push(key);
                found.picked_length.push(along);
                found.picks.push(vec![reference.clone()]);
                found.faces.push((li == 0 && face.is_some()).then(|| (b.name.clone(), region.clone())));
                found.loops.push((alone, li > 0, loop_top));
                found.modelled.push(modelled);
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
        if let Some(FindingKind::PickLeftOut { why, .. }) = found.findings.first().map(|f| &f.kind) {
            return Err(why.clone());
        }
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
/// `tol` is [`resolve::ON_PLANE`], or [`resolve::TRUE_SHAPE`] for the points of a free-form edge,
/// which run that close to the arc or line the outline has for it.
fn edge_on_loop(alone: &Region2, points: &[Vec2], tol: f64) -> bool {
    points
        .iter()
        .all(|p| matches!(Solidcore.region_place(alone, *p), Ok(RegionPlace::Boundary)) || resolve::near_loop(&alone.outer, *p, tol))
}

/// The picked `edges` of a 2D contour with `open_chain` set, read as open chains (Verify Vera,
/// 2026-12-20). Each edge lies on a flat face at right angles to the tool axis, as for
/// [`edge_loops`]; the edges picked on one loop of that face are joined end to end into runs.
/// Picks covering a whole loop give that loop's area (cut round as a closed contour, with a
/// note), read for its air side like a run: a hole is cut from inside, an outline from outside,
/// in one operation. The side of each run that is air at its height is read exactly from the bodies' sections
/// just above and just below it: the air side meets less material. A run whose sides read the
/// same (both air, both metal), a run on a mesh body, or a fork (three or more ends at one point)
/// is left out with the reason. `side` then places the tool: `Outside` on the air side, `On`
/// on the edge; `Inside` (the metal side, which is the part) leaves every run out red.
///
/// `groups` (a chamfer's) gives each pick's group: a run never crosses from one group to another,
/// so edges under chamfers of two sizes are two runs. Its whole loops are handed back unread in
/// [`EdgeChains::closed_picks`], since a chamfer reads its own loops' sides ([`edge_loops`]).
pub(crate) struct EdgeChains {
    pub chains: Vec<solidcraft_cam_toolpath::open_chain::OpenChain>,
    /// The whole loops picked whose air is outside them (or cut on the line).
    pub closed: Vec<Region2>,
    /// The whole loops picked whose air is inside them: holes and pocket walls.
    pub closed_openings: Vec<Region2>,
    pub used: Vec<String>,
    pub z: Option<f64>,
    /// The height of every edge read.
    pub heights: Vec<f64>,
    /// The height of each of `chains`, and one edge picked on it.
    pub at: Vec<(f64, String)>,
    /// The edges picked on each of `closed`, one after the other.
    pub closed_picks: Vec<String>,
    /// Picks left out, with why.
    pub left_out: Vec<(String, String)>,
    pub notes: Vec<Finding>,
    /// Each run of picked edges and each whole loop: a point on it, and the picks along it. Those
    /// left out are not in it.
    pub runs: Vec<([f64; 3], Vec<String>)>,
    /// Each contour that runs over the part on purpose, on the metal's side of its edge: a point on
    /// it, and the body.
    over_part: Vec<([f64; 3], String)>,
}

/// How far either side of an open chain [`edge_chains`] reads the material, and how far above and
/// below its height (mm).
const CHAIN_PROBE: f64 = 1e-3;

/// Why an open contour's edge is left out when its body can't be read beside it.
const CHAIN_UNREAD: &str =
    "the shape of the part could not be read just over or under this pick, so the open contour cannot tell which side to cut from";

/// A body standing less than this over the edge of another (mm, under .001 in) is level with it.
const CHAIN_HAIR: f64 = 0.02;

/// How far either side, and a quarter of that above and below, [`edge_chains`] looks when the
/// two sides read the same next to the edge (mm): an edge where a flat face runs smoothly into a
/// radius has the same metal on both sides at first, and the radius falls away or rises further
/// out.
const CHAIN_LOOK: [f64; 7] = [0.05, 0.2, 0.8, 2.0, 5.0, 12.0, 30.0];

/// A side read this far or farther from its edge (mm) is said, so it is checked.
const CHAIN_FAR: f64 = 5.0;

/// One picked edge on a loop of [`edge_chains`].
struct ChainPick {
    /// The edge as a line or an arc, when it is one.
    exact: Option<Seg2>,
    first: Vec2,
    last: Vec2,
    /// How far off the loop the edge may lie (mm): a hair on its own face, more on a section read
    /// just above or below the edge.
    tol: f64,
    reference: String,
}

impl ChainPick {
    /// Whether the picked edge runs along the whole of `g`, a piece of the loop cut at the ends of
    /// every pick.
    fn covers(&self, g: &Seg2) -> bool {
        use solidcraft_cam_toolpath::resolve::near_loop;
        use solidcraft_math::prelude::*;
        match self.exact {
            Some(e) => {
                let lp = Loop2 { segs: vec![e] };
                [g.start(), g.mid(), g.end()].iter().all(|q| near_loop(&lp, *q, self.tol))
            }
            None => {
                let near = |a: Vec2, b: Vec2| a.dist(b) < self.tol;
                (near(g.start(), self.first) && near(g.end(), self.last)) || (near(g.start(), self.last) && near(g.end(), self.first))
            }
        }
    }
}

/// `segs` (a closed loop) cut wherever one of `picks` ends inside one of them.
fn cut_at_picks(segs: &[Seg2], picks: &[ChainPick]) -> Vec<Seg2> {
    use solidcraft_math::prelude::*;
    let mut out = Vec::with_capacity(segs.len() + 2 * picks.len());
    for g in segs {
        let l = g.length();
        let mut cuts: Vec<f64> = Vec::new();
        for p in picks {
            // A whole circle has no ends: where its one point lies means nothing.
            if p.first.dist(p.last) < p.tol {
                continue;
            }
            for q in [p.first, p.last] {
                let t = g.closest_param(q);
                if g.point_at(t).dist(q) <= p.tol && t * l > 2.0 * p.tol && (1.0 - t) * l > 2.0 * p.tol {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b) * l < 1e-6);
        let mut from = 0.0;
        for t in cuts {
            out.push(g.part(from, t));
            from = t;
        }
        out.push(if from == 0.0 { *g } else { g.part(from, 1.0) });
    }
    out
}

pub(crate) fn edge_chains(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    edges: &[String],
    side: Side,
    groups: Option<&dyn Fn(&str) -> usize>,
) -> std::result::Result<EdgeChains, String> {
    edge_chains_read(st, bodies, frame, edges, side, groups, &|b, heights| section_clear(frame, b, heights))
}

/// [`edge_chains`] with the bodies' sections read by `read`.
fn edge_chains_read(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    edges: &[String],
    side: Side,
    groups: Option<&dyn Fn(&str) -> usize>,
    read: &dyn Fn(&ModelBody, &[f64]) -> std::result::Result<Vec<Region2>, String>,
) -> std::result::Result<EdgeChains, String> {
    use solidcraft_cam_toolpath::open_chain::OpenChain;
    use solidcraft_math::prelude::*;
    let mut out = EdgeChains {
        chains: Vec::new(),
        closed: Vec::new(),
        closed_openings: Vec::new(),
        used: Vec::new(),
        z: None,
        heights: Vec::new(),
        at: Vec::new(),
        closed_picks: Vec::new(),
        left_out: Vec::new(),
        notes: Vec::new(),
        runs: Vec::new(),
        over_part: Vec::new(),
    };
    // Per loop: where it was read (its body, the face or which section, and its height), the area
    // it encloses (on the left of its segments), its height, and the edges picked on it.
    let mut loops: Vec<((String, usize, u64, usize, usize), Region2, f64, Vec<ChainPick>)> = Vec::new();
    let near = |a: Vec2, b: Vec2| a.dist(b) < 1e-6;
    let climbing = climbing(st, bodies, frame, edges);
    let mut outlines = Vec::new();
    let mut on_end = Vec::new();
    for reference in edges {
        let mut found = || -> std::result::Result<(), String> {
            let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
            let all = b.edge_points();
            let (faces, pts) = all.get(index).ok_or_else(|| format!("`{reference}`: the edge could not be read"))?;
            let (lo, hi) = span(pts.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}`: the edge has no points"))?;
            let climbs = hi - lo > LOOSE_LEVEL;
            let local: Vec<Vec2> = pts
                .iter()
                .map(|p| {
                    let q = frame.point_in(arr(*p));
                    Vec2::new(q[0], q[1])
                })
                .collect();
            let (Some(&first), Some(&last)) = (local.first(), local.last()) else {
                return Err(format!("`{reference}`: the edge has no points"));
            };
            // One seen on end only leads a chain up or down from one height to the next: a point of it.
            if climbs && local.iter().all(|p| p.dist(first) < CHAIN_PROBE) {
                on_end.push(reference.clone());
                return Ok(());
            }
            let exact = level_edge(frame, b, index, reference).ok();
            let exact = exact.or_else(|| climbs.then(|| resolve::line_or_arc(&local, resolve::TRUE_SHAPE)).flatten());
            // The outlines the edge may run along, each with how far off them it may lie: the
            // flat face's it borders, else the part's own section at the edge's height, or just
            // below or above it where the kernel can't read one through the edge itself. So any
            // level edge will do, whatever faces meet there (a circle
            // between a straight cylinder and a radius).
            let flat = level_face(frame, b, faces);
            // The edges round one floor lie a hair apart in height where the part's corners don't
            // meet: all are read at the floor's own height, or at the first of them read.
            let level = |z: &f64| (z - lo).abs() < LOOSE_LEVEL && (z - hi).abs() < LOOSE_LEVEL;
            let read_before = || loops.iter().find(|l| l.0.0 == b.name && level(&l.2)).map(|l| l.2);
            let z = flat.map(|(_, z)| z).filter(level).or_else(read_before).unwrap_or((lo + hi) / 2.0);
            let step = CHAIN_PROBE.max(section_clearance(b));
            let beside = beside_climbing(b, &climbing, lo, hi);
            for attempt in 0..4 + beside.len() {
                let (regions, tol, z) = match attempt.checked_sub(beside.len()) {
                    None => {
                        let Some(at) = beside.get(attempt) else { continue };
                        (outline_once(&mut outlines, frame, b, *at), 2.0 * step, *at)
                    }
                    Some(_) if climbs => break,
                    Some(0) => {
                        let Some((face, _)) = flat else { continue };
                        (face_outlines(frame, b, face, z)?, 1e-6, z)
                    }
                    Some(n) => {
                        let (at, tol) = [(z, 1e-6), (z - step, 2.0 * step), (z + step, 2.0 * step)][n - 1];
                        (outline_at(frame, b, at), tol, z)
                    }
                };
                for (ri, region) in regions.iter().enumerate() {
                    for (li, lp) in std::iter::once(&region.outer).chain(region.holes.iter()).enumerate() {
                        let mut segs: Vec<Seg2> = lp.segs.clone();
                        if (Loop2 { segs: segs.clone() }).signed_area() < 0.0 {
                            match segs.iter().rev().map(seg_reversed).collect::<Option<Vec<Seg2>>>() {
                                Some(r) => segs = r,
                                None => continue,
                            }
                        }
                        // A corner that was closed moved by a hair, and the edge's own end didn't.
                        let along = [tol, tol.max(CHAIN_PROBE)].into_iter().find_map(|tol| {
                            let pick = ChainPick { exact, first, last, tol, reference: reference.clone() };
                            cut_at_picks(&segs, std::slice::from_ref(&pick)).iter().any(|g| pick.covers(g)).then_some(pick)
                        });
                        let Some(pick) = along else { continue };
                        let read_at = if attempt == beside.len() { flat.map_or(usize::MAX, |(f, _)| f) } else { usize::MAX - attempt };
                        let key = (b.name.clone(), read_at, z.to_bits(), ri, li);
                        match loops.iter_mut().find(|l| l.0 == key) {
                            Some(l) => l.3.push(pick),
                            None => loops.push((key, Region2 { outer: Loop2 { segs }, holes: Vec::new() }, z, vec![pick])),
                        }
                        out.z.get_or_insert(z);
                        out.heights.push(z);
                        out.used.push(b.name.clone());
                        return Ok(());
                    }
                }
            }
            if climbs {
                return Err(format!("`{reference}` {NO_UPRIGHT_WALL}"));
            }
            Err(format!("`{reference}`: no closed outline of lines and arcs runs through the edge"))
        };
        if let Err(why) = found() {
            out.left_out.push((reference.clone(), why));
        }
    }
    if out.z.is_none() {
        // Nothing beside the edges seen on end.
        out.left_out.extend(
            on_end.into_iter().map(|e| (e.clone(), format!("`{e}` stands upright, so there is nothing along it to follow: pick a level edge"))),
        );
        return Ok(out);
    }
    // Runs of picked segments, end to end along each loop, with the picks they hold. The last
    // field: the whole loop is picked.
    let mut runs: Vec<(Region2, Vec<Seg2>, Vec<String>, f64, String, bool)> = Vec::new();
    for ((body, ..), area, z, picks) in &loops {
        let segs = cut_at_picks(&area.outer.segs, picks);
        // The group of the edge picked along each segment (none: not picked).
        let picked: Vec<Option<usize>> =
            segs.iter().map(|g| picks.iter().find(|p| p.covers(g)).map(|p| groups.map_or(0, |of| of(&p.reference)))).collect();
        let n = segs.len();
        let is = |i: usize| picked[i % n];
        if (0..n).all(|i| is(i).is_some() && is(i) == is(0)) {
            let names = picks.iter().map(|p| p.reference.clone()).collect();
            runs.push((area.clone(), segs, names, *z, body.clone(), true));
            continue;
        }
        // Start where one run ends, so none wraps round the loop's first segment.
        let Some(gap) = (0..n).find(|i| is(*i) != is(*i + 1)) else { continue };
        let mut k = 1;
        while k <= n {
            let group = is(gap + k);
            if group.is_none() {
                k += 1;
                continue;
            }
            let mut run = Vec::new();
            let mut names: Vec<String> = Vec::new();
            while k <= n && is(gap + k) == group {
                let g = segs[(gap + k) % n];
                run.push(g);
                for p in picks.iter().filter(|p| p.covers(&g)) {
                    if !names.contains(&p.reference) {
                        names.push(p.reference.clone());
                    }
                }
                k += 1;
            }
            runs.push((area.clone(), run, names, *z, body.clone(), false));
        }
    }
    // A fork: three or more run ends at one point.
    let ends: Vec<Vec2> = runs.iter().filter(|r| !r.5).flat_map(|r| [r.1[0].start(), r.1[r.1.len() - 1].end()]).collect();
    let forked = |p: Vec2| ends.iter().filter(|q| near(**q, p)).count() >= 3;
    // The bodies' sections `up` above (below, when negative) height `z`.
    let mut solids: Vec<&ModelBody> = Vec::new();
    let mut mesh = false;
    for name in bodies {
        let Some(b) = st.body(name) else { continue };
        if b.body.is_mesh() {
            mesh = true;
        } else if !solids.iter().any(|o| o.name == b.name) {
            solids.push(b);
        }
    }
    let sections = |z: f64, up: f64, only: Option<&str>| -> std::result::Result<Vec<Region2>, String> {
        let mut all = Vec::new();
        for b in solids.iter().filter(|b| only.is_none_or(|name| b.name == name)) {
            let first = up.abs().max(section_clearance(b)) * up.signum();
            all.extend(read(b, &[z + first, z + 3.0 * first, z + 10.0 * first])?);
        }
        Ok(all)
    };
    // Each body's sections just over and just under one height, `None` where it can't be read: one
    // body lost every open contour of the setup (George's weldment, 2026-12-23). Read once a height.
    type Beside = (Option<Vec<Region2>>, Option<Vec<Region2>>);
    let mut beside: Vec<(u64, Vec<Region2>, Vec<Region2>, Vec<Beside>)> = Vec::new();
    let meets = |strip: &[Region2], solid: &[Region2]| -> std::result::Result<bool, String> {
        if strip.is_empty() || solid.is_empty() {
            return Ok(false);
        }
        Solidcore
            .region_boolean(strip, solid, solidcraft_kernel_api::BoolOp::Intersect, 1e-7)
            .map(|r| !r.is_empty())
            .map_err(|e| format!("the open contour's sides: {e}"))
    };
    'runs: for (area, segs, names, z, body, whole) in runs {
        let leave = |out: &mut EdgeChains, why: &str| {
            for n in &names {
                out.left_out.push((n.clone(), why.to_string()));
            }
        };
        // One pick the sides can't be read at is left out by itself, never the whole toolpath.
        macro_rules! or_left_out {
            ($sides:expr) => {
                match $sides {
                    Ok(v) => v,
                    Err(why) => {
                        log::warn!("open contour of {body} at {z:.6} mm: {why}");
                        leave(&mut out, CHAIN_UNREAD);
                        continue 'runs;
                    }
                }
            };
        }
        if whole && groups.is_some() {
            out.closed_picks.extend(names);
            continue;
        }
        let (s, e) = (segs[0].start(), segs[segs.len() - 1].end());
        if !whole && (forked(s) || forked(e)) {
            leave(&mut out, "this pick meets two other picked edges at one corner, so the open contour cannot tell which way to run");
            continue;
        }
        let on = side == Side::On;
        let mut outside_area = true;
        if !on {
            if mesh {
                leave(&mut out, "this pick is on a body read from a mesh, so which side is air cannot be read exactly");
                continue;
            }
            if !beside.iter().any(|(at, ..)| *at == z.to_bits()) {
                let each = |b: &&ModelBody| -> Beside {
                    let one = |up: f64| sections(z, up, Some(&b.name)).ok();
                    (one(CHAIN_PROBE), one(-CHAIN_PROBE))
                };
                let each: Vec<Beside> = solids.iter().map(each).collect();
                let above = each.iter().filter_map(|(above, _)| above.as_ref()).flatten().cloned().collect();
                let below = each.iter().filter_map(|(_, below)| below.as_ref()).flatten().cloned().collect();
                beside.push((z.to_bits(), above, below, each));
            }
            let Some((_, above, below, each)) = beside.iter().find(|(at, ..)| *at == z.to_bits()) else { continue };
            // Thin strips just left (inside the area) and just right of the chain.
            let Some((inner, outer)) = or_left_out!(strips(&area, &segs, CHAIN_PROBE)) else {
                leave(&mut out, "this pick is too short to read which side of it is air");
                continue;
            };
            let hits = |strip: &[Region2], above: &[Region2], below: &[Region2]| -> std::result::Result<f64, String> {
                Ok(f64::from(u8::from(meets(strip, above)?) + u8::from(meets(strip, below)?)))
            };
            let own = |up: f64| sections(z, up, Some(&body));
            // The picked body read on one side of the edge only: that side says where its metal is
            // when it is beside the edge on one hand and not on the other. The other bodies are not
            // asked, as what the unread side holds of this one is not known.
            let own_read = solids.iter().zip(each).find(|(b, _)| b.name == body).map(|(_, read)| read);
            let none: &[Region2] = &[];
            let (own_above, own_below, one_side) = match own_read {
                Some((Some(above), Some(below))) => (above.as_slice(), below.as_slice(), false),
                Some((Some(one), None) | (None, Some(one))) => (one.as_slice(), none, true),
                _ => {
                    leave(&mut out, CHAIN_UNREAD);
                    continue;
                }
            };
            let (mut left, mut right) = match one_side {
                true => (or_left_out!(hits(&inner, own_above, &[])), or_left_out!(hits(&outer, own_above, &[]))),
                false => (or_left_out!(hits(&inner, above, below)), or_left_out!(hits(&outer, above, below))),
            };
            if one_side {
                if left == right {
                    leave(&mut out, CHAIN_UNREAD);
                    continue;
                }
                let text = "The part could be read on one side of this edge only: check which side is cut";
                out.notes.push(Finding { at: [s.x, s.y, z], kind: FindingKind::note(text, &[]) });
            }
            let both_air = left == 0.0;
            // The picked body alone has air above the edge and metal below it on both sides: its
            // flat face runs smoothly into a radius there. Which way the radius goes is read
            // further out. (Another body standing flush against the edge is not that: no side of
            // the edge is air then.)
            let smooth = left == right
                && !or_left_out!(meets(&inner, above))
                && !or_left_out!(meets(&outer, above))
                && or_left_out!(meets(&inner, own_below))
                && or_left_out!(meets(&outer, own_below));
            // The picked body alone has metal over and under the edge on both sides: a wall that
            // leans out over the floor at its foot, as a dovetail's does. Further out the floor's
            // side shows its air.
            let leaning = !one_side
                && left == right
                && or_left_out!(meets(&inner, own_above))
                && or_left_out!(meets(&outer, own_above))
                && or_left_out!(meets(&inner, own_below))
                && or_left_out!(meets(&outer, own_below));
            if smooth || leaning {
                // A lean shows at once: what answers far out is something else.
                for width in CHAIN_LOOK.into_iter().filter(|w| smooth || *w < CHAIN_FAR) {
                    // By the edge's own two sides: a floor narrower than the strip would give what
                    // lies past it to the other side, and the air would be read there.
                    let Some((inner, outer)) = sides_of(&segs, width).or_else(|| strips(&area, &segs, width).ok().flatten()) else { continue };
                    let (Ok(above), Ok(below)) = (own(width / 4.0), own(-width / 4.0)) else { continue };
                    let share = |strip: &[Region2]| -> std::result::Result<f64, String> {
                        let whole = strip.iter().map(region_area).sum::<f64>();
                        if !(whole > 0.0) {
                            return Err("an empty strip".into());
                        }
                        Ok((metal(strip, &above)? + metal(strip, &below)?) / whole)
                    };
                    let (Ok(l), Ok(r)) = (share(&inner), share(&outer)) else { continue };
                    if (l - r).abs() > 0.1 {
                        (left, right) = (l, r);
                        // Read that far out, something else may have answered (Verify Vera on #695).
                        if width >= CHAIN_FAR {
                            let text = "Which side is air was read {} away from this edge: check the side";
                            out.notes.push(Finding { at: [s.x, s.y, z], kind: FindingKind::note(text, &[width]) });
                        }
                        break;
                    }
                }
            }
            // With more than one body, what the edge's own body alone says.
            if solids.len() > 1 && !one_side {
                let (l, r) = (or_left_out!(hits(&inner, own_above, own_below)), or_left_out!(hits(&outer, own_above, own_below)));
                let turned = (left < right && r < l) || (right < left && l < r);
                let over = if turned || (left == right && l != r) { sections(z, CHAIN_HAIR, None).ok() } else { None };
                // Another body a hair higher than this one's top edge, as a STEP's welded parts
                // are, is no wall to run along: the side it leaves is this body's own metal. Not
                // read there, nothing says which it is.
                if turned {
                    let Some(over) = &over else {
                        leave(
                            &mut out,
                            "the bodies beside this pick could not be read just over it, so the open contour cannot tell which side to cut from",
                        );
                        continue;
                    };
                    let (over_l, over_r) = (or_left_out!(hits(&inner, over, below)), or_left_out!(hits(&outer, over, below)));
                    if over_l == over_r {
                        (left, right) = (over_l, over_r);
                    }
                }
                // Another body stands against a stretch of the edge: the edge's own body says which
                // side is out, and the tool is kept off the other body, so the rest of the edge is
                // cut. Room is looked for only at the level where its own body has metal on one side
                // and none on the other: over a wall's foot, not in the base it stands on, nor in a
                // base a hair higher than the foot.
                if left == right && l != r {
                    let out = if r < l { &outer } else { &inner };
                    let whole = out.iter().map(region_area).sum::<f64>();
                    let mut room = false;
                    for (own, all) in [(own_above, over.as_ref().unwrap_or(above)), (own_below, below)] {
                        room |= or_left_out!(meets(&inner, own)) != or_left_out!(meets(&outer, own)) && or_left_out!(metal(out, all)) < 0.99 * whole;
                    }
                    if room {
                        (left, right) = (l, r);
                    }
                }
            }
            if left == right {
                leave(
                    &mut out,
                    if both_air {
                        "this pick has air on both sides, so the open contour cannot tell which side to cut from"
                    } else {
                        "this pick has metal on both sides, so the open contour cannot tell which side to cut from"
                    },
                );
                continue;
            }
            let air_outside = right < left;
            // Inside: over the metal beside the edge, at the edge's own height. What stands higher
            // there is kept off as anywhere.
            outside_area = air_outside != (side == Side::Inside && !whole);
        }
        out.runs.push(([s.x, s.y, z], names.clone()));
        if whole {
            // Inside asks for the inside of the loop: right for a hole, over the part for an outline.
            if side == Side::Inside && outside_area {
                outside_area = false;
                out.over_part.push(([s.x, s.y, z], body.clone()));
            }
            let text = if outside_area || on {
                "The picked edges close a whole loop, so it is cut all the way round as a closed contour"
            } else {
                "The picked edges close a whole loop, so it is cut all the way round, inside it where the air is"
            };
            out.notes.push(Finding { at: [s.x, s.y, z], kind: FindingKind::note(text, &[]) });
            out.closed_picks.extend(names);
            if outside_area { out.closed.push(area) } else { out.closed_openings.push(area) }
            continue;
        }
        if side == Side::Inside {
            out.over_part.push(([s.x, s.y, z], body.clone()));
        }
        out.at.push((z, names.first().cloned().unwrap_or_default()));
        out.chains.push(OpenChain { area, chain: segs, outside_area, on });
    }
    out.used.sort();
    out.used.dedup();
    Ok(out)
}

/// Strips `width` wide along the chain `segs` of `area`'s outline, just inside the area and just
/// outside it, kept off the chain's ends. `None` for a chain too short to have any.
fn strips(area: &Region2, segs: &[Seg2], width: f64) -> std::result::Result<Option<(Vec<Region2>, Vec<Region2>)>, String> {
    use solidcraft_math::prelude::*;
    let mut band = Vec::new();
    for g in segs {
        let l = g.length();
        // Off the ends by the width, or by a quarter of a piece shorter than that.
        let off = (2.0 * width).min(l / 4.0);
        if l <= 4.0 * CHAIN_PROBE {
            continue;
        }
        band.extend(solidcraft_cam_toolpath::offset::segment_band(&g.part(off / l, 1.0 - off / l), width).map_err(|e| e.to_string())?);
    }
    if band.is_empty() {
        return Ok(None);
    }
    let words = |e: solidcraft_kernel_api::KernelError| format!("the open contour's sides: {e}");
    let band = Solidcore.region_boolean(&band, &[], solidcraft_kernel_api::BoolOp::Union, 1e-7).unwrap_or(band);
    let area = std::slice::from_ref(area);
    let inner = Solidcore.region_boolean(&band, area, solidcraft_kernel_api::BoolOp::Intersect, 1e-7).map_err(words)?;
    let outer = Solidcore.region_boolean(&band, area, solidcraft_kernel_api::BoolOp::Cut, 1e-7).map_err(words)?;
    Ok(Some((inner, outer)))
}

/// The strips `width` wide on the left and on the right of the chain `segs`, kept off its ends as
/// [`strips`] are. `None` where an arc is too small for one, or the kernel can't join them.
fn sides_of(segs: &[Seg2], width: f64) -> Option<(Vec<Region2>, Vec<Region2>)> {
    use solidcraft_math::prelude::*;
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for g in segs {
        let l = g.length();
        if l <= 4.0 * CHAIN_PROBE {
            continue;
        }
        let off = (2.0 * width).min(l / 4.0);
        let g = g.part(off / l, 1.0 - off / l);
        // Round the strip with its area on the left: out along one side and back along the other.
        let band = |out: Seg2, back: Seg2| -> Option<Region2> {
            let back = seg_reversed(&back)?;
            let (a, b) = (Seg2::Line { a: out.end(), b: back.start() }, Seg2::Line { a: back.end(), b: out.start() });
            Some(Region2 { outer: Loop2 { segs: vec![out, a, back, b] }, holes: Vec::new() })
        };
        left.push(band(g, solidcraft_cam_toolpath::moved_right(&g, -width)?)?);
        right.push(band(solidcraft_cam_toolpath::moved_right(&g, width)?, g)?);
    }
    let joined = |all: Vec<Region2>| Solidcore.region_boolean(&all, &[], solidcraft_kernel_api::BoolOp::Union, 1e-7).ok().filter(|r| !r.is_empty());
    Some((joined(left)?, joined(right)?))
}

/// The area of `r`: its outline less its holes.
fn region_area(r: &Region2) -> f64 {
    use solidcraft_math::prelude::*;
    r.outer.signed_area().abs() - r.holes.iter().map(|h| h.signed_area().abs()).sum::<f64>()
}

/// How much of `strip` lies in `solid` (square mm).
fn metal(strip: &[Region2], solid: &[Region2]) -> std::result::Result<f64, String> {
    if strip.is_empty() || solid.is_empty() {
        return Ok(0.0);
    }
    Solidcore
        .region_boolean(strip, solid, solidcraft_kernel_api::BoolOp::Intersect, 1e-7)
        .map(|r| r.iter().map(region_area).sum())
        .map_err(|e| e.to_string())
}

/// How far above a contour's floor, and out past its side, [`open_sides`] looks for a wall (mm).
const OPEN_PROBE: f64 = 1e-3;

/// The straight sides of `regions`' outer loops (a contour's floors at height `z`) where no wall
/// of `bodies` rises from the floor: the part's open edge (a look-alike of the trial part:
/// a slot across the part, contoured by its walls' floor edges, ran round the floor's open ends
/// and cut only ±.125 of the slot). A side is open when the bodies' exact section just above the
/// floor meets nothing in a thin strip just outside the whole side (Verify Vera on #541: no
/// sampling). The strategy then checks the whole run-out past the stock, at every height.
pub(crate) fn open_sides(st: &ModelState, bodies: &[String], frame: &Frame, regions: &[Region2], z: f64) -> std::result::Result<Vec<Seg2>, String> {
    use solidcraft_math::prelude::*;
    // Keeps the strip off the side's own ends, where the walls meet it.
    const HAIR: f64 = 1e-5;
    let mut above: Vec<Region2> = Vec::new();
    let mut seen: Vec<&String> = Vec::new();
    for name in bodies {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        let Some(b) = st.body(name) else { continue };
        if b.body.is_mesh() {
            // A mesh can't be read exactly: every side stays a wall (the loop as before).
            return Ok(Vec::new());
        }
        let up = OPEN_PROBE.max(section_clearance(b));
        above.extend(section_clear(frame, b, &[z + up, z + 3.0 * up, z + 10.0 * up])?);
    }
    let mut out = Vec::new();
    for r in regions {
        let turn = if r.outer.signed_area() >= 0.0 { 1.0 } else { -1.0 };
        for s in &r.outer.segs {
            let Seg2::Line { a, b } = *s else { continue };
            let Some(t) = (b - a).normalized() else { continue };
            if a.dist(b) < 10.0 * OPEN_PROBE {
                continue;
            }
            let n = Vec2::new(t.y, -t.x) * turn;
            let (ia, ib) = (a + t * HAIR, b - t * HAIR);
            let mut pts = vec![ia, ib, ib + n * OPEN_PROBE, ia + n * OPEN_PROBE];
            let mut strip = Loop2::polygon(&pts);
            if strip.signed_area() < 0.0 {
                pts.reverse();
                strip = Loop2::polygon(&pts);
            }
            let strip = Region2 { outer: strip, holes: Vec::new() };
            let met = if above.is_empty() {
                Vec::new()
            } else {
                Solidcore
                    .region_boolean(std::slice::from_ref(&strip), &above, solidcraft_kernel_api::BoolOp::Intersect, 1e-6)
                    .map_err(|e| format!("the floor's side at height {z}: {e}"))?
            };
            if met.is_empty() {
                out.push(*s);
            }
        }
    }
    // Every side open is a floor standing alone (a boss top): no walls to run, the loop as before.
    if regions.iter().all(|r| r.outer.segs.iter().all(|s| out.contains(s))) {
        return Ok(Vec::new());
    }
    Ok(out)
}

/// A straight, level edge as a line in `frame`'s XY plane, from its end points (vertices of the
/// B-rep). A curved edge is refused: slots along arcs are not wired up yet.
fn straight_edge(frame: &Frame, b: &ModelBody, index: usize, reference: &str) -> std::result::Result<Seg2, String> {
    let all = b.edge_points();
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

/// The faces a probing touches, for what they say about its type ([`probe::kind_for`]).
#[derive(Clone, Debug)]
pub struct ProbeFaces(Vec<ProbeFeature>);

impl ProbeFaces {
    /// The type that measures them together; `None` where no one type does.
    #[must_use]
    pub fn kind(&self) -> Option<ProbeKind> {
        probe::kind_for(&self.0)
    }

    /// Every type that measures them together, the one [`Self::kind`] says first.
    #[must_use]
    pub fn kinds(&self) -> Vec<ProbeKind> {
        probe::kinds_for(&self.0)
    }

    /// Whether a top is among them beside other faces: it is touched first, for Z.
    #[must_use]
    pub fn top_first(&self) -> bool {
        let tops = self.0.iter().filter(|f| matches!(f, ProbeFeature::Top { .. })).count();
        tops > 0 && tops < self.0.len()
    }

    /// Whether `kind` measures them, or would with more of them picked.
    #[must_use]
    pub fn fit(&self, kind: ProbeKind) -> bool {
        probe::takes(kind, &self.0)
    }

    /// `faces` as a probe in `setup` and `plane` (`None` = its WCS) finds them.
    pub(super) fn on<'a>(
        setup: &Setup,
        plane: Option<&super::manufacture_plane::Plane>,
        faces: impl IntoIterator<Item = Option<(&'a ModelBody, usize)>>,
    ) -> Option<ProbeFaces> {
        let frame = super::manufacture_plane::frame_of(setup, plane)?;
        let read = faces.into_iter().map(|face| face.and_then(|(b, i)| probe_shape(&frame, b, i, "", false).ok()));
        read.collect::<Option<Vec<_>>>().map(ProbeFaces)
    }
}

/// The part's faces `references` name, in `setup` (`plane` `None` = its WCS), for the type of
/// probing that measures them; `None` with one no probe measures.
pub fn probe_faces(st: &ModelState, setup: &Setup, plane: Option<&super::manufacture_plane::Plane>, references: &[String]) -> Option<ProbeFaces> {
    ProbeFaces::on(setup, plane, references.iter().map(|r| locate(st, &setup.part_bodies, r, RefKind::Face).ok()))
}

/// The walls that stand round the top `reference` of a boss or a block, for measuring its middle with
/// it: the four square to X and Y, or the round one. `None` where they don't all come up to that top,
/// or where it is no top.
pub fn walls_round_top(st: &ModelState, setup: &Setup, plane: Option<&super::manufacture_plane::Plane>, reference: &str) -> Option<Vec<String>> {
    /// How far (mm, 1/4 in) a chamfer or a round may keep a wall from the top's edge, across and down.
    const EDGE: f64 = 6.35;
    const SAME: f64 = 1e-3;
    let frame = super::manufacture_plane::frame_of(setup, plane)?;
    let (b, top) = locate(st, &setup.part_bodies, reference, RefKind::Face).ok()?;
    let ProbeFeature::Top { z, .. } = probe_shape(&frame, b, top, reference, false).ok()? else { return None };
    let mut spans: std::collections::BTreeMap<u32, [(f64, f64); 3]> = std::collections::BTreeMap::new();
    for (faces, points) in b.edge_points().iter() {
        for p in points.iter().map(|p| frame.point_in(arr(*p))) {
            for f in faces {
                let of = spans.entry(*f).or_insert([(f64::INFINITY, f64::NEG_INFINITY); 3]);
                of.iter_mut().zip(p).for_each(|(s, v)| *s = (s.0.min(v), s.1.max(v)));
            }
        }
    }
    let round = *spans.get(&u32::try_from(top).ok()?)?;
    let middle = [0, 1].map(|i| (round[i].0 + round[i].1) / 2.0);
    // Per side, the wall nearest to the top's edge, the longest of those in one plane.
    let mut sides: [Option<(f64, f64, usize)>; 4] = [None; 4];
    let mut boss: Option<(f64, usize)> = None;
    for (f, span) in &spans {
        let near = [0, 1].iter().all(|i| span[*i].0 <= round[*i].1 + EDGE && span[*i].1 >= round[*i].0 - EDGE);
        let up_to_it = span[2].1 <= z + SAME && span[2].1 >= z - EDGE && span[2].0 < span[2].1 - SAME;
        if !near || !up_to_it {
            continue;
        }
        let f = *f as usize;
        match probe_shape(&frame, b, f, "", false) {
            Ok(ProbeFeature::Side { axis, outward, at, along, .. }) => {
                let i = usize::from(axis == ProbeAxis::Y);
                let off = if outward > 0.0 { at - round[i].1 } else { round[i].0 - at };
                if !(-SAME..=EDGE).contains(&off) || along.0 > middle[1 - i] || along.1 < middle[1 - i] {
                    continue;
                }
                let side = &mut sides[2 * i + usize::from(outward > 0.0)];
                let long = along.1 - along.0;
                if side.is_none_or(|(o, l, _)| off < o - SAME || (off < o + SAME && long > l)) {
                    *side = Some((off, long, f));
                }
            }
            Ok(ProbeFeature::Cylinder { center, diameter, internal: false, .. }) => {
                let centered = (center.x - middle[0]).abs() <= SAME && (center.y - middle[1]).abs() <= SAME;
                let off = [0, 1].map(|i| diameter - (round[i].1 - round[i].0));
                if centered && off.iter().all(|o| (-SAME..=2.0 * EDGE).contains(o)) && boss.is_none_or(|(d, _)| diameter < d) {
                    boss = Some((diameter, f));
                }
            }
            _ => {}
        }
    }
    let walls: Vec<usize> = match (sides, boss) {
        ([Some(a), Some(b), Some(c), Some(d)], _) => [a, b, c, d].map(|s| s.2).into(),
        (_, Some((_, f))) => vec![f],
        _ => return None,
    };
    let names = solidcraft_doc::naming::face_names(b);
    walls.into_iter().map(|f| names.get(f).map(|n| format!("{}::{n}", b.name))).collect()
}

/// How far (mm) a drill can go on past the floor of each of `holes` before the part is under it: 0
/// for a blind one. `None` with one that can't be read, or once `stop` is set.
pub fn open_under(
    st: &ModelState,
    setup: &Setup,
    plane: Option<&super::manufacture_plane::Plane>,
    holes: &[String],
    stop: &std::sync::atomic::AtomicBool,
) -> Option<Vec<f64>> {
    open_under_by(st, setup, plane, holes, stop, true)
}

/// Which of `holes` a tool can't get to straight down their axis: the part is over them (a web that
/// closes the bore above, a hole drilled in from the other side). Only the part counts, not stock
/// still to be cut. It is [`open_under`]'s look with the frame turned over, so a counterbore or a
/// countersink over the hole is open. `None` as there.
pub fn holes_under_metal(
    st: &ModelState,
    setup: &Setup,
    plane: Option<&super::manufacture_plane::Plane>,
    holes: &[String],
    stop: &std::sync::atomic::AtomicBool,
) -> Option<Vec<bool>> {
    let f = super::manufacture_plane::frame_of(setup, plane)?;
    let over = Frame { y: f.y.map(|v| -v), z: f.z.map(|v| -v), ..f };
    let rooms = rooms_of(st, &setup.part_bodies, &over);
    let covered = |reference: &String| {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let (h, _, own) = drill_hole(st, &setup.part_bodies, &over, reference, false).ok()?;
        Some(open_to_the_bottom(st, &setup.part_bodies, &over, &h, &own, &rooms) < solidcraft_cam_toolpath::drill::OPEN_ALL)
    };
    holes.iter().map(covered).collect()
}

/// [`open_under`], with the quick look at the faces' boxes or, for the tests, by the lines alone.
pub(crate) fn open_under_by(
    st: &ModelState,
    setup: &Setup,
    plane: Option<&super::manufacture_plane::Plane>,
    holes: &[String],
    stop: &std::sync::atomic::AtomicBool,
    by_boxes: bool,
) -> Option<Vec<f64>> {
    let frame = super::manufacture_plane::frame_of(setup, plane)?;
    let rooms = if by_boxes { rooms_of(st, &setup.part_bodies, &frame) } else { BTreeMap::new() };
    let open = |reference: &String| {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let (h, _, own) = drill_hole(st, &setup.part_bodies, &frame, reference, false).ok()?;
        Some(open_to_the_bottom(st, &setup.part_bodies, &frame, &h, &own, &rooms).max(0.0))
    };
    holes.iter().map(open).collect()
}

/// A cylindrical face along the tool axis as a hole: its axis, top and depth in `frame`.
pub(super) fn hole(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<(Hole, f64), String> {
    let Some(FaceSurface::Cylinder { origin, axis, radius }) = true_shape::face_surface(&b.body, face) else {
        return Err(format!("`{reference}` is not a cylindrical hole wall"));
    };
    if dot(arr(axis.vec()), frame.z).abs() < 1.0 - 1e-9 {
        return Err(format!("`{reference}`: the hole is not along the tool axis"));
    }
    // A wall in several pieces (two half faces) is one hole, as deep as all of them.
    let wall = super::manufacture_plane::whole_round_faces(b, &[face]);
    let (lo, hi) = span(wall.into_iter().flat_map(|f| face_edge_points(b, f)).map(|p| frame.height(p)))
        .ok_or_else(|| format!("`{reference}`: the hole's ends could not be read"))?;
    let at = frame.point_in(arr(origin));
    let open_depth = open_below(frame, b, [at[0], at[1]], lo, radius);
    Ok((Hole { at: Vec2::new(at[0], at[1]), top: hi, depth: hi - lo, diameter: Some(2.0 * radius), open_depth, standing: None }, 2.0 * radius))
}

/// Whether two round walls, each by its centre and its sizes (diameter, top, depth: mm), are one:
/// each half of a wall says its own axis and radius, and a file's differ in the last digits, or
/// drawn free-form by as much as [`resolve::TRUE_SHAPE`] lets them stray.
fn same_round<const N: usize>(a: (Vec2, [f64; N]), b: (Vec2, [f64; N])) -> bool {
    let one = |x: f64, y: f64| (x - y).abs() <= resolve::TRUE_SHAPE;
    one(a.0.x, b.0.x) && one(a.0.y, b.0.y) && a.1.iter().zip(b.1).all(|(x, y)| one(*x, y))
}

/// Whether two bores open up the same cone, or neither does: a countersink over a hole of its
/// small end's size is its own bore, while two halves of one cone are one.
fn same_cone(a: &BoreHole, b: &BoreHole) -> bool {
    let sizes = |c: &Cone| [c.top_diameter, c.bottom_diameter, c.top, c.bottom];
    match (&a.cone, &b.cone) {
        (None, None) => true,
        (Some(x), Some(y)) => same_round((a.at, sizes(x)), (b.at, sizes(y))),
        _ => false,
    }
}

/// Whether two features a probe measures are the same bore or boss.
pub(super) fn same_bore(a: &ProbeFeature, b: &ProbeFeature) -> bool {
    let sizes = |f: &ProbeFeature| match f {
        ProbeFeature::Cylinder { center, diameter, internal, bottom, top } => Some((*internal, (*center, [*diameter, *bottom, *top]))),
        _ => None,
    };
    matches!((sizes(a), sizes(b)), (Some((i, a)), Some((j, b))) if i == j && same_round(a, b))
}

/// How [`open_below`] looks for the part under a hole's floor (mm, and of the hole's radius).
const OPEN_STEP: f64 = 0.25;
const OPEN_STEPS: u32 = 100;
const OPEN_RADIUS: f64 = 0.95;

/// How deep the part's air runs on under the floor of the hole on axis `at` (frame XY) whose
/// wall ends at `floor`: a countersink or counterbore from below, a bigger bore. Four points
/// round the axis at 0.95 of the radius, every 0.25 mm down from the floor (at most 25 mm), each
/// read exactly against the body; the depth is the last level where all four are outside the part.
/// A flat floor, a drill point's cone (narrower than 0.95 of the
/// radius a quarter millimetre down for any hole under about Ø16) or a cross bore narrower than
/// the hole has the part at one of the four at once: 0, blind. A point that can't be read, or
/// lies on the part's boundary, counts as the part (the safe side: the note stays). Verify Vera,
/// 2026-12-21, after the trial part's check.
///
/// Levels under the body's own box are air without asking: a through hole ends there after its
/// first, and reading a hundred levels of each hole of a plate of 200 took minutes.
fn open_below(frame: &Frame, b: &ModelBody, at: [f64; 2], floor: f64, radius: f64) -> f64 {
    let lowest = lowest_of(frame, b);
    let under = lowest - 0.5 * OPEN_STEP;
    let mut open = 0.0;
    for k in 1..=OPEN_STEPS {
        let d = f64::from(k) * OPEN_STEP;
        if floor - d >= under && !air_round(frame, b, at, floor - d, radius) {
            break;
        }
        open = d;
    }
    open
}

/// The lowest `b` can reach along the tool axis: its box's corners. Below any number when the box
/// can't be read.
fn lowest_of(frame: &Frame, b: &ModelBody) -> f64 {
    b.body.exact_bounds().map_or(f64::NEG_INFINITY, |b| {
        let corner = |i: u32| {
            Vec3::new(
                if i & 1 == 0 { b.min.x } else { b.max.x },
                if i & 2 == 0 { b.min.y } else { b.max.y },
                if i & 4 == 0 { b.min.z } else { b.max.z },
            )
        };
        (0..8).map(|i| frame.height(corner(i))).fold(f64::INFINITY, f64::min)
    })
}

/// The highest `b` can reach along the tool axis: its box's corners. Over any number when the box
/// can't be read.
fn highest_of(frame: &Frame, b: &ModelBody) -> f64 {
    let z = |p: [f64; 3]| frame.height(Vec3::from(p));
    b.body.exact_bounds().map_or(f64::INFINITY, |b| {
        let (lo, hi) = (arr(b.min), arr(b.max));
        (0..8).map(|i| z([0, 1, 2].map(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] }))).fold(f64::NEG_INFINITY, f64::max)
    })
}

/// Whether the four points round the axis at 0.95 of the radius are all outside `b` at height `z`.
fn air_round(frame: &Frame, b: &ModelBody, at: [f64; 2], z: f64, radius: f64) -> bool {
    let r = OPEN_RADIUS * radius;
    [[r, 0.0], [0.0, r], [-r, 0.0], [0.0, -r]].iter().all(|[dx, dy]| {
        let p = frame.point_out([at[0] + dx, at[1] + dy, z]);
        matches!(b.body.classify_point(Vec3::new(p[0], p[1], p[2])), Ok(solidcraft_kernel::PointClass::Outside))
    })
}

/// [`open_below`] carried on under `h` for a drill that goes on to the stock's bottom, past every
/// body of the part and not only the hole's own: [`solidcraft_cam_toolpath::drill::OPEN_ALL`] when
/// nothing of the part is under the hole, else the depth of the air over what is (the lower flange
/// under a hole in the upper one). Lines straight down, at the axis and at the four points of
/// [`air_round`], find the first face each meets, however thin the part is there. They start
/// halfway up the hole, so a body flush under the floor, or standing up into the hole, is met too:
/// the hole then ends on it. A hole blind at its floor stays blind, and so does one under which a
/// body can't be read. `own` is the body the hole is in, `rooms` the boxes of the bodies' faces
/// ([`rooms_of`]): a body with none is asked line by line.
fn open_to_the_bottom(st: &ModelState, bodies: &[String], frame: &Frame, h: &Hole, own: &str, rooms: &BTreeMap<String, Vec<FaceRoom>>) -> f64 {
    let Some(radius) = h.diameter.map(|d| d / 2.0).filter(|_| h.open_depth > 0.0) else { return h.open_depth };
    let r = OPEN_RADIUS * radius;
    let up = 0.5 * h.depth;
    let start = h.top - h.depth + up;
    let down = [-frame.z[0], -frame.z[1], -frame.z[2]];
    let mut open = f64::INFINITY;
    let clear = |b: &ModelBody| rooms.get(&b.name).is_some_and(|faces| clear_of_hole(faces, h, radius, start, b.name == own));
    for b in bodies.iter().filter_map(|n| st.body(n)).filter(|b| !clear(b)) {
        for [dx, dy] in [[0.0, 0.0], [r, 0.0], [0.0, r], [-r, 0.0], [0.0, -r]] {
            let from = frame.point_out([h.at.x + dx, h.at.y + dy, start]);
            // Something of this body fills the hole there already.
            if !matches!(b.body.classify_point(Vec3::new(from[0], from[1], from[2])), Ok(solidcraft_kernel::PointClass::Outside)) {
                return 0.0;
            }
            let Ok(hits) = b.body.face_hits_by_ray(from, down) else { return 0.0 };
            open = hits.iter().map(|hit| hit.distance - up).fold(open, f64::min);
        }
    }
    // Flush with the floor, or above it: nothing open under the hole.
    if open < 1e-6 {
        0.0
    } else if open.is_finite() {
        open
    } else {
        solidcraft_cam_toolpath::drill::OPEN_ALL
    }
}

/// How high in `frame` the flat face `reference` lies, and the body it is on.
fn picked_face_level(st: &ModelState, bodies: &[String], frame: &Frame, reference: &str) -> std::result::Result<(f64, String), String> {
    let (b, face) = locate(st, bodies, reference, RefKind::Face)?;
    match true_shape::face_surface(&b.body, face) {
        Some(FaceSurface::Plane { normal, point }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9 => Ok((frame.height(point), b.name.clone())),
        _ => Err(format!("`{reference}` is not a flat face square to the tool")),
    }
}

/// Drills `h` down to the height `z` of the face picked for its bottom, whatever its own depth,
/// and reads the air under it anew (as [`open_to_the_bottom`], whose arguments these are). Says
/// where it then goes on through the part, or that the face is not under it at all.
fn drilled_to(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    h: &mut Hole,
    own: &str,
    rooms: &BTreeMap<String, Vec<FaceRoom>>,
    z: f64,
) -> Option<Finding> {
    use solidcraft_cam_toolpath::drill::{OPEN_ALL, THROUGH_TOL};
    if z >= h.top - THROUGH_TOL {
        let text = "The face picked for the bottom is not under this hole, so it is drilled to its own depth";
        return Some(Finding { at: [h.at.x, h.at.y, h.top], kind: FindingKind::note(text, &[]) });
    }
    let floor = h.top - h.depth;
    let open = open_to_the_bottom(st, bodies, frame, h, own, rooms);
    h.depth = h.top - z;
    if z >= floor - THROUGH_TOL {
        // Short of its own floor: the rest of the hole is open under it.
        h.open_depth = (z - floor).max(0.0) + open;
        return None;
    }
    h.open_depth = OPEN_ALL;
    h.open_depth = open_to_the_bottom(st, bodies, frame, h, own, rooms);
    let through = floor - open - z;
    let text = "Drills on through the part under this hole, down to the face picked for its bottom: up to {} of it";
    (through > THROUGH_TOL).then(|| Finding { at: [h.at.x, h.at.y, floor - open], kind: FindingKind::note(text, &[through]) })
}

/// Room (mm) left round a face's box where it is asked whether the face can come into a hole.
const BOX_ROOM: f64 = 1e-3;

/// One face as [`clear_of_hole`] needs it: a box in the frame that holds all of it, and what it is.
struct FaceRoom {
    lo: [f64; 3],
    hi: [f64; 3],
    shape: FaceShape,
}

enum FaceShape {
    /// Flat across the tool axis, at this height.
    Level(f64),
    /// Round along the tool axis: a point of its axis, its radius there, and how fast the radius
    /// grows with the height away from that point (0 for a cylinder; a cone's point is its tip).
    Round {
        at: [f64; 3],
        radius: f64,
        slope: f64,
    },
    Other,
}

/// Every face of `b` with its box, read once for all the holes asked about. `None` when the body's
/// faces have no boxes: then each hole asks the faces themselves.
fn face_rooms(frame: &Frame, b: &ModelBody) -> Option<Vec<FaceRoom>> {
    let boxes = b.body.face_boxes()?;
    let rooms = boxes.iter().enumerate().map(|(face, bounds)| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for x in [bounds.min.x, bounds.max.x] {
            for y in [bounds.min.y, bounds.max.y] {
                for z in [bounds.min.z, bounds.max.z] {
                    let p = frame.point_in([x, y, z]);
                    for k in 0..3 {
                        (lo[k], hi[k]) = (lo[k].min(p[k] - BOX_ROOM), hi[k].max(p[k] + BOX_ROOM));
                    }
                }
            }
        }
        let along = |axis: [f64; 3]| dot(axis, frame.z).abs() > 1.0 - 1e-9;
        let shape = match true_shape::face_surface(&b.body, face) {
            Some(FaceSurface::Plane { normal, point }) if along(arr(normal.vec())) => FaceShape::Level(frame.height(point)),
            Some(FaceSurface::Cylinder { origin, axis, radius }) if along(arr(axis.vec())) => {
                FaceShape::Round { at: frame.point_in(arr(origin)), radius, slope: 0.0 }
            }
            Some(FaceSurface::Cone { apex, axis, half_angle }) if along(arr(axis.vec())) => {
                FaceShape::Round { at: frame.point_in(arr(apex)), radius: 0.0, slope: half_angle.det_tan().abs() }
            }
            _ => FaceShape::Other,
        };
        FaceRoom { lo, hi, shape }
    });
    Some(rooms.collect())
}

/// The boxes of the faces of every one of `bodies`, by body name ([`face_rooms`]).
fn rooms_of(st: &ModelState, bodies: &[String], frame: &Frame) -> BTreeMap<String, Vec<FaceRoom>> {
    bodies.iter().filter_map(|n| Some((n.clone(), face_rooms(frame, st.body(n)?)?))).collect()
}

/// Whether nothing of a body, given by its `faces`, is in or under the hole `h` of `radius`, told
/// without asking a line of its faces (five for each hole of a plate of 200 held a form for
/// seconds): no face comes into the round column of the lines from `start`, halfway up the hole, all
/// the way down. A body in the column has a face in it, since it ends somewhere below. Left out are
/// a round face about the hole's own axis that is never narrower than the column (the wall, a
/// chamfer at its bottom), and the face level with the floor that the hole comes out of; both only
/// in the hole's `own` body, since a pin in the hole has such faces too. `false` is only "ask".
fn clear_of_hole(faces: &[FaceRoom], h: &Hole, radius: f64, start: f64, own: bool) -> bool {
    let column = OPEN_RADIUS * radius;
    let floor = h.top - h.depth;
    faces.iter().all(|f| {
        let beside = |k: usize, at: f64| (f.lo[k] - at).max(at - f.hi[k]).max(0.0);
        if f.lo[2] > start || beside(0, h.at.x).det_hypot(beside(1, h.at.y)) > column {
            return true;
        }
        match f.shape {
            _ if !own => false,
            // A lone pin's end is no wider than the hole; the face round the hole is.
            FaceShape::Level(z) => {
                let wider = f.lo[0] < h.at.x - radius - 0.1 * radius || f.hi[0] > h.at.x + radius + 0.1 * radius;
                (z - floor).abs() < 1e-6 && wider
            }
            FaceShape::Round { at, radius: r, slope } => {
                let off = (at[0] - h.at.x).det_hypot(at[1] - h.at.y);
                let (lo, hi) = (f.lo[2], f.hi[2].min(start));
                // Its narrowest: at the height nearest the axis's point.
                let narrowest = r + slope * (at[2].clamp(lo, hi.max(lo)) - at[2]).abs();
                off < resolve::TRUE_SHAPE && narrowest - off >= column
            }
            FaceShape::Other => false,
        }
    })
}

/// Whether `face` of `b` is a cylinder or cone along `frame`'s tool axis, centred on `at`: within
/// [`resolve::TRUE_SHAPE`], since a free-form hole's centre is fitted.
fn round_about(frame: &Frame, b: &ModelBody, face: usize, at: Vec2) -> Option<bool> {
    let (origin, axis, cylinder) = match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Cylinder { origin, axis, .. } => (origin, axis, true),
        FaceSurface::Cone { apex, axis, .. } => (apex, axis, false),
        _ => return None,
    };
    let o = frame.point_in(arr(origin));
    let along = dot(arr(axis.vec()), frame.z).abs() > 1.0 - 1e-9;
    let (dx, dy) = (o[0] - at.x, o[1] - at.y);
    (along && (dx * dx + dy * dy).sqrt() < resolve::TRUE_SHAPE).then_some(cylinder)
}

/// The faces of `b` that share an edge with `face`, with that edge's points.
fn neighbours(b: &ModelBody, face: usize) -> Vec<(usize, Vec<Vec3>)> {
    b.edge_points()
        .iter()
        .filter(|(fs, _)| fs.iter().any(|f| *f as usize == face))
        .flat_map(|(fs, pts)| fs.iter().map(|f| *f as usize).filter(|f| *f != face).map(|f| (f, pts.clone())))
        .collect()
}

/// The top of a modelled countersink (a cone round the hole's axis) sitting on `wall`'s top
/// edge at `top`, if there is one: the height where it meets the face above.
fn countersink_top(frame: &Frame, b: &ModelBody, wall: usize, at: Vec2, top: f64) -> Option<f64> {
    neighbours(b, wall)
        .into_iter()
        .find(|(f, pts)| pts.iter().all(|p| (frame.height(*p) - top).abs() < 1e-6) && round_about(frame, b, *f, at) == Some(false))
        .and_then(|(cone, _)| span(face_edge_points(b, cone).into_iter().map(|p| frame.height(p))))
        .map(|(_, hi)| hi)
}

/// The drill's own point, mm, where [`Strategy::Drill`]'s holes are drilled down to full size at
/// the foot of their walls, as far as the model shows a point there ([`point_modelled`]): a plain
/// "Hole depth", nothing typed past the bottom, no chamfer, no tap. 118 degrees when the tool
/// gives no angle. `None` for anything else, which goes as deep as it says (Verify Vera, 2026-12-26).
fn adds_its_point(strategy: &Strategy, tool: &Tool) -> Option<f64> {
    use solidcraft_doc::manufacture::model::{DrillCycle, ToolKind};
    use solidcraft_math::prelude::*;
    let Strategy::Drill { cycle, chamfer: None, tip_through, break_through, through_only, bottom_face: None, .. } = strategy else { return None };
    let goes_past = !through_only && (*tip_through || *break_through != 0.0);
    if goes_past || matches!(cycle, DrillCycle::Tap { .. }) || tool.kind != ToolKind::Drill {
        return None;
    }
    let angle = tool.tip_angle.filter(|a| a.is_finite() && *a > 1e-3 && *a < std::f64::consts::PI).unwrap_or(solidcraft_cam_toolpath::drill::USUAL_POINT.to_radians());
    Some(tool.diameter / 2.0 / (angle / 2.0).det_tan()).filter(|p| p.is_finite() && *p > 0.0)
}

/// How far under the foot of the wall of `h` (`diameter` across) a drill's point is modelled, mm:
/// the cone round its axis that narrows down from that foot, to its tip or to where it ends over a
/// smaller hole. 0 for a flat bottom, a through hole or anything else.
fn point_modelled(frame: &Frame, b: &ModelBody, h: &Hole, diameter: f64) -> f64 {
    let foot = h.top - h.depth;
    let near = |a: f64, b: f64| (a - b).abs() <= resolve::TRUE_SHAPE;
    let mut deep = 0.0_f64;
    for f in 0..b.body.face_count() {
        let Some(FaceSurface::Cone { apex, .. }) = true_shape::face_surface(&b.body, f) else { continue };
        if round_about(frame, b, f, h.at) != Some(false) {
            continue;
        }
        let points: Vec<[f64; 3]> = face_edge_points(b, f).into_iter().map(|p| frame.point_in(arr(p))).collect();
        let Some((low, high)) = span(points.iter().map(|p| p[2])) else { continue };
        // Its rim is the wall's own foot, all the way round.
        let rim = |p: &[f64; 3]| near(p[2], high) && near(len([p[0] - h.at.x, p[1] - h.at.y, 0.0]), diameter / 2.0);
        let tip = frame.height(apex);
        if !near(high, foot) || tip >= foot || !points.iter().any(rim) {
            continue;
        }
        // Whole, the only edge of it that is sure to be there is that rim: it ends at its tip.
        deep = deep.max(foot - if near(low, high) { tip } else { low.max(tip) });
    }
    deep
}

/// A hole a drill operation names (George, 2026-12-07): a round wall face along the tool
/// axis, or the hole's round top edge. A top edge stands for the wall it tops (or, over a
/// modelled countersink, the wall under the countersink), with the hole's top at the edge. For a
/// chamfering drill a picked wall's top is carried up a modelled countersink to the face above,
/// so the chamfer is sized where it meets the top face. The hole, its wall's diameter and the
/// body it is on.
pub(super) fn drill_hole(st: &ModelState, bodies: &[String], frame: &Frame, reference: &str, chamfer: bool) -> std::result::Result<(Hole, f64, String), String> {
    if let Ok((b, face)) = locate(st, bodies, reference, RefKind::Face) {
        let (mut h, d) = hole(frame, b, face, reference)?;
        if chamfer && let Some(top) = countersink_top(frame, b, face, h.at, h.top) {
            h.depth += top - h.top;
            h.top = top;
        }
        return Ok((h, d, b.name.clone()));
    }
    let (b, edge) = locate(st, bodies, reference, RefKind::Edge)?;
    let (at, top, _) = hole_rim(frame, b, edge, reference)?;
    let faces: Vec<usize> = b.edge_points().get(edge).map(|(fs, _)| fs.iter().map(|f| *f as usize).collect()).unwrap_or_default();
    // The wall this edge tops: its own top edge, or an edge of a countersink sitting on that top
    // edge. A rim lower down (a through hole's exit, an exit chamfer, a step) is refused (Vera,
    // on #270), since the hole would be read from there.
    let lower = || format!("`{reference}` is not the hole's top edge: pick the hole's round top edge");
    if let Some(wall) = faces.iter().copied().find(|f| round_about(frame, b, *f, at) == Some(true)) {
        let (mut h, d) = hole(frame, b, wall, reference)?;
        if (top - h.top).abs() > 1e-6 {
            return Err(lower());
        }
        // As for a picked wall: a chamfering drill sizes at a modelled countersink's top.
        if chamfer && let Some(up) = countersink_top(frame, b, wall, h.at, h.top) {
            h.depth += up - h.top;
            h.top = up;
        }
        return Ok((h, d, b.name.clone()));
    }
    let mut below = false;
    for cone in faces.iter().copied().filter(|f| round_about(frame, b, *f, at) == Some(false)) {
        for (wall, pts) in neighbours(b, cone) {
            if round_about(frame, b, wall, at) != Some(true) {
                continue;
            }
            let (mut h, d) = hole(frame, b, wall, reference)?;
            // The cone sits on the wall's top edge, and the picked edge is at or above it.
            if pts.iter().all(|p| (frame.height(*p) - h.top).abs() < 1e-6) && top >= h.top - 1e-6 {
                h.depth += top - h.top;
                h.top = top;
                return Ok((h, d, b.name.clone()));
            }
            // Another wall round the same axis may still be the one this cone sits on (a
            // chamfered step between two bores): the answer must not depend on face order (Vera).
            below = true;
        }
    }
    if below {
        return Err(lower());
    }
    Err(format!("`{reference}`: no hole wall meets this edge: pick the hole's wall or its round top edge"))
}

/// A hole's (or a boss's) round rim picked as an edge: a circle or arc round the tool axis, read
/// off the edge's own exact curve. Its centre in `frame`'s XY plane, its height and diameter.
pub(crate) fn hole_rim(frame: &Frame, b: &ModelBody, index: usize, reference: &str) -> std::result::Result<(Vec2, f64, f64), String> {
    use solidcraft_kernel::api::record::brep::Curve;
    let exact =
        true_shape::edge_exact(&b.body, index).ok_or_else(|| format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"))?;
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

/// A picked face as a probing target in `frame` (`cam_toolpath::probe`): a flat face facing up
/// the tool axis, a flat wall square to the frame's X or Y, or a cylinder along the tool axis
/// (a bore when its outward normal points at its axis).
pub(super) fn probe_target(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<ProbeFeature, String> {
    probe_shape(frame, b, face, reference, true)
}

/// [`probe_target`]; not `whole`: only the kind of face, its place and which way it looks, without
/// a flat one's outline or how much of a bore's wall stands, which take reading the part round it.
pub(super) fn probe_shape(frame: &Frame, b: &ModelBody, face: usize, reference: &str, whole: bool) -> std::result::Result<ProbeFeature, String> {
    let points = face_edge_points(b, face);
    let (bottom, top) = span(points.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}`: the face's edges could not be read"))?;
    match true_shape::face_surface(&b.body, face) {
        Some(FaceSurface::Plane { normal, point }) => {
            let n = arr(normal.vec());
            if dot(n, frame.z) > 1.0 - 1e-9 {
                let outline = if whole { floor(frame, b, face, reference)? } else { Vec::new() };
                return Ok(ProbeFeature::Top { z: frame.height(point), outline });
            }
            if dot(n, frame.z) < -1.0 + 1e-9 {
                return Err(format!("`{reference}` faces down, so the probe can't reach it"));
            }
            let at = frame.point_in(arr(point));
            for (axis, i, along_i, dir) in [(ProbeAxis::X, 0, 1, frame.x), (ProbeAxis::Y, 1, 0, frame.y)] {
                let d = dot(n, dir);
                if d.abs() > 1.0 - 1e-9 {
                    let (lo, hi) = span(points.iter().map(|p| frame.point_in(arr(*p))[along_i]))
                        .ok_or_else(|| format!("`{reference}`: the face's edges could not be read"))?;
                    return Ok(ProbeFeature::Side { axis, outward: d.signum(), at: at[i], along: (lo, hi), bottom, top });
                }
            }
            Err(format!("`{reference}` is not square to the setup's X, Y or Z: a probe measures along those axes"))
        }
        Some(FaceSurface::Cylinder { origin, axis, radius }) => {
            if dot(arr(axis.vec()), frame.z).abs() < 1.0 - 1e-9 {
                return Err(format!("`{reference}`: the cylinder is not along the tool axis"));
            }
            let c = frame.point_in(arr(origin));
            // Which way the face looks: at a point of its edge, its outward normal against the
            // way out from the axis.
            let p = points.first().copied().ok_or_else(|| format!("`{reference}`: the face's edges could not be read"))?;
            let normal = b
                .body
                .face_normal_at(face, p)
                .map_err(|e| format!("`{reference}`: {e}"))?
                .ok_or_else(|| format!("`{reference}`: the face's side could not be read"))?;
            let q = frame.point_in(arr(p));
            let n = frame.point_in(add(frame.origin, arr(normal)));
            let internal = (q[0] - c[0]) * n[0] + (q[1] - c[1]) * n[1] < 0.0;
            let center = Vec2::new(c[0], c[1]);
            let (bottom, top) = if internal && whole { touched_wall(frame, b, face, center, radius, (bottom, top)) } else { (bottom, top) };
            Ok(ProbeFeature::Cylinder { center, diameter: 2.0 * radius, internal, bottom, top })
        }
        _ => Err(format!("`{reference}` is neither flat nor a cylinder: a probe measures those")),
    }
}

/// The part of a bore's wall a probe can touch on all four sides: the heights in `frame` where the
/// wall stands at X+, X-, Y+ and Y- of `center` alike. Read on the exact faces, so a chamfer, a
/// round or a cross hole on one side is not counted as wall. `face` (of the edges' heights
/// `whole`) is taken with the bore's other half. Where the four sides leave it in pieces, the
/// highest at least [`TOUCHED_LEAST`] tall, else the tallest; nothing left is a wall of no height
/// at the top. The face's own heights come back unchanged when the four sides reach them.
fn touched_wall(frame: &Frame, b: &ModelBody, face: usize, center: Vec2, radius: f64, whole: (f64, f64)) -> (f64, f64) {
    /// How near (mm) a point counts as on the wall, and a height as the face's own.
    const ON_WALL: f64 = 1e-5;
    const TOUCHED_LEAST: f64 = 1.0;
    /// How near (mm) every edge of a face must run to the wall for the face to be looked at: loose,
    /// since the face's own shape decides.
    const NEAR_WALL: f64 = 0.02;
    // The bore's faces: the picked one, and those of the same cylinder that share its heights.
    let mut walls = vec![(face, face_edge_points(b, face))];
    // Only faces whose every edge lies on the wall, read off the edges in one go: a pick asks this
    // on the window's thread, and working out each face's own shape takes a while on a big part.
    let mut near: std::collections::BTreeMap<usize, bool> = std::collections::BTreeMap::new();
    for (faces, points) in b.edge_points().iter() {
        let on = points.iter().map(|p| frame.point_in(arr(*p))).all(|p| {
            let (dx, dy) = (p[0] - center.x, p[1] - center.y);
            ((dx * dx + dy * dy).sqrt() - radius).abs() <= NEAR_WALL
        });
        for f in faces {
            *near.entry(*f as usize).or_insert(true) &= on;
        }
    }
    for f in near.into_iter().filter(|(f, on)| *on && *f != face).map(|(f, _)| f) {
        let Some(FaceSurface::Cylinder { radius: r, .. }) = true_shape::face_surface(&b.body, f) else { continue };
        if (r - radius).abs() > resolve::TRUE_SHAPE || round_about(frame, b, f, center) != Some(true) {
            continue;
        }
        let points = face_edge_points(b, f);
        if span(points.iter().map(|p| frame.height(*p))).is_some_and(|(lo, hi)| lo < whole.1 && hi > whole.0) {
            walls.push((f, points));
        }
    }
    // A free-form wall runs up to TRUE_SHAPE off the cylinder read for it, and its other half's
    // cylinder may be that much off this one's place and size.
    let fitted = walls.iter().any(|(f, _)| !matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Cylinder { .. })));
    let accept = if fitted { 3.0 * resolve::TRUE_SHAPE } else { ON_WALL.max(b.body.tolerance().min(resolve::TRUE_SHAPE)) };
    let q = solidcraft_kernel::query::Query::of(&b.body);
    let mut common = vec![whole];
    for (x, y) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
        let at = |z: f64| {
            let [x, y, z] = frame.point_out([center.x + radius * x, center.y + radius * y, z]);
            Vec3::new(x, y, z)
        };
        let on = |z: f64| walls.iter().any(|(f, _)| q.face_contains(*f, at(z), accept));
        // The heights where an edge of the wall crosses this side, near enough to bisect from.
        let mut marks = vec![whole.0, whole.1];
        for (_, points) in &walls {
            for pair in points.windows(2) {
                let [p, n] = [pair[0], pair[1]].map(|p| frame.point_in(arr(p)));
                let side = |p: [f64; 3]| (p[1] - center.y) * x - (p[0] - center.x) * y;
                let ahead = |p: [f64; 3]| (p[0] - center.x) * x + (p[1] - center.y) * y > 0.0;
                let (sp, sn) = (side(p), side(n));
                if !(ahead(p) && ahead(n)) || (sp > accept && sn > accept) || (sp < -accept && sn < -accept) {
                    continue;
                }
                let along = if (sp - sn).abs() > accept { (sp / (sp - sn)).clamp(0.0, 1.0) } else { 0.5 };
                marks.extend([p[2], p[2] + (n[2] - p[2]) * along, n[2]]);
            }
        }
        marks.retain(|z| z.is_finite() && (whole.0..=whole.1).contains(z));
        marks.sort_by(f64::total_cmp);
        marks.dedup_by(|a, b| (*a - *b).abs() < ON_WALL);
        // Between two marks the wall stands all the way or not at all, but for the little an edge's
        // points lie off its curve: the end of a stretch is found between its marks' middles.
        let middles: Vec<(f64, bool)> = marks.windows(2).map(|w| (w[0] + w[1]) / 2.0).map(|z| (z, on(z))).collect();
        let end = |mut stands: f64, mut open: f64| {
            for _ in 0..40 {
                let z = (stands + open) / 2.0;
                if on(z) { stands = z } else { open = z }
            }
            stands
        };
        let mut stretches: Vec<(f64, f64)> = Vec::new();
        let mut from: Option<f64> = None;
        for (i, &(z, stands)) in middles.iter().enumerate() {
            let before = i.checked_sub(1).and_then(|i| middles.get(i));
            match (stands, from) {
                (true, None) => from = Some(before.map_or(whole.0, |b| end(z, b.0))),
                (false, Some(lo)) => {
                    stretches.push((lo, before.map_or(z, |b| end(b.0, z))));
                    from = None;
                }
                _ => {}
            }
        }
        if let Some(lo) = from {
            stretches.push((lo, whole.1));
        }
        common = common
            .iter()
            .flat_map(|(lo, hi)| stretches.iter().map(move |(a, z)| (lo.max(*a), hi.min(*z))))
            .filter(|(lo, hi)| hi - lo > ON_WALL)
            .collect();
    }
    let tall = |s: &(f64, f64)| s.1 - s.0;
    let highest = common.iter().filter(|s| tall(s) >= TOUCHED_LEAST - ON_WALL).max_by(|a, b| a.1.total_cmp(&b.1));
    let Some(&(lo, hi)) = highest.or_else(|| common.iter().max_by(|a, b| tall(a).total_cmp(&tall(b)))) else {
        return (whole.1, whole.1);
    };
    let same = |a: f64, own: f64| if (a - own).abs() <= (10.0 * ON_WALL).max(2.0 * accept) { own } else { a };
    (same(lo, whole.0), same(hi, whole.1))
}

/// How far (mm) from a face square to the tool axis a section of `b` must lie for the kernel to
/// read it: twice the body's tolerance (its points that close are one point). The kernel refuses
/// a plane within the tolerance of an edge's height as a section that does not close: the
/// comparison plate came from a STEP whose stated uncertainty is 0.01 mm, so every section 0.001
/// mm from its top or bottom was refused (its probes and its inside contour, 2026-12-22; a
/// look-alike plate written with that uncertainty is refused at 0.001 and 0.003, read at 0.01).
pub(super) fn section_clearance(b: &ModelBody) -> f64 {
    let t = b.body.tolerance();
    if t.is_finite() && t > 0.0 { 2.0 * t } else { 0.0 }
}

/// How far apart (mm) the ends of `b`'s section curves `z` up `frame` may be and still be joined,
/// tried in turn while the section doesn't close. An edge that climbs slowly over a floor, a
/// fillet's running out up a flat side wall, is only as true as it was made, and a plane crossing
/// it at a slant finds the two faces' ends further apart than that: such a part, modelled here,
/// was refused at 8 of 10 heights and read at 1e-4 (George's comparison part 8, 2026-12-23).
///
/// The slower the climb, the wider the gap: corners a surface model's stitching left .000002 mm
/// apart cost a pocket's fillet .09 mm of its height, read over and over (2026-12-26). So a gap is
/// joined up to what [`resolve::closed`] takes for a corner, whatever tolerance the body states.
/// Never over half the way to a flat face: the kernel takes a flat face that near the plane for the
/// section, so a floor would be read as part standing over it.
fn section_joins(frame: &Frame, b: &ModelBody, z: f64) -> impl Iterator<Item = f64> {
    let near = flat_heights(frame, b).map(|h| (h - z).abs()).fold(f64::INFINITY, f64::min);
    [1e-4, 1e-3, 1e-2].into_iter().filter(move |join| *join <= near / 2.0)
}

/// The height up `frame` of each of `b`'s flat faces square to the tool axis, those drawn
/// free-form among them, as [`prisms_read`] takes them for levels.
fn flat_heights(frame: &Frame, b: &ModelBody) -> impl Iterator<Item = f64> {
    (0..b.body.face_count()).filter_map(|f| match true_shape::face_surface(&b.body, f) {
        Some(FaceSurface::Plane { normal, point }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-6 => Some(frame.height(point)),
        _ => None,
    })
}

/// Where `b` is read for the height `z`: there, or clear of a flat face within the body's
/// tolerance of it, on the same side of that face. So near one the kernel gives the face's own
/// edges with the section's. It mostly refuses that, but some of it closes, and then an open
/// counterbore or the floor inside a ledge reads as solid (Fusion comparison part 9, 2026-12-24).
/// `None` between two flat faces too close together to stand clear of both. On a face (within
/// [`resolve::ON_PLANE`]) the height stays: that read is the face itself.
fn clear_of_flats(frame: &Frame, b: &ModelBody, z: f64) -> Option<f64> {
    let near = b.body.tolerance();
    if near.is_nan() || near <= resolve::ON_PLANE {
        return Some(z);
    }
    let (mut below, mut above) = (f64::NEG_INFINITY, f64::INFINITY);
    for h in flat_heights(frame, b) {
        if h <= z { below = below.max(h) } else { above = above.min(h) }
    }
    let to_face = (z - below).min(above - z);
    if to_face > near || to_face <= resolve::ON_PLANE {
        return Some(z);
    }
    let clear = section_clearance(b).min((above - below) / 2.0);
    (clear > near).then(|| z.max(below + clear).min(above - clear))
}

/// A section read while picks are ([`sections_once`]): its body, plane and heights, and the answer.
struct SectionKept {
    body: solidcraft_kernel::Body,
    at: Vec<u64>,
    section: std::result::Result<Vec<Region2>, String>,
}

/// Most sections [`sections_once`] keeps at a time: the picks of one operation lie at few heights.
const MOST_SECTIONS: usize = 16;

thread_local! {
    /// The sections kept by [`sections_once`] on this thread; `None` outside it.
    static SECTIONS: std::cell::RefCell<Option<Vec<SectionKept>>> = const { std::cell::RefCell::new(None) };
}

/// A section that takes longer than this (seconds) has a stage line of its own.
const SLOW_SECTION: f64 = 0.1;

/// `f`, with each section [`section_clear`] reads in it on this thread read once: every floor
/// picked at one height asks for the same ones, several times each, and a section of a plate with
/// forty pockets takes as long as cutting them all.
fn sections_once<R>(f: impl FnOnce() -> R) -> R {
    /// Lets the kept sections go, also when `f` panics.
    struct Done(Option<Vec<SectionKept>>);
    impl Drop for Done {
        fn drop(&mut self) {
            SECTIONS.with(|s| *s.borrow_mut() = self.0.take());
        }
    }
    let _done = Done(SECTIONS.with(|s| s.borrow_mut().replace(Vec::new())));
    f()
}

/// The sections one body's prisms were made from, by [`section_place`]; `None`: refused.
struct BodySections {
    body: solidcraft_kernel::Body,
    read: std::collections::HashMap<Vec<u64>, Option<Vec<Region2>>>,
    /// How many sides they have, all together.
    sides: usize,
}

/// Sections of the bodies asked for last, the newest at the end: at most `bodies` of them, with
/// `sides` sides together.
struct SectionStore {
    all: Vec<BodySections>,
    bodies: usize,
    sides: usize,
}

impl SectionStore {
    /// `body`'s section at `at`, where it was read before.
    fn had(&self, body: &solidcraft_kernel::Body, at: &[u64]) -> Option<Option<Vec<Region2>>> {
        self.all.iter().find(|k| k.body.same_shape(body))?.read.get(at).cloned()
    }

    /// Keeps `section`, letting go of the bodies asked for longest ago to make room. A body too big
    /// to keep whole keeps what it has: the rest is read each time.
    fn keep(&mut self, body: &solidcraft_kernel::Body, at: Vec<u64>, section: Option<Vec<Region2>>) {
        let loops = |r: &Region2| r.outer.segs.len() + r.holes.iter().map(|h| h.segs.len()).sum::<usize>();
        let sides = 1 + section.iter().flatten().map(loops).sum::<usize>();
        let mut of_it = match self.all.iter().position(|k| k.body.same_shape(body)) {
            Some(i) => self.all.remove(i),
            None => BodySections { body: body.clone(), read: std::collections::HashMap::new(), sides: 0 },
        };
        let with = of_it.sides + sides;
        while !self.all.is_empty() && (self.all.len() >= self.bodies || self.all.iter().map(|k| k.sides).sum::<usize>() + with > self.sides) {
            self.all.remove(0);
        }
        if with <= self.sides && of_it.read.insert(at, section).is_none() {
            of_it.sides = with;
        }
        self.all.push(of_it);
    }
}

/// The sections read for [`prisms_above`]: every toolpath in a setup keeps out of the same bodies,
/// and a body of thousands of faces has thousands of heights to be read at, minutes of work. All
/// their sides take about 50 MB at most.
static PRISM_SECTIONS: std::sync::Mutex<SectionStore> = std::sync::Mutex::new(SectionStore { all: Vec::new(), bodies: 8, sides: 500_000 });

/// Lets go of the sections kept for the next toolpath: a design was closed, whose bodies they hold,
/// or the computer is nearly out of memory.
pub(crate) fn let_go_sections() {
    PRISM_SECTIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).all.clear();
}

/// What says which section of a body is asked for: the frame and the heights.
fn section_place(frame: &Frame, heights: &[f64]) -> Vec<u64> {
    [frame.origin, frame.x, frame.y, frame.z].iter().flatten().chain(heights).map(|v| v.to_bits()).collect()
}

/// [`section_clear`], read off the body once for every toolpath that asks.
fn section_kept(frame: &Frame, b: &ModelBody, heights: &[f64]) -> std::result::Result<Vec<Region2>, String> {
    let kept = || PRISM_SECTIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let at = section_place(frame, heights);
    let had = kept().had(&b.body, &at);
    if let Some(had) = had {
        return had.ok_or_else(|| unread_at_one_height(b));
    }
    let section = section_clear(frame, b, heights);
    kept().keep(&b.body, at, section.as_ref().ok().cloned());
    section
}

/// `b`'s section at the first of `heights` the kernel reads: a later height is a retry further
/// from the face below it. Inside [`sections_once`] the same one is read once.
pub(super) fn section_clear(frame: &Frame, b: &ModelBody, heights: &[f64]) -> std::result::Result<Vec<Region2>, String> {
    if SECTIONS.with(|s| s.borrow().is_none()) {
        return section_read(frame, b, heights);
    }
    let at: Vec<u64> = [frame.origin, frame.x, frame.y, frame.z].iter().flatten().chain(heights).map(|v| v.to_bits()).collect();
    let had = SECTIONS.with(|s| s.borrow().iter().flatten().find(|k| k.at == at && k.body.same_shape(&b.body)).map(|k| k.section.clone()));
    if let Some(section) = had {
        return section;
    }
    let section = section_read(frame, b, heights);
    SECTIONS.with(|s| {
        if let Some(kept) = s.borrow_mut().as_mut() {
            if kept.len() >= MOST_SECTIONS {
                kept.remove(0);
            }
            kept.push(SectionKept { body: b.body.clone(), at, section: section.clone() });
        }
    });
    section
}

/// [`section_clear`], read off the body. The first refusal is kept for when none reads.
fn section_read(frame: &Frame, b: &ModelBody, heights: &[f64]) -> std::result::Result<Vec<Region2>, String> {
    #[cfg(test)]
    SECTIONS_READ.with(|n| n.set(n.get() + 1));
    let started = web_time::Instant::now();
    let read = section_at_first(frame, b, heights);
    let took = started.elapsed().as_secs_f64();
    if took > SLOW_SECTION {
        solidcraft_cam_surface::stage_times::print(if read.is_ok() { "one section of a body" } else { "one section of a body, refused" }, took);
    }
    read
}

#[cfg(test)]
thread_local! {
    /// How many sections this thread read off a body (tests).
    pub(crate) static SECTIONS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The section [`section_read`] times.
fn section_at_first(frame: &Frame, b: &ModelBody, heights: &[f64]) -> std::result::Result<Vec<Region2>, String> {
    let mut first = None;
    for &z in heights {
        let clear = clear_of_flats(frame, b, z).ok_or_else(|| "between two flat faces too close to read apart".to_string());
        let read = clear.and_then(|z| {
            let plane = frame.plane_at(z).map_err(|e| e.to_string())?;
            resolve::section_regions(&Solidcore, &b.body, &plane).or_else(|e| {
                let joined = |join| resolve::section_regions_joined(&Solidcore, &b.body, &plane, join).ok();
                section_joins(frame, b, z).find_map(joined).ok_or_else(|| e.to_string())
            })
        });
        match read {
            Ok(regions) => return Ok(regions),
            Err(e) => {
                first.get_or_insert((z, e));
            }
        }
    }
    // The height and the frame go to the log, so a refusal on a part that can't leave the shop can
    // be found from it (a comparison plate); the panel says it in shop words.
    if let Some((z, e)) = first {
        let tried: Vec<String> = heights.iter().map(|z| format!("{z:.6}")).collect();
        log::warn!(
            "body {:?}: {e} (section {z:.9} mm up the work frame, origin {:?}, X {:?}, Z {:?}; tried {})",
            b.name,
            frame.origin,
            frame.x,
            frame.z,
            tried.join(", ")
        );
    }
    Err(unread_at_one_height(b))
}

fn unread_at_one_height(b: &ModelBody) -> String {
    format!("the shape of {} could not be read at one height", b.name)
}

/// Two levels of a body's prisms closer than this (mm) are one level; see `prisms`.
pub(super) const THIN_SLAB: f64 = 1e-4;

/// A body as a stack of prisms in `frame`, each a **superset** of the body over its slab's
/// heights, so a move clear of the prisms is clear of the body. The slabs are cut at every height
/// a flat face lies at (square to the tool axis) and at the top and bottom of every sloped face's
/// box. A slab's regions are the union of the body's sections just inside its two ends and the
/// rectangle (in the frame) of the box of every sloped face reaching into it. Why that holds all
/// of the body over the slab: a vertical line through the body there leaves it through the top
/// end, a flat face (only at a slab's ends), an upright face (a plane or a cylinder along the
/// tool axis, whose trace lies on the end sections' edges) or a sloped face (inside its box).
/// Exact for a body of flat and upright faces (what 2.5D machines); a draft, a fillet or a dome
/// is taken at its box, larger than it is, never smaller. A free-form wall that is an upright
/// plane or cylinder within .0001 in (`resolve::TRUE_SHAPE`) counts as upright, so between the
/// sections it may reach that much past the prism; at its box it would fill its own hole.
///
/// A slab the kernel can't section at any height (an edge a hair off level runs through it, where
/// a fillet dies out in a wall: George's bar, 2026-12-23) is taken as all that stands over it: the
/// slab above it, the flat faces between the two and the sloped faces' boxes. The same line,
/// followed up, leaves the body through one of those. A tool coming down into the slab has to
/// pass what stands over it anyway; one going in sideways under an overhang is kept out of more
/// than the body there, which is the safe side.
fn prisms(frame: &Frame, b: &ModelBody, kind: ObstacleKind) -> std::result::Result<Vec<Obstacle>, String> {
    prisms_above(frame, b, kind, f64::NEG_INFINITY, None, None)
}

/// A rectangle in a frame's X and Y: its low and its high corner.
pub(super) type Window = ([f64; 2], [f64; 2]);

/// Where a probe whose tip stays in the box from `low` to `high` can be, seen from above: that box
/// and the probe's widest part round it.
pub(super) fn probe_window(low: [f64; 3], high: [f64; 3], bands: &[solidcraft_cam_toolpath::probe::ToolBand]) -> Window {
    let wide = bands.iter().map(|b| b.radius).fold(0.0, f64::max);
    ([low[0] - wide, low[1] - wide], [high[0] + wide, high[1] + wide])
}

/// [`prisms`], without the slabs that end at `floor` or below it (a height in `frame`): each slab
/// costs two sections of the body, and a tool that stays above `floor` never meets those.
///
/// With `seen`, the prisms hold the body only where they are inside that window, for a tool that
/// never leaves it: a face whose box is outside starts no slab of its own. Between two heights
/// with nothing but upright faces in the window, any height tells what stands there, so a vise of
/// a thousand faces costs a few sections, not two for every height it has a face at.
///
/// # Errors
/// The body can't be read, in words, or `stop` was set ([`STOPPED`]): asked before every slab.
pub(super) fn prisms_above(
    frame: &Frame,
    b: &ModelBody,
    kind: ObstacleKind,
    floor: f64,
    seen: Option<Window>,
    stop: Option<&AtomicBool>,
) -> std::result::Result<Vec<Obstacle>, String> {
    prisms_read(frame, b, kind, floor, seen, |heights| {
        if stop.is_some_and(|f| f.load(Ordering::Relaxed)) { Err(STOPPED.into()) } else { section_kept(frame, b, heights) }
    })
    .and_then(|read| if stop.is_some_and(|f| f.load(Ordering::Relaxed)) { Err(STOPPED.into()) } else { Ok(read) })
}

/// [`prisms_above`] with `b`'s section at the first of some heights that can be read as `section`
/// gives it ([`section_clear`]).
fn prisms_read(
    frame: &Frame,
    b: &ModelBody,
    kind: ObstacleKind,
    floor: f64,
    seen: Option<Window>,
    section: impl Fn(&[f64]) -> std::result::Result<Vec<Region2>, String> + Sync,
) -> std::result::Result<Vec<Obstacle>, String> {
    let all = b.edge_points();
    let Some((lo, hi)) = span(all.iter().flat_map(|(_, pts)| pts.iter().map(|p| frame.height(*p)))) else {
        return Ok(Vec::new());
    };
    let boxes = b.body.face_boxes().ok_or_else(|| format!("body {:?}: the kernel could not box its faces", b.name))?;
    let mut levels = vec![lo, hi];
    // Faces that are neither flat (a level) nor upright (a wall the end sections already hold):
    // each one's box in the frame, as a rectangle over its heights, and the way it looks.
    let mut sloped: Vec<(f64, f64, Region2)> = Vec::new();
    let mut looks: Vec<(Looks, [f64; 3], [f64; 3])> = Vec::new();
    let mut flat: Vec<(f64, usize)> = Vec::new();
    // The levels of the faces outside `seen`: no slab ends there, but a section keeps off them.
    let mut outside: Vec<f64> = Vec::new();
    for face in 0..b.body.face_count() {
        if let (Some((low, high)), Some(bx)) = (seen, boxes.get(face)) {
            let (min, max) = box_in(frame, bx);
            if (0..2).any(|k| max[k] < low[k] || min[k] > high[k]) {
                outside.extend([min[2].max(lo), max[2].min(hi)]);
                continue;
            }
        }
        let surface = true_shape::face_surface(&b.body, face);
        match surface {
            Some(FaceSurface::Plane { normal, point }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9 => {
                levels.push(frame.height(point));
                if dot(arr(normal.vec()), frame.z) > 0.0 {
                    flat.push((frame.height(point), face));
                }
                continue;
            }
            Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), frame.z).abs() < 1e-9 => continue,
            Some(FaceSurface::Cylinder { axis, .. }) if dot(arr(axis.vec()), frame.z).abs() > 1.0 - 1e-9 => continue,
            _ => {}
        }
        let Some(bx) = boxes.get(face) else { return Err(format!("body {:?}: face {face} has no box", b.name)) };
        let (min, max) = box_in(frame, bx);
        let way = looks_of(&b.body, face, surface.as_ref(), frame, min, max);
        // A free-form wall along the tool axis is held by the end sections, as an upright plane is.
        if way == Looks::Upright {
            continue;
        }
        let (z0, z1) = (min[2].max(lo), max[2].min(hi));
        levels.extend([z0, z1]);
        sloped.push((z0, z1, rectangle(min, max)));
        looks.push((way, min, max));
    }
    let ends = levels.clone();
    levels.append(&mut outside);
    levels.retain(|z| z.is_finite());
    levels.sort_by(f64::total_cmp);
    // Levels closer than THIN_SLAB are one level (a face box read a hair loose, a STEP's noise):
    // a slab that thin would put its end sections within `resolve::ON_PLANE` of a flat face, which
    // the kernel then takes whole beside the side faces' own section curves and refuses as a
    // section that does not close (a comparison plate's probes and inside contours).
    // The highest level is kept, so the stack still reaches the body's top.
    let mut kept: Vec<f64> = Vec::with_capacity(levels.len());
    for z in levels {
        match kept.last_mut() {
            Some(last) if z - *last < THIN_SLAB => {
                if z >= hi {
                    *last = z;
                }
            }
            _ => kept.push(z),
        }
    }
    let levels = kept;
    let clear = section_clearance(b);
    // A level merged into one within THIN_SLAB of it still ends a slab there.
    let ends_slab = |z: f64| seen.is_none() || ends.iter().any(|e| (e - z).abs() < THIN_SLAB);
    // Each slab with the heights between two levels it is made of: all of them the same inside
    // `seen`, and just the slab itself without one.
    let mut slabs: Vec<Vec<[f64; 2]>> = Vec::new();
    for w in levels.windows(2) {
        match slabs.last_mut() {
            Some(slab) if !ends_slab(w[0]) => slab.push([w[0], w[1]]),
            _ => slabs.push(vec![[w[0], w[1]]]),
        }
    }
    slabs.retain(|slab| slab.last().is_some_and(|[_, top]| *top > floor));
    // Each slab on its own, so they are read on every core.
    let read = solidcraft_cam_par::try_map(slabs.len(), |i| -> std::result::Result<_, String> {
        let Some((first, last)) = slabs.get(i).and_then(|slab| Some((*slab.first()?, *slab.last()?))) else { return Ok(None) };
        let (bottom, top) = (first[0], last[1]);
        // Just inside each end, so a flat face at the level is not cut edge-on: a quarter of a thin
        // slab (at least THIN_SLAB / 4, far past `resolve::ON_PLANE`), 0.001 mm otherwise, or the
        // body's section clearance when that is more (a STEP's tolerance, see
        // `section_clearance`).
        let inset = |[z0, z1]: [f64; 2]| ((z1 - z0) * 0.25).min(1e-3_f64.max(clear));
        let mut regions = Vec::new();
        // An end the kernel refuses (a plane a hair from an edge, see `section_clear`) is read
        // at the slab's middle instead, else a quarter or three quarters up: any height inside
        // the slab holds all of it but the sloped faces (in their boxes, added below), since a
        // vertical line between two heights inside a slab leaves the body only through a sloped
        // face (no flat face lies inside a slab, and an upright face runs along the line).
        let mut refused = false;
        for z in [bottom + inset(first), top - inset(last)] {
            match section(&[z]) {
                Ok(r) => regions.extend(r),
                Err(_) => refused = true,
            }
        }
        if refused {
            // In its thickest part, so none of the three is at a face outside `seen`.
            let thick = |s: &[f64; 2]| s[1] - s[0];
            let part = slabs.get(i).and_then(|slab| slab.iter().copied().max_by(|a, b| thick(a).total_cmp(&thick(b)))).unwrap_or(first);
            let (z0, span) = (part[0], thick(&part));
            let inside = [z0 + span * 0.5, z0 + span * 0.25, z0 + span * 0.75];
            match section(&inside) {
                Ok(r) => regions.extend(r),
                Err(_) => return Ok(Some((bottom, top, None))),
            }
        }
        // What stands inside the slab and at neither end lies between a face that looks down and
        // one that looks up. So with both ends read, a countersink's cone on its own is held by
        // them, and its box is not: that box closed an open slot beside it (2026-12-25).
        let here = |k: usize| sloped.get(k).is_some_and(|(z0, z1, _)| *z0 < top - 1e-9 && *z1 > bottom + 1e-9);
        let over = |min: &[f64; 3], max: &[f64; 3]| {
            let apart = |a: &[f64; 3], b: &[f64; 3]| (0..2).any(|i| min[i] > b[i] || max[i] < a[i]);
            looks.iter().enumerate().any(|(k, (l, a, b))| *l == Looks::Up && !apart(a, b) && here(k))
        };
        for (k, (_, _, r)) in sloped.iter().enumerate().filter(|(k, _)| here(*k)) {
            let held = match looks.get(k) {
                Some((Looks::Up, ..)) => !refused,
                Some((Looks::Down, min, max)) => !refused && !over(min, max),
                _ => false,
            };
            if !held {
                regions.push(r.clone());
            }
        }
        Ok(Some((bottom, top, Some(regions))))
    })?;
    // From the top down, so the slab over an unread one is known; nothing stands over the top one.
    let mut out: Vec<Obstacle> = Vec::new();
    let mut over: Vec<Region2> = Vec::new();
    for (bottom, top, regions) in read.into_iter().flatten().rev() {
        let regions = match regions {
            Some(regions) => regions,
            None => {
                let mut all = std::mem::take(&mut over);
                for (z, face) in flat.iter().filter(|(z, _)| (z - top).abs() <= THIN_SLAB) {
                    let read = resolve::floor_regions(&Solidcore, &b.body, &frame.plane_at(*z)?, Some(&[*face])).unwrap_or_default();
                    match boxes.get(*face) {
                        _ if !read.is_empty() => all.extend(read),
                        Some(bx) => {
                            let (min, max) = box_in(frame, bx);
                            all.push(rectangle(min, max));
                        }
                        None => return Err(format!("body {:?}: face {face} has no box", b.name)),
                    }
                }
                all.extend(sloped.iter().filter(|(z0, z1, _)| *z0 < top + THIN_SLAB && *z1 > bottom - THIN_SLAB).map(|(_, _, r)| r.clone()));
                all
            }
        };
        over.clone_from(&regions);
        if !regions.is_empty() {
            out.push(Obstacle { kind, name: b.name.clone(), regions, bottom, top });
        }
    }
    out.reverse();
    Ok(out)
}

/// The lowest and highest corner in `frame` of a box in the world.
pub(super) fn box_in(frame: &Frame, bx: &cad_geom::Aabb3) -> ([f64; 3], [f64; 3]) {
    let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for c in 0..8 {
        let corner = [
            if c & 1 == 0 { bx.min.x } else { bx.max.x },
            if c & 2 == 0 { bx.min.y } else { bx.max.y },
            if c & 4 == 0 { bx.min.z } else { bx.max.z },
        ];
        let p = frame.point_in(corner);
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    (min, max)
}

/// The rectangle over the X and Y of two corners.
pub(super) fn rectangle(min: [f64; 3], max: [f64; 3]) -> Region2 {
    let outer = Loop2::polygon(&[Vec2::new(min[0], min[1]), Vec2::new(max[0], min[1]), Vec2::new(max[0], max[1]), Vec2::new(min[0], max[1])]);
    Region2 { outer, holes: Vec::new() }
}

/// What [`other_parts`] found.
#[derive(Default)]
struct OtherParts {
    parts: Vec<Obstacle>,
    /// The bodies looked at, those with nothing in reach of the tool among them: one of them
    /// growing changes the toolpath.
    read: Vec<String>,
    findings: Vec<Finding>,
}

/// The setup's part bodies that `picked` (the bodies an operation's picks are on) leaves out, as
/// prisms in `frame`, for a 2.5D strategy to keep its tool out of (George's comparison part 3,
/// 2026-12-22: a contour round a plate ran through the corner bodies beside it). A body that
/// can't be read is a red finding, never a refusal. The stock's own body and a fixture's are not
/// parts. A face with nothing picked cuts no body of its own: in a setup of several it keeps out
/// of each one standing above its bottom. None for a strategy that cuts nothing itself or is made
/// elsewhere, or with nothing picked. One that cuts to a bottom height reads no body below it, a
/// Face over a big part next to nothing of it.
fn other_parts(st: &ModelState, setup: &Setup, bodies: &[String], frame: &Frame, strategy: &Strategy, picked: &[String], stop: Stop) -> OtherParts {
    let reads = match strategy {
        Strategy::Face { .. } => bodies.len() > 1,
        Strategy::Contour2d { .. }
        | Strategy::Slot { .. }
        | Strategy::Chamfer2d { .. }
        | Strategy::Pocket2d { .. }
        | Strategy::Adaptive2d { .. }
        | Strategy::Drill { .. }
        | Strategy::ThreadMill { .. }
        | Strategy::Bore { .. }
        | Strategy::Trace { .. } => !picked.is_empty(),
        _ => false,
    };
    let others: Vec<&String> = bodies.iter().filter(|n| reads && !picked.contains(n)).collect();
    part_prisms(st, setup, frame, &others, strategy, stop)
}

/// The part bodies `names` of `setup` as prisms in `frame`, but its stock and its fixtures, as far down
/// as `strategy` goes, and a red line for each that can't be read.
fn part_prisms(st: &ModelState, setup: &Setup, frame: &Frame, names: &[&String], strategy: &Strategy, stop: Stop) -> OtherParts {
    let mut found = OtherParts::default();
    let floor = match strategy {
        Strategy::Face { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. } => lowest_reached(passes),
        _ => f64::NEG_INFINITY,
    };
    for &name in names {
        let stock = matches!(&setup.stock, Stock::Body { body, also, .. } if body == name || also.contains(name));
        if stock || setup.fixture_bodies.contains(name) || found.read.contains(name) {
            continue;
        }
        // One gone from the design is said for every strategy ([`bodies_gone`]).
        let Some(b) = st.body(name) else { continue };
        found.read.push(name.clone());
        let read =
            if b.body.is_mesh() { Err("it is a mesh".to_string()) } else { prisms_above(frame, b, ObstacleKind::Part, floor, None, stop.flag()) };
        match read {
            Ok(p) => found.parts.extend(p),
            Err(e) => found.findings.push(Finding {
                at: [0.0; 3],
                kind: FindingKind::PartNotKept {
                    body: name.clone(),
                    why: format!("{name}, another part body in this setup, could not be read ({e}), so the tool was not kept out of it"),
                },
            }),
        }
    }
    found
}

/// Below this height (mm) no part body matters to a toolpath cutting to the bottom of `passes`: the
/// tool never goes there, nor is a link held over a body that ends there.
fn lowest_reached(passes: &solidcraft_doc::manufacture::model::Passes) -> f64 {
    passes.bottom + passes.axial_stock_to_leave.min(0.0) - solidcraft_cam_toolpath::fixtures::PART_CLEAR_OVER - 0.01
}

/// One red line for each part body and fixture body of `setup` that is not in the design (deleted, or
/// back under another name), whatever `op` is: nothing keeps the tool out of it. None for a fixture `op`
/// ignores anyway, nor for a Manual NC entry, which cuts
/// nothing, nor where no toolpath was made, which says why itself.
fn bodies_gone(st: &ModelState, setup: &Setup, op: &Operation, made: &Toolpath) -> Vec<Finding> {
    if solidcraft_doc::manufacture::is_manual_nc(op) || made.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        return Vec::new();
    }
    let said = |name: &String| made.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartNotKept { body, .. } if body == name));
    let gone: BTreeSet<&String> = setup.part_bodies.iter().filter(|n| st.body(n).is_none() && !said(n)).collect();
    let line = |name: &String| {
        let why = format!("{name}, a part body of this setup, is no longer in the design, so the tool was not kept out of it");
        Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: name.clone(), why } }
    };
    let said = |name: &String| made.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { fixture, .. } if fixture == name));
    let left_out = |name: &String| op.fixtures_ignored.contains(name) || setup.part_bodies.contains(name);
    let fixtures: BTreeSet<&String> = setup.fixture_bodies.iter().filter(|n| st.body(n).is_none() && !left_out(n) && !said(n)).collect();
    let fixture = |name: &String| {
        let reason = "it is no longer in the design".to_string();
        Finding { at: [0.0; 3], kind: FindingKind::FixtureUnchecked { fixture: name.clone(), reason } }
    };
    gone.into_iter().map(line).chain(fixtures.into_iter().map(fixture)).collect()
}

/// How many heights a sloped or curved stretch of a picked body is read at between two of its
/// levels, for [`standing_over`].
const CURVED_READS: u32 = 8;

/// `b` where it stands over `level` (a contour's or chamfer's picked edges), as the sections the
/// operation keeps its cutter out of: an upright stretch once, exact over all its heights; a stretch with a sloped
/// or curved face at single heights, exact at each, close together over `level` where the
/// cutter's corner is (`corner`, its radius) and at a sideways cylinder's widest. Never more than
/// the body, so no good cut is lost.
fn standing_over(frame: &Frame, b: &ModelBody, level: f64, corner: f64) -> std::result::Result<Standing, String> {
    standing_between(frame, b, level, f64::INFINITY, corner)
}

/// [`standing_over`] `level`, read no higher than `most`.
fn standing_between(frame: &Frame, b: &ModelBody, level: f64, most: f64, corner: f64) -> std::result::Result<Standing, String> {
    let all = b.edge_points();
    let boxes = b.body.face_boxes().ok_or_else(|| format!("body {:?}: the kernel could not box its faces", b.name))?;
    let edges = span(all.iter().flat_map(|(_, pts)| pts.iter().map(|p| frame.height(*p))));
    let mut levels: Vec<f64> = edges.map(|(lo, hi)| vec![lo, hi]).unwrap_or_default();
    let mut sloped: Vec<(f64, f64)> = Vec::new();
    for face in 0..b.body.face_count() {
        let surface = true_shape::face_surface(&b.body, face);
        match surface {
            Some(FaceSurface::Plane { normal, point }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9 => {
                levels.push(frame.height(point));
                continue;
            }
            Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), frame.z).abs() < 1e-9 => continue,
            Some(FaceSurface::Cylinder { axis, .. }) if dot(arr(axis.vec()), frame.z).abs() > 1.0 - 1e-9 => continue,
            Some(FaceSurface::Cylinder { axis, origin, .. }) if dot(arr(axis.vec()), frame.z).abs() < 1e-9 => {
                levels.push(frame.height(origin));
            }
            _ => {}
        }
        let Some(bx) = boxes.get(face) else { return Err(format!("body {:?}: face {face} has no box", b.name)) };
        let (min, max) = box_in(frame, bx);
        // A free-form wall along the tool axis is the same at every height, as an upright plane is.
        if surface.is_none() && looks_of(&b.body, face, None, frame, min, max) == Looks::Upright {
            continue;
        }
        sloped.push((min[2], max[2]));
    }
    // A sloped face's box is grown by the body's tolerance, so one that opens in a flat face
    // reaches that far past it, where there is nothing of the body or only what goes on. A section
    // that near a flat face is the face itself or worse: over a STEP part's top, whose stated
    // uncertainty is .01 mm, a counterbore's closed rim read as solid and the chamfer in it was
    // left out (Fusion comparison part 9, 2026-12-24). A box ending there ends at the flat face,
    // however loose the body no more than .004 in away.
    let clear = section_clearance(b);
    let flat = levels.clone();
    let settled = |z: f64| {
        let near = flat.iter().copied().filter(|f| (f - z).abs() <= clear.min(CHAMFER_TOUCH_MOST));
        near.reduce(|a, b| if (b - z).abs() < (a - z).abs() { b } else { a }).unwrap_or(z)
    };
    for s in &mut sloped {
        *s = (settled(s.0), settled(s.1));
        levels.extend([s.0, s.1]);
    }
    let top = edges.map_or(level, |(_, hi)| hi);
    let top = sloped.iter().map(|(_, hi)| *hi).fold(top, f64::max);
    // By a flat face it ends there, or a sliver nothing can be read in is left between the two.
    let most = settled(most);
    if most < top {
        levels.push(most);
    }
    let top = top.min(most);
    levels.retain(|z| z.is_finite() && *z > level + THIN_SLAB && *z <= top);
    levels.push(level);
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|z, below| *z - *below < THIN_SLAB);
    let (mut out, mut unread) = (Vec::new(), Vec::new());
    for w in levels.windows(2) {
        let [bottom, top] = [w[0], w[1]];
        let height = top - bottom;
        if !sloped.iter().any(|(lo, hi)| *lo < top - THIN_SLAB && *hi > bottom + THIN_SLAB) {
            let regions = match section_clear(frame, b, &[bottom + height * 0.5, bottom + height * 0.25, bottom + height * 0.75]) {
                Ok(regions) => regions,
                // Two flat faces too close to read between: the rest of the body is still kept off.
                Err(_) if height <= 2.0 * clear => {
                    unread.extend((height > UNREAD_SAID).then_some((bottom, top)));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if !regions.is_empty() {
                out.push(OwnSection { name: b.name.clone(), regions, bottom, top, over: None });
            }
            continue;
        }
        let inset = (height * 0.25).min(1e-3_f64.max(clear));
        let mut up: Vec<f64> = (0..=CURVED_READS).map(|k| height * f64::from(k) / f64::from(CURVED_READS)).collect();
        // The cutter's corner runs from the picked edges up, whatever slabs that crosses.
        up.extend(corner_heights(corner).into_iter().map(|h| level + h - bottom).filter(|h| *h > 0.0 && *h < height));
        let mut heights: Vec<f64> = up.into_iter().map(|h| bottom + h.clamp(inset, height - inset)).collect();
        heights.sort_by(f64::total_cmp);
        heights.dedup();
        let (reads, missed) = read_close(&heights, |z| section_clear(frame, b, &[z]))?;
        unread.extend(missed);
        out.extend(reads.into_iter().filter(|(_, regions)| !regions.is_empty()).map(|(z, regions)| OwnSection {
            name: b.name.clone(),
            regions,
            bottom: z,
            top: z,
            over: None,
        }));
    }
    Ok((out, unread))
}

/// The sections [`standing_over`] read, and the stretches of heights (from, to) it could not.
type Standing = (Vec<OwnSection>, Vec<(f64, f64)>);

/// The red line for the tallest of `unread`, the stretches of heights (mm over `what`) `name` could
/// not be read at.
fn not_read_over(name: &str, what: &str, unread: &[(f64, f64)]) -> Option<Finding> {
    let (lo, hi) = unread.iter().max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))?;
    let (from, to) = (lo.max(0.0) / MM_PER_INCH, hi / MM_PER_INCH);
    let why = format!(
        "{name} could not be read from {from:.4} in to {to:.4} in over {what}, so the tool was not kept out of it there: a fillet may be nicked"
    );
    Some(Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: name.to_string(), why } })
}

/// How close (mm, .0002 in) a read is brought to a height the kernel refuses.
const READ_CLOSE: f64 = 0.005;
/// The tallest stretch (mm, .001 in) left unread without a word: two reads that close on either
/// side leave nothing a cutter would show.
const UNREAD_SAID: f64 = 0.0254;
/// Most heights tried inside one stretch that is still unread, each half [`UNREAD_SAID`] from the next
/// where they reach.
const GAP_READS: f64 = 16.0;
/// Heights in a red line are read by the shop, in inches.
const MM_PER_INCH: f64 = 25.4;

/// `read` at each of `heights` (rising), and closer and closer to every height it refuses beside
/// one it doesn't, so little is left unseen. With them, the stretches over [`UNREAD_SAID`] tall
/// still unread. An error only when no height reads.
///
/// A section further up can't stand in for a refused one: a fillet is widest at the floor. The
/// first height over the floor that read was .011 in up a .079 in fillet, and the cutter went
/// .0036 in into it below that (George's comparison part 8, 2026-12-23).
#[allow(clippy::type_complexity)] // the reads and the gaps, taken apart where it is called
fn read_close<T: Send>(
    heights: &[f64],
    read: impl Fn(f64) -> std::result::Result<T, String> + Sync,
) -> std::result::Result<(Vec<(f64, T)>, Vec<(f64, f64)>), String> {
    let mut refused = None;
    let mut good: Vec<(f64, T)> = Vec::new();
    let mut gaps: Vec<(f64, f64)> = Vec::new();
    // The run of refused heights being walked: its lowest and highest, and the read under it.
    let mut run: Option<(f64, f64)> = None;
    let mut last: Option<f64> = None;
    // Halves from a height that read (`from`) towards a refused one (`to`): the last that read.
    let close = |mut from: f64, mut to: f64, more: &mut Vec<(f64, T)>| {
        while (from - to).abs() > READ_CLOSE {
            let mid = (from + to) / 2.0;
            match read(mid) {
                Ok(t) => {
                    more.push((mid, t));
                    from = mid;
                }
                Err(_) => to = mid,
            }
        }
        from
    };
    // Each height stands alone, so they are read on every core; the walk below keeps their order.
    let first = solidcraft_cam_par::try_map(heights.len(), |i| -> std::result::Result<_, String> { Ok(heights.get(i).map(|z| (*z, read(*z)))) })?;
    for (z, one) in first.into_iter().flatten() {
        match one {
            Err(e) => {
                refused.get_or_insert(e);
                run = Some(run.map_or((z, z), |(lo, _)| (lo, z)));
            }
            Ok(t) => {
                if let Some((lo, hi)) = run.take() {
                    let under = last.map_or(lo, |l| close(l, lo, &mut good));
                    gaps.push((under, close(z, hi, &mut good)));
                }
                good.push((z, t));
                last = Some(z);
            }
        }
    }
    match (run, last, refused) {
        (Some((lo, hi)), Some(l), _) => gaps.push((close(l, lo, &mut good), hi)),
        (_, None, Some(e)) => return Err(e),
        _ => {}
    }
    // Coming closer stops at the first height refused from either side: what lies between may read.
    let mut unread = Vec::new();
    for (lo, hi) in gaps {
        let steps = ((hi - lo) / (0.5 * UNREAD_SAID)).ceil().clamp(1.0, GAP_READS) as usize;
        let inside = |i: usize| lo + (hi - lo) * (i + 1) as f64 / steps as f64;
        let tried = if hi - lo > UNREAD_SAID { steps - 1 } else { 0 };
        let between = solidcraft_cam_par::try_map(tried, |i| -> std::result::Result<_, String> { Ok(read(inside(i)).ok().map(|t| (inside(i), t))) })?;
        let mut under = lo;
        for (z, t) in between.into_iter().flatten() {
            unread.push((under, z));
            under = z;
            good.push((z, t));
        }
        unread.push((under, hi));
    }
    unread.retain(|(lo, hi)| hi - lo > UNREAD_SAID);
    good.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok((good, unread))
}

/// The lowest of the picked edges' `heights`, when they are not all at one height.
fn lowest_of_several(heights: &[f64]) -> Option<f64> {
    span(heights.iter().copied()).filter(|(lo, hi)| hi - lo >= THIN_SLAB).map(|(lo, _)| lo)
}

/// The most a section may stand over a chamfer's edges (mm) and be taken as the face they bound,
/// however loose the body: .004 in.
const CHAMFER_TOUCH_MOST: f64 = 0.1;

/// How far under a chamfer's edges the part beside them is first read (mm): the face itself is no
/// section.
const JUST_UNDER: f64 = 0.02;

/// The bodies a chamfer's edges were picked on (`picked`), cut across just under each of `levels` (the
/// edges' height, how far below it the tip goes) and on down to the tip, for the way on and off to keep
/// off what stands across a slot. A body that can't be read there is said.
fn beside_edges(st: &ModelState, frame: &Frame, picked: &[String], mut levels: Vec<(f64, f64)>) -> (Vec<OwnSection>, Vec<Finding>) {
    levels.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
    levels.dedup_by(|a, deepest| (a.0 - deepest.0).abs() < THIN_SLAB);
    let mut bodies: Vec<&String> = picked.iter().collect();
    bodies.sort();
    bodies.dedup();
    let (mut beside, mut findings) = (Vec::new(), Vec::new());
    for b in bodies.into_iter().filter_map(|name| st.body(name)) {
        for &(z, deep) in &levels {
            for under in [JUST_UNDER.min(deep / 4.0), deep / 2.0, deep * 0.95] {
                match section_clear(frame, b, &[z - under]) {
                    Ok(regions) => beside.push(OwnSection { name: b.name.clone(), regions, bottom: z - under, top: z - under, over: Some(z) }),
                    Err(why) => {
                        let text = format!(
                            "{} could not be read just under the picked edges, so the way on and off was not checked against it: look at it in Simulate. {why}",
                            b.name
                        );
                        findings.push(Finding { at: [0.0, 0.0, z], kind: FindingKind::note(text, &[]) });
                    }
                }
            }
        }
    }
    findings.dedup_by(|a, b| a.kind == b.kind);
    (beside, findings)
}

/// The bodies a contour's or chamfer's edges were picked on (`picked`) where they stand over each
/// of `levels`, the heights of those edges: following a floor's whole outline can lead through the
/// part (George's comparison parts 8 and 10, 2026-12-22). A body that can't be read is a red
/// finding, never a refusal.
///
/// A contour takes every pick to one depth, so it is kept out of all that stands over the lowest
/// of them (Verify Vera, 2026-12-23: over the highest, the pass round a lower pick ran through the
/// part beside it); a chamfer (`each`) cuts each pick at its own height, kept out of what stands
/// over that one.
fn own_part(st: &ModelState, frame: &Frame, tool: &Tool, picked: &[String], levels: &[f64], each: bool) -> (Vec<OwnSection>, Vec<Finding>) {
    let (mut own, mut findings) = (Vec::new(), Vec::new());
    let mut levels = levels.to_vec();
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|z, below| *z - *below < THIN_SLAB);
    if !each {
        levels.truncate(1);
    }
    let read = |b: &ModelBody, z: f64, corner: f64| -> std::result::Result<Standing, String> {
        let (mut sections, unread) = standing_over(frame, b, z, corner)?;
        // A sloped face's box is grown by the body's tolerance, so a countersink's reaches over
        // the flat top it opens in, and a section read there is the whole top face, all round the
        // very edges a chamfer follows (George's comparison part 4, 2026-12-23: every chamfer on
        // that face was left out). What a chamfer's edges bound is no wall over them. Vera's rule
        // keeps contours as they are, and the cap has a looser body block in red as before.
        if each {
            let touch = solidcraft_cam_toolpath::fixtures::PART_TOUCH.max(section_clearance(b).min(CHAMFER_TOUCH_MOST));
            sections.retain(|s| s.top > z + touch);
        }
        let sections = sections.into_iter().map(|s| OwnSection { over: each.then_some(z), ..s }).collect();
        // Said as heights over the picked edges, which the shop can find on the part.
        Ok((sections, unread.into_iter().map(|(lo, hi)| (lo - z, hi - z)).collect()))
    };
    let ball = tool.kind == solidcraft_doc::manufacture::model::ToolKind::BallEndMill;
    let corner = if ball { tool.diameter / 2.0 } else { tool.corner_radius };
    let mut seen: Vec<&String> = Vec::new();
    for name in picked {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        let Some(b) = st.body(name) else { continue };
        match levels.iter().map(|z| read(b, *z, corner)).collect::<std::result::Result<Vec<_>, _>>() {
            Ok(read) => {
                let mut unread: Vec<(f64, f64)> = Vec::new();
                for (sections, missed) in read {
                    own.extend(sections);
                    unread.extend(missed);
                }
                findings.extend(not_read_over(name, "the picked edges", &unread));
            }
            Err(e) => findings.push(Finding {
                at: [0.0; 3],
                kind: FindingKind::PartNotKept {
                    body: name.clone(),
                    why: format!("{name} could not be read over the picked edges ({e}), so the tool was not kept out of it there"),
                },
            }),
        }
    }
    (own, findings)
}

/// What stands higher than the picks of a face, `outline` (`None`: a drawn boundary), or than its bottom, on the bodies they are
/// on: its passes run on past the outline, into a wall beside it. Read at three heights a wall crosses,
/// just over the face, over the cutter's corner and up its flutes, so that a Face low in a big part costs
/// no more than one at its top.
#[allow(clippy::too_many_arguments)]
fn stands_over_face(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    tool: &Tool,
    outline: Option<&[String]>,
    passes: &solidcraft_doc::manufacture::model::Passes,
    part_top: Option<f64>,
    stop: Stop,
) -> (Vec<OwnSection>, Vec<Finding>) {
    let (mut walls, mut unread) = (Vec::new(), Vec::new());
    let mut on: Vec<(&ModelBody, f64)> = Vec::new();
    if outline.is_none() {
        on.extend(bodies.iter().filter_map(|b| st.body(b)).map(|b| (b, f64::NEG_INFINITY)));
    }
    for reference in outline.unwrap_or_default() {
        let face = locate(st, bodies, reference, RefKind::Face).ok();
        let Some((b, index)) = face.or_else(|| locate(st, bodies, reference, RefKind::Edge).ok()) else { continue };
        let edges = b.edge_points();
        let picked = edges.iter().enumerate().filter(|(i, (faces, _))| if face.is_some() { faces.contains(&(index as u32)) } else { *i == index });
        let top = picked.flat_map(|(_, (_, pts))| pts.iter().map(|p| frame.height(*p))).fold(f64::NEG_INFINITY, f64::max);
        match on.iter_mut().find(|(had, _)| had.name == b.name) {
            Some((_, had)) => *had = had.max(top),
            None => on.push((b, top)),
        }
    }
    for (b, picked) in on {
        let clear = section_clearance(b).max(1.5 * solidcraft_cam_toolpath::fixtures::PART_TOUCH);
        let foot = picked.max(passes.bottom) + clear;
        let top = part_top.unwrap_or(f64::INFINITY).min(foot + tool.flute_length) - 2.0 * clear;
        if foot >= top {
            continue;
        }
        let mut heights = vec![foot, foot + tool.corner_radius, top];
        heights.retain(|z| z.is_finite() && *z <= top);
        heights.dedup_by(|z, below| *z - *below < clear);
        for z in heights {
            if stopped(stop) {
                return (walls, unread);
            }
            match section_kept(frame, b, &[z, z + 0.5 * clear, z + clear]) {
                Ok(regions) => walls.push(OwnSection { name: b.name.clone(), regions, bottom: z, top: z, over: None }),
                Err(why) if unread.is_empty() => {
                    let why = format!(
                        "{} could not be read over the picked face ({why}), so a wall beside it was not looked for: check it in Simulate",
                        b.name
                    );
                    unread.push(Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: b.name.clone(), why } });
                }
                Err(_) => {}
            }
        }
    }
    (walls, unread)
}

/// A 2D contour whose loops (open chain: runs) are cut on different sides, as one contour for each
/// side with that side's picks, in the order picked, and what was found on the way. Empty where its
/// own `side` serves every loop, and for any other strategy.
pub(super) fn contour_by_side(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    strategy: &Strategy,
) -> std::result::Result<(Vec<Strategy>, Vec<Finding>), String> {
    use solidcraft_math::prelude::*;
    let Strategy::Contour2d { edges, side, sides, open_chain, .. } = strategy else { return Ok(Default::default()) };
    // One whose edge is no longer picked says nothing.
    let listed: Vec<_> = sides.iter().filter(|s| edges.contains(&s.edge)).collect();
    if listed.iter().all(|s| s.side == *side) {
        return Ok(Default::default());
    }
    let loops: Vec<([f64; 3], Vec<String>)> = if *open_chain {
        // On the line, so that no side is asked for: only which picks run on into each other.
        edge_chains(st, bodies, frame, edges, Side::On, None)?.runs
    } else {
        let read = edge_loops(st, bodies, frame, edges, true)?;
        let start = |(r, _, z): &(Region2, bool, f64)| r.outer.segs.first().map_or([0.0, 0.0, *z], |s| [s.start().x, s.start().y, *z]);
        read.loops.iter().map(start).zip(read.picks).collect()
    };
    let mut of: Vec<(&String, Side)> = Vec::new();
    let mut findings = Vec::new();
    for (at, picks) in &loops {
        let mut asked = listed.iter().filter(|s| picks.contains(&s.edge)).map(|s| s.side);
        let Some(first) = asked.next() else { continue };
        if asked.any(|s| s != first) {
            let text = "Two sides are set for one outline: the first one is cut";
            findings.push(Finding { at: *at, kind: FindingKind::note(text, &[]) });
        }
        of.extend(picks.iter().map(|p| (p, first)));
    }
    let mut groups: Vec<(Side, Vec<String>)> = Vec::new();
    for edge in edges {
        let on = of.iter().find(|(p, _)| *p == edge).map_or(*side, |(_, s)| *s);
        match groups.iter_mut().find(|g| g.0 == on) {
            Some(g) => g.1.push(edge.clone()),
            None => groups.push((on, vec![edge.clone()])),
        }
    }
    if groups.iter().all(|g| g.0 == *side) {
        return Ok((Vec::new(), findings));
    }
    Ok((groups.into_iter().filter_map(|(on, picks)| strategy.contour_on(on, picks)).collect(), findings))
}

/// [`geometry`] of the contours [`contour_by_side`] gave: each side's own. One that can't be read is
/// named, and the others are still cut.
fn geometry_by_side(
    st: &ModelState,
    setup: &Setup,
    bodies: &[String],
    frame: &Frame,
    parts: &[Strategy],
    tool: &Tool,
    stop: Stop<'_>,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    let (mut g, mut used, mut findings) = (Geometry::default(), Vec::new(), Vec::new());
    let mut refused = None;
    for one in parts {
        let Strategy::Contour2d { edges, side, .. } = one else { continue };
        match geometry_of(st, setup, bodies, frame, one, tool, stop) {
            Ok((of_side, read, found)) => {
                g.top = g.top.into_iter().chain(of_side.top).reduce(f64::max);
                let body = read.first().cloned().unwrap_or_default();
                g.by_side.push(solidcraft_cam_toolpath::SideGroup { side: *side, geometry: of_side, body });
                used.extend(read);
                for f in found {
                    // What is said once for an operation is said once for all its sides.
                    let again = matches!(f.kind, FindingKind::Note { .. } | FindingKind::PartNotKept { .. });
                    if !(again && findings.iter().any(|had: &Finding| had.kind == f.kind)) {
                        findings.push(f);
                    }
                }
            }
            Err(why) => {
                let pick = edges.first().cloned().unwrap_or_default();
                let words = why.replace(&format!("`{pick}`"), "this pick");
                findings.push(Finding { at: [0.0; 3], kind: FindingKind::PickLeftOut { pick, why: words } });
                refused.get_or_insert(why);
            }
        }
    }
    if g.by_side.is_empty()
        && let Some(why) = refused
    {
        return Err(why);
    }
    Ok((g, used, findings))
}

/// [`geometry_of`] the setup's part, by the picks of `op` (its strategy as `strategy`): what the
/// check allows a cut to take. One made from other bodies has no allowance where its picks are on
/// those: a red is never softer for it.
fn asked_geometry(
    st: &ModelState,
    setup: &Setup,
    frame: &Frame,
    op: &Operation,
    strategy: &Strategy,
    tool: &Tool,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    let on_part = op.model.as_ref().map(|_| {
        let part = super::manufacture_own_model::ModelOf { bodies: setup.part_bodies.clone(), is_part: true, left_out: Vec::new() };
        super::manufacture_own_model::picked_on(st, &part, strategy)
    });
    let on_part = on_part.transpose()?;
    geometry_of(st, setup, &setup.part_bodies, frame, on_part.as_ref().map_or(strategy, |(s, _)| s), tool, Stop::NEVER)
}

/// The geometry `strategy` cuts, in `frame`, the bodies it was read from, and a red finding for
/// each pick that could not be read (George's go-through rule, 2026-12-08: that pick is left
/// out and the rest is cut, never the whole operation refused; Verify Vera on #283). Nothing
/// picked gives no geometry, and the strategy names that. An error is left only for what is
/// read as one piece (a contour's joined edges) or can't be checked at all.
fn geometry_of(
    st: &ModelState,
    setup: &Setup,
    bodies: &[String],
    frame: &Frame,
    strategy: &Strategy,
    tool: &Tool,
    stop: Stop<'_>,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    let (by_side, mut findings) = contour_by_side(st, bodies, frame, strategy)?;
    if !by_side.is_empty() {
        let (g, used, found) = geometry_by_side(st, setup, bodies, frame, &by_side, tool, stop)?;
        findings.extend(found);
        return Ok((g, used, findings));
    }
    let mut used = Vec::new();
    let mut left = Vec::new();
    // Findings about picks that were read (not left out), added after the readers.
    let mut read_notes: Vec<Finding> = Vec::new();
    let mut g = Geometry::default();
    // The readers name the pick by its stored reference; the shop reads "this pick" (the view
    // shows which).
    let said = |reference: &str, why: &str| {
        let why = why.replace(&format!("`{reference}`"), "this pick");
        match why.strip_prefix("this pick") {
            Some(rest) => format!("This pick{rest}"),
            None => why,
        }
    };
    let mut leave_out = |reference: &str, why: String| {
        let why = said(reference, &why);
        left.push(Finding { at: [0.0; 3], kind: FindingKind::PickLeftOut { pick: reference.to_string(), why } });
    };
    match strategy {
        Strategy::Face { outline, boundary, .. } => {
            if let Some(boundary) = boundary {
                let cut = super::manufacture_boundary::from_picks(st, bodies, boundary, frame, stop)
                    .ok_or("this boundary can't be faced: pick a box, a circle, a chain or a sketch")?
                    .map_err(|no| no.why)?;
                g.regions = solidcraft_cam_toolpath::remaining::nested_loops(&cut.loops);
            }
            for reference in outline.iter().filter(|_| boundary.is_none()) {
                match face_outline(st, bodies, frame, reference) {
                    Ok((regions, body)) => {
                        g.regions.extend(regions);
                        used.push(body);
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
            if !outline.is_empty() || boundary.is_some() {
                let tops: Option<Vec<f64>> = bodies.iter().map(|b| Some(highest_of(frame, st.body(b)?))).collect();
                g.part_top = tops.and_then(|t| t.into_iter().reduce(f64::max));
            }
        }
        Strategy::Pocket2d { faces, passes, .. } | Strategy::Adaptive2d { faces, passes, .. } => {
            let from_outside = matches!(strategy, Strategy::Adaptive2d { from_outside: true, .. });
            let read = floor_picks(st, bodies, frame, tool, faces, from_outside, passes);
            for (reference, why) in &read.left_out {
                leave_out(reference, why.clone());
            }
            read_notes.extend(read.unread);
            for at in read.narrower_above {
                let text = "The opening is wider below than the tool can reach from above: only what it reaches is cut";
                read_notes.push(Finding { at, kind: FindingKind::note(text, &[]) });
            }
            // With nothing picked, From outside clears the stock round the part: not what a loop
            // that could not be cleared asked for.
            let mut edges_left = read.left_out.iter().filter(|(r, _)| names_edge(st, bodies, r)).map(|(r, why)| said(r, why));
            if from_outside
                && !faces.is_empty()
                && edges_left.clone().count() == faces.len()
                && let Some(first) = edges_left.next()
            {
                return Err(first);
            }
            g.regions = read.regions;
            g.floors = read.floors;
            g.floor_heights = read.heights;
            let (floors_cut_into, cut_floors) = (read.cut_into, read.cut_floors);
            if read.stays {
                let text = "The bottom is below the floor you picked, so From outside clears the stock around the part and leaves that floor. To cut the floor, set the bottom to it";
                read_notes.push(Finding { at: [0.0; 3], kind: FindingKind::note(text, &[]) });
            }
            used.extend(read.used);
            if let Strategy::Adaptive2d { corner_to_leave: Some(r), .. } = strategy
                && *r > tool.round_end()
            {
                let around = from_outside && (g.regions.is_empty() || g.floors.contains(&FloorSides::Outline));
                g.feet = feet(st, bodies, frame, faces, &g.regions, around, passes.bottom);
            }
            if from_outside && g.floors.contains(&FloorSides::Closed) && !g.floors.contains(&FloorSides::Outline) {
                read_notes.push(Finding {
                    at: [0.0; 3],
                    kind: FindingKind::note(
                        "This floor is closed in by the part's walls, so the tool goes down into it instead of coming in from outside the stock",
                        &[],
                    ),
                });
            }
            // From outside also keeps off the whole part, not only the picks: below a picked top
            // face the part can reach further out (a look-alike of the trial part: the
            // floor under a slot across the top was cleared 0.95 mm into the part). Each part
            // body as its stack of prisms (a superset of it); the strategy keeps off the slabs
            // its levels reach.
            // A floor with open sides is run off them up to the same prisms.
            let open = g.floors.iter().any(|f| f.run_off());
            if (from_outside || open) && !faces.is_empty() {
                let instead = match open {
                    true => "so its open sides were cut as walls",
                    false => "so only the picked faces were kept off when clearing from outside",
                };
                // A body that can't be read is named red and the rest is cut (Verify Vera on
                // #539): Simulate does not re-check the part for our own cuts.
                let not_kept = |name: &str, why: String| Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: name.to_string(), why } };
                for name in bodies {
                    let Some(b) = st.body(name) else { continue };
                    if b.body.is_mesh() {
                        read_notes.push(not_kept(name, format!("{name} is a mesh, {instead}")));
                        continue;
                    }
                    match prisms(frame, b, ObstacleKind::Part) {
                        Ok(p) => g.obstacles.extend(p),
                        Err(e) => read_notes.push(not_kept(name, format!("{name}'s shape could not be read ({e}), {instead}"))),
                    }
                }
                // Nothing to say where the part stands: no floor is run off its open sides. A floor
                // cut into on purpose is said the same way, but the part was read.
                if read_notes.iter().filter(|f| matches!(f.kind, FindingKind::PartNotKept { .. })).count() > floors_cut_into {
                    for f in g.floors.iter_mut().filter(|f| f.run_off()) {
                        *f = FloorSides::Closed;
                    }
                } else {
                    read_notes.extend(open_ends_kept(st, frame, &cut_floors, &g.obstacles, passes.bottom));
                }
            }
        }
        Strategy::Contour2d { silhouette: Some(around), passes, .. } => {
            let seen = super::manufacture_silhouette::seen(st, bodies, around, frame, stop)?;
            // Faces picked on a part: what of it stands over the lowest of them is kept off, as over
            // picked edges. Whole bodies are inside their own outline at every height.
            if seen.of_faces {
                let (own, not_kept) = own_part(st, frame, tool, &seen.bodies, &seen.z[..1], false);
                g.own_part = own;
                findings.extend(not_kept);
                // Beside them the part may reach out lower down: cut where the bottom is under that, and said.
                let bottom = solidcraft_cam_toolpath::lowest_cut(passes);
                for b in seen.bodies.iter().filter(|_| bottom < seen.z[0] - THIN_SLAB).filter_map(|name| st.body(name)) {
                    match standing_between(frame, b, bottom, seen.z[0], tool.round_end()) {
                        Ok((sections, _)) => g.under_picks.extend(sections),
                        Err(e) => {
                            let name = &b.name;
                            let why = format!("{name} could not be read under the picked faces ({e}): check in Simulate that none of it is cut");
                            findings.push(Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: b.name.clone(), why } });
                        }
                    }
                }
            }
            g.top = Some(seen.z[1]);
            g.region_tops = vec![seen.z[1]; seen.regions.len()];
            g.region_chamfers = vec![0.0; seen.regions.len()];
            g.regions = seen.regions;
            used.extend(seen.bodies);
        }
        Strategy::Contour2d { edges, side, open_chain: true, passes, .. } if !edges.is_empty() => {
            let mut clock = solidcraft_cam_surface::stage_times::Clock::new("open contour's picks");
            let read = edge_chains(st, bodies, frame, edges, *side, None)?;
            clock.lap("the edges and their air side");
            // Over the part it only cuts into it where the bottom is under the edge.
            let lowest = solidcraft_cam_toolpath::lowest_cut(passes);
            let over_part = || read.over_part.iter().filter(|(at, _)| solidcraft_cam_toolpath::floor_over(at[2], lowest));
            let beside_the_part = over_part().next().is_none();
            for (at, body) in over_part() {
                let why = format!(
                    "The tool runs on the part's side of the picked edge, and the bottom is {:.4} in below that edge, so it cuts into the part",
                    (at[2] - lowest) / MM_PER_INCH
                );
                read_notes.push(Finding { at: *at, kind: FindingKind::PartNotKept { body: body.clone(), why } });
            }
            for (reference, why) in &read.left_out {
                leave_out(reference, why.clone());
            }
            if !read.chains.is_empty() {
                // The strategy checks each run-out against the whole part, at every height.
                let mut seen: Vec<&String> = Vec::new();
                for name in bodies {
                    if seen.contains(&name) {
                        continue;
                    }
                    seen.push(name);
                    let Some(b) = st.body(name) else { continue };
                    // A body that can't be read is named, the rest still cut (Verify Vera on #577).
                    let not_kept = |why: String| Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: name.to_string(), why } };
                    if b.body.is_mesh() {
                        g.part_unread = true;
                        read_notes.push(not_kept(format!("{name} is a mesh, so the open contour's run-outs were not checked against it")));
                        continue;
                    }
                    match prisms(frame, b, ObstacleKind::Part) {
                        Ok(p) => g.obstacles.extend(p),
                        Err(e) => {
                            g.part_unread = true;
                            read_notes.push(not_kept(format!(
                                "{name}'s shape could not be read ({e}), so the open contour's run-outs were not checked against it"
                            )));
                        }
                    }
                }
            }
            clock.lap("the whole part, a slab at a time");
            // Kept out of the picked bodies where they stand over the chains, as a closed contour is.
            if *side != Side::On {
                let (own, not_kept) = own_part(st, frame, tool, &read.used, &read.heights, false);
                g.own_part = own;
                g.lowest_pick = lowest_of_several(&read.heights);
                read_notes.extend(not_kept);
                // Said above already where the tool runs over the part itself.
                if beside_the_part {
                    let whole = read.closed.iter().chain(&read.closed_openings).flat_map(|r| r.loops()).flat_map(|l| &l.segs);
                    let picks: Vec<Seg2> = read.chains.iter().flat_map(|c| &c.chain).chain(whole).copied().collect();
                    g.under_picks = under_edges(st, frame, tool, strategy, &read.used, &read.heights, &picks, stop)?;
                }
            }
            clock.lap("what stands over the picks");
            clock.report();
            g.open_chains = read.chains;
            g.regions = read.closed;
            g.openings = read.closed_openings;
            g.top = read.z;
            left.extend(read.notes);
            used.extend(read.used);
        }
        Strategy::Contour2d { edges, side, .. } if *side == Side::Inside && !edges.is_empty() => {
            let found = edge_loops(st, bodies, frame, edges, true)?;
            let regions: Vec<Region2> = found.loops.iter().map(|(r, _, _)| r.clone()).collect();
            g.region_tops = found.loops.iter().map(|(_, _, z)| *z).collect();
            let z = found.top;
            findings.extend(found.findings);
            if let Some(z) = z {
                // Every part body of the setup, not only the picked edges' (Verify Vera on #541).
                // Every side a wall when the part there can't be read: the contour is still made, and
                // said (Fusion comparison parts 7 and 9, 2026-12-23: the whole operation was lost).
                g.open_sides = match open_sides(st, bodies, frame, &regions, z) {
                    Ok(sides) => sides,
                    Err(why) => {
                        let at =
                            regions.iter().flat_map(|r| r.outer.segs.first()).map(|sg| sg.start()).next().map_or([0.0, 0.0, z], |q| [q.x, q.y, z]);
                        let text =
                            format!("The part just over the picked edges could not be read, so an open side is cut as a wall: check the ends. {why}");
                        findings.push(Finding { at, kind: FindingKind::note(&text, &[]) });
                        Vec::new()
                    }
                };
                // The strategy checks each run-out against the whole part, at every height up to
                // its top (the shank and holder stand over the run-out too).
                if !g.open_sides.is_empty() {
                    let mut seen: Vec<&String> = Vec::new();
                    for name in bodies {
                        if seen.contains(&name) {
                            continue;
                        }
                        seen.push(name);
                        if let Some(b) = st.body(name) {
                            match prisms(frame, b, ObstacleKind::Part) {
                                Ok(p) => g.obstacles.extend(p),
                                Err(e) => findings.push(Finding {
                                    at: [0.0; 3],
                                    kind: FindingKind::PartNotKept {
                                        body: name.to_string(),
                                        why: format!(
                                            "{name}'s shape could not be read ({e}), so the contour's open ends were not checked against it"
                                        ),
                                    },
                                }),
                            }
                        }
                    }
                }
            }
            let (own, not_kept) = own_part(st, frame, tool, &found.used, &g.region_tops, false);
            g.own_part = own;
            g.lowest_pick = lowest_of_several(&g.region_tops);
            findings.extend(not_kept);
            let picks: Vec<Seg2> = regions.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).copied().collect();
            g.under_picks = under_edges(st, frame, tool, strategy, &found.used, &g.region_tops, &picks, stop)?;
            g.regions = regions;
            g.top = z;
            used.extend(found.used);
        }
        Strategy::Contour2d { edges, .. } | Strategy::Chamfer2d { edges, .. } => {
            // Nothing picked gives no geometry, and the strategy names that.
            if edges.is_empty() {
                return Ok((g, used, findings));
            }
            // A chamfer of only the picked edges: each run of them from its air side, at its own
            // height and past the chamfer modelled there; picks that close a loop go round it
            // below, as any loop does.
            let mut edges = edges.clone();
            let (mut chained, mut chamfers_met) = (Vec::new(), Vec::new());
            if let Strategy::Chamfer2d { open_chain: true, .. } = strategy {
                // Each pick's own level first, so one that can't be chamfered is left out alone and
                // a run never carries one edge's size on to the next.
                let mut levels: Vec<(f64, f64, Option<([f64; 3], f64)>)> = Vec::new();
                let mut group: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                for reference in std::mem::take(&mut edges) {
                    let read = locate(st, bodies, &reference, RefKind::Edge).and_then(|(b, i)| {
                        let all = b.edge_points();
                        let pts = all.get(i).map(|(_, pts)| pts.as_slice()).unwrap_or_default();
                        let (lo, hi) = span(pts.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}`: the edge has no points"))?;
                        if hi - lo > 1e-6 {
                            return Err(format!("`{reference}` is not level: a 2D chamfer follows edges at right angles to the tool axis"));
                        }
                        let z = (lo + hi) / 2.0;
                        Ok((z, chamfer_edge(st, bodies, frame, &reference, z)?))
                    });
                    let level = match read {
                        Ok((z, ChamferEdge::Flat)) => (z, 0.0, None),
                        Ok((_, ChamferEdge::Under(m))) => (m.top, m.across, Some((m.at, m.angle))),
                        Ok((_, ChamferEdge::Other)) => {
                            let why = "this pick is not on a flat face square to the tool axis or along the bottom of a modelled chamfer: pick an edge of a flat face";
                            leave_out(&reference, why.to_string());
                            continue;
                        }
                        Err(why) => {
                            leave_out(&reference, why);
                            continue;
                        }
                    };
                    let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
                    let known = levels.iter().position(|l| {
                        same(l.0, level.0) && same(l.1, level.1) && l.2.map(|m| m.1).zip(level.2.map(|m| m.1)).map_or(l.2.is_some() == level.2.is_some(), |(a, b)| same(a, b))
                    });
                    group.insert(
                        reference.clone(),
                        known.unwrap_or_else(|| {
                            levels.push(level);
                            levels.len() - 1
                        }),
                    );
                    edges.push(reference);
                }
                let of = |reference: &str| group.get(reference).copied().unwrap_or(0);
                let read = edge_chains(st, bodies, frame, &edges, Side::Outside, Some(&of))?;
                for (reference, why) in &read.left_out {
                    leave_out(reference, why.clone());
                }
                for ((z, reference), chain) in read.at.into_iter().zip(read.chains) {
                    let (top, across, met) = levels.get(of(&reference)).copied().unwrap_or((z, 0.0, None));
                    chamfers_met.extend(met);
                    g.top.get_or_insert(top);
                    g.chain_levels.push((top, across));
                    g.open_chains.push(chain);
                }
                chained = read.used;
                edges = read.closed_picks;
            }
            let mut found = edge_loops(st, bodies, frame, &edges, matches!(strategy, Strategy::Contour2d { .. }))?;
            if let Strategy::Contour2d { open_chain: false, .. } | Strategy::Chamfer2d { open_chain: false, .. } = strategy {
                findings.extend(found.whole_loop_note());
            }
            if let Strategy::Contour2d { side: Side::Outside, passes, .. } = strategy {
                findings.extend(found.joined_outlines_note(tool.diameter / 2.0 + passes.radial_stock_to_leave));
            }
            found.used.extend(chained);
            found.chamfers.extend(chamfers_met);
            if !matches!(strategy, Strategy::Contour2d { side: Side::On, .. }) {
                let tops: Vec<f64> = found.loops.iter().map(|(_, _, z)| *z).chain(g.chain_levels.iter().map(|l| l.0)).collect();
                let (own, not_kept) = own_part(st, frame, tool, &found.used, &tops, matches!(strategy, Strategy::Chamfer2d { .. }));
                g.own_part = own;
                if let Strategy::Contour2d { side: Side::Outside, passes, .. } = strategy {
                    g.own_part.extend(found.round_the_picks(passes.bottom));
                }
                g.lowest_pick = lowest_of_several(&tops);
                findings.extend(not_kept);
                let picks: Vec<Seg2> = found.loops.iter().flat_map(|(r, _, _)| r.loops()).flat_map(|l| &l.segs).copied().collect();
                g.under_picks = under_edges(st, frame, tool, strategy, &found.used, &tops, &picks, stop)?;
            }
            // A pointed tool under wear comp goes on and off beside the edge with no leads saved too.
            if let Strategy::Chamfer2d { leads, width, past_model, tip_offset, profile, .. } = strategy
                && (leads.is_some() || tool.tip_angle.is_some())
            {
                let modelled = found.modelled.iter().copied().chain(std::iter::repeat(0.0));
                let picks = found.loops.iter().map(|(_, _, z)| *z).zip(modelled).chain(g.chain_levels.iter().copied());
                let deep = |across: f64| {
                    let whole = solidcraft_doc::manufacture::model::chamfer_whole_width(*width, across, *past_model);
                    solidcraft_cam_toolpath::chamfer::tip_depth(tool, *profile, whole, *tip_offset)
                };
                let levels: Vec<(f64, f64)> = picks.filter_map(|(z, across)| Some((z, deep(across)?))).collect();
                let (beside, unread) = beside_edges(st, frame, &found.used, levels);
                g.beside = beside;
                findings.extend(unread);
            }
            // A chamfer cuts a picked hole's loop from inside (an opening: material outside
            // it); a contour follows every loop as an area, its side chosen by the operation.
            // Each loop keeps its own height: a chamfer cuts every pick at the height of the face
            // its edges are on (a modelled chamfer's top), so picks at several heights are each
            // cut at theirs (George, 2026-12-07).
            // Each loop also carries the width of the chamfer modelled on it, which the
            // operation's width is cut past (George, 2026-12-22, like Fusion).
            for ((region, hole, z), modelled) in found.loops.into_iter().zip(found.modelled.iter().copied().chain(std::iter::repeat(0.0))) {
                match strategy {
                    Strategy::Chamfer2d { .. } if hole => {
                        g.openings.push(region);
                        g.opening_tops.push(z);
                        g.opening_chamfers.push(modelled);
                    }
                    _ => {
                        g.regions.push(region);
                        g.region_tops.push(z);
                        g.region_chamfers.push(modelled);
                    }
                }
            }
            g.top = found.top.or(g.top);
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
            for reference in edges {
                match locate(st, bodies, reference, RefKind::Edge).and_then(|(b, i)| Ok((straight_edge(frame, b, i, reference)?, b.name.clone()))) {
                    Ok((seg, body)) => {
                        g.paths.push(vec![seg]);
                        used.push(body);
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
        }
        Strategy::Drill { holes, chamfer, to_stock_bottom, bottom_face, .. } => {
            // A hole chamfer's depth is the chamfer's own.
            let bottom_face = bottom_face.as_deref().filter(|_| chamfer.is_none());
            let bottom = bottom_face.and_then(|reference| match picked_face_level(st, bodies, frame, reference) {
                Ok((z, body)) => {
                    used.push(body);
                    Some(z)
                }
                Err(why) => {
                    leave_out(reference, format!("{why}: each hole is drilled to its own depth"));
                    None
                }
            });
            let point = adds_its_point(strategy, tool);
            // What a drill going on down meets is the real part, whatever the hole is picked on.
            let under = &setup.part_bodies;
            let rooms = if *to_stock_bottom || bottom.is_some() { rooms_of(st, under, frame) } else { BTreeMap::new() };
            for reference in holes {
                match drill_hole(st, bodies, frame, reference, chamfer.is_some()) {
                    Ok((mut h, diameter, body)) => {
                        if let Some(z) = bottom {
                            read_notes.extend(drilled_to(st, under, frame, &mut h, &body, &rooms, z));
                            used.extend(under.iter().cloned());
                        } else if *to_stock_bottom {
                            h.open_depth = open_to_the_bottom(st, under, frame, &h, &body, &rooms);
                            used.extend(under.iter().cloned());
                        }
                        if let Some(point) = point
                            && let Some(b) = st.body(&body)
                        {
                            h.depth += point.min(point_modelled(frame, b, &h, diameter));
                        }
                        used.push(body);
                        // Both halves of one wall named: one hole, drilled once.
                        let sizes = [diameter, h.top, h.depth];
                        if !g.holes.iter().any(|o| same_round((o.at, [o.diameter.unwrap_or(diameter), o.top, o.depth]), (h.at, sizes))) {
                            g.holes.push(h);
                        }
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
        }
        Strategy::ThreadMill { holes, .. } => {
            // The strategy reads `threads` (Sam, 2026-12-10: a picked hole said there was no
            // geometry): each picked wall or top edge, as for a drill, with its diameter.
            for reference in holes {
                match drill_hole(st, bodies, frame, reference, false) {
                    Ok((h, diameter, body)) => {
                        if !g.threads.iter().any(|o| same_round((o.at, [o.diameter, o.top, o.depth]), (h.at, [diameter, h.top, h.depth]))) {
                            g.threads.push(ThreadHole { at: h.at, top: h.top, depth: h.depth, diameter });
                        }
                        used.push(body);
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
        }
        Strategy::Bore { holes, internal, passes, break_through, .. } => {
            // The form filled the bottom in and nobody typed one: each wall is bored to its own
            // foot, so a counterbore picked with the through holes keeps its floor.
            let own = passes.height_refs.as_deref().is_some_and(|r| r.bottom.follows);
            let foot = |b: &ModelBody, face: usize| -> Option<f64> {
                own.then(|| {
                    let wall = super::manufacture_plane::whole_round_faces(b, &[face]);
                    span(wall.into_iter().flat_map(|f| face_edge_points(b, f)).map(|p| frame.height(p))).map(|(lo, _)| lo)
                })
                .flatten()
            };
            // Two picks of one wall go as deep as the lower.
            let lower = |a: Option<f64>, b: Option<f64>| a.zip(b).map(|(a, b)| a.min(b));
            // Walls on the part's outside, by the outline they are on: an open slot's.
            let mut outside: Vec<(Loop2, String, Vec<OutsidePick>)> = Vec::new();
            // How far the bottom typed for all goes past each bore's and each loop's own.
            let (mut bores_past, mut loops_past): (Vec<Option<Past>>, Vec<Option<Past>>) = Default::default();
            let located: Vec<_> = holes.iter().map(|reference| locate(st, bodies, reference, RefKind::Face)).collect();
            let typed = (!own).then_some(tool);
            let mut past_each = typed.map_or_else(Vec::new, |tool| {
                let walls: Vec<_> = located.iter().map(|l| l.as_ref().ok().copied()).collect();
                bored_into_the_part(frame, &walls, passes.bottom + passes.axial_stock_to_leave, tool)
            });
            // Past the end of each hole that is open below, so the tool's corner leaves it no tight ring.
            let past_ends = if *internal {
                let walls: Vec<_> = located.iter().map(|l| l.as_ref().ok().copied()).collect();
                let bottom = (!own).then_some(passes.bottom);
                let (past_ends, tight) = past_open_ends(st, bodies, frame, &walls, bottom, *break_through, tool);
                read_notes.extend(tight);
                past_ends
            } else {
                vec![0.0; holes.len()]
            };
            for (n, (reference, located)) in holes.iter().zip(located).enumerate() {
                let mut past = past_each.get_mut(n).and_then(Option::take);
                let found = located.and_then(|(b, i)| {
                    let past_end = past_ends.get(n).copied().unwrap_or(0.0);
                    let ends = foot(b, i).map(|z| z - past_end);
                    let bottom = ends.unwrap_or(passes.bottom) + passes.axial_stock_to_leave;
                    // A whole round hole is bored as before; inside, any other wall (a slot's
                    // side or round end, a pocket's) is bored round the loop of walls it is on.
                    match bore_hole(frame, b, i, reference, *internal, bottom) {
                        Ok(h) if h.full || !*internal => Ok((Some(BoreHole { bottom: ends, past_end, ..h }), None, ends, b.name.clone())),
                        Ok(h) if h.cone.is_some() => Err(format!("`{reference}`: the cone does not go all the way round, so it can't be bored")),
                        Ok(h) => {
                            let w = wall_loop(frame, b, i, reference)?;
                            // A hole whose wall is in free-form halves is one whole hole.
                            Ok(match round_loop(&w) {
                                Some((at, diameter)) => {
                                    (Some(BoreHole { at, diameter, full: true, bottom: ends, past_end, ..h }), None, ends, b.name.clone())
                                }
                                None => (None, Some(w), ends, b.name.clone()),
                            })
                        }
                        Err(why) if *internal => match wall_loop(frame, b, i, reference) {
                            // A round wall bowing out into the cut (a boss) is never an open
                            // slot's side: it keeps the bore's own reason.
                            Ok(Walls::Outside(..)) if !super::manufacture_plane::flat_wall(&b.body, i, frame.z) => Err(why),
                            Ok(w) => Ok((None, Some(w), ends, b.name.clone())),
                            // A round face keeps the bore's own reason (a boss to bore outside).
                            Err(other) => Err(if super::manufacture_plane::flat_wall(&b.body, i, frame.z) { other } else { why }),
                        },
                        Err(why) => Err(why),
                    }
                });
                match found {
                    Ok((h, w, ends, body)) => {
                        // Both halves of one wall named: bored once.
                        if let Some(h) = h {
                            let same =
                                |o: &&mut BoreHole| o.full == h.full && same_cone(o, &h) && same_round((o.at, [o.diameter]), (h.at, [h.diameter]));
                            // A cone is cut to its own foot whatever the bottom says.
                            let past = past.take().filter(|_| h.cone.is_none());
                            match g.bores.iter_mut().enumerate().find(|(_, o)| same(o)) {
                                Some((k, o)) => {
                                    keep_deepest(&mut bores_past, k, past);
                                    // The lower one's floor is what is under them both.
                                    if h.bottom.zip(o.bottom).is_some_and(|(new, old)| new < old) {
                                        o.floor = h.floor;
                                    }
                                    o.bottom = lower(o.bottom, h.bottom);
                                }
                                None => {
                                    keep_deepest(&mut bores_past, g.bores.len(), past);
                                    g.bores.push(h);
                                }
                            }
                        }
                        match w {
                            // Two walls of one loop bore it once.
                            Some(Walls::Closed(w)) => match g.wall_loops.iter().position(|o| same_loop(o, &w)) {
                                Some(k) => {
                                    keep_deepest(&mut loops_past, k, past);
                                    if let Some(z) = g.wall_bottoms.get_mut(k) {
                                        *z = lower(*z, ends);
                                    }
                                }
                                None => {
                                    keep_deepest(&mut loops_past, g.wall_loops.len(), past);
                                    g.wall_loops.push(w);
                                    g.wall_bottoms.push(ends);
                                }
                            },
                            Some(Walls::Outside(outline, on)) => {
                                let at = outside.iter().position(|(o, b, _)| *b == body && same_outline(o, &outline));
                                let pick = OutsidePick { reference: reference.clone(), on, foot: ends, past };
                                match at {
                                    Some(k) => outside[k].2.push(pick),
                                    None => outside.push((outline, body.clone(), vec![pick])),
                                }
                            }
                            None => {}
                        }
                        used.push(body);
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
            read_notes.extend(bores_past.into_iter().chain(loops_past).flatten().map(|p| p.said));
            // The picked walls on each outline, run by run: each run an open slot.
            for (outline, _, picks) in &outside {
                let (slots, past, unread) = open_slots(outline, picks);
                g.open_slots.extend(slots);
                read_notes.extend(past);
                for (reference, why) in unread {
                    leave_out(&reference, why);
                }
            }
        }
        Strategy::Trace { curves, sketch_curves, .. } => {
            let (paths, left) = super::manufacture_trace::sketch_paths(st, frame, sketch_curves);
            g.paths.extend(paths);
            for (reference, why) in left {
                leave_out(&reference, why);
            }
            for reference in curves {
                match locate(st, bodies, reference, RefKind::Edge).and_then(|(b, i)| Ok((level_edge(frame, b, i, reference)?, b.name.clone()))) {
                    Ok((seg, body)) => {
                        g.paths.push(vec![seg]);
                        used.push(body);
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
        }
        Strategy::Probe(p) => {
            for reference in &p.target {
                match locate(st, bodies, reference, RefKind::Face).and_then(|(b, i)| Ok((probe_target(frame, b, i, reference)?, b.name.clone()))) {
                    // Both halves of one bore named: measured once.
                    Ok((feature, body)) if g.probe_targets.iter().any(|t| same_bore(&t.feature, &feature)) => used.push(body),
                    Ok((feature, body)) => {
                        g.probe_targets.push(ProbeTarget { name: reference.clone(), feature });
                        used.push(body);
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
            // Every move of every cycle is checked against the part and the setup's fixture
            // bodies. `manufacture_probe_picks` adds the fixtures from the fixture library, and
            // reads the picks on the stock and the fixtures with what stands round those.
            // Only what stands above the lowest the tip goes: the rest is never met. A cycle off
            // the stock is checked against the stock, not the part, and planned later.
            // The same for what is further to the side than the probe comes.
            let tip = if p.from_stock {
                None
            } else {
                let bands = solidcraft_cam_toolpath::probe::tool_bands(tool).ok();
                bands.and_then(|bands| {
                    let (low, high) = solidcraft_cam_toolpath::probe::tip_box(&Solidcore, p, &g.probe_targets, &bands)?;
                    Some((low[2], probe_window(low, high, &bands)))
                })
            };
            let floor = tip.map_or(f64::NEG_INFINITY, |(floor, _)| floor);
            for (names, kind) in [(bodies, ObstacleKind::Part), (&setup.fixture_bodies, ObstacleKind::Fixture)] {
                for name in names.iter().filter(|_| p.picks.is_empty()) {
                    let Some(b) = st.body(name) else { continue };
                    if b.body.is_mesh() {
                        return Err(format!("body {name:?} is a mesh, which has no exact faces to check a probe against"));
                    }
                    // With no cycle to make, nothing moves and there is nothing to keep clear of.
                    let moves = p.from_stock || tip.is_some();
                    if moves && !(p.from_stock && kind == ObstacleKind::Part) {
                        g.obstacles.extend(prisms_above(frame, b, kind, floor, tip.map(|(_, seen)| seen), None)?);
                    }
                    used.push(b.name.clone());
                }
            }
        }
        // 3D strategies: their crate is not written yet, and generating says so.
        _ => {}
    }
    // A pick left out has no place of its own: it is shown where the operation's geometry
    // starts, else at the frame's zero.
    use solidcraft_math::prelude::*;
    let start = g
        .regions
        .first()
        .and_then(|r| r.outer.segs.first())
        .map(|s| s.start())
        .or_else(|| g.holes.first().map(|h| h.at))
        .or_else(|| g.bores.first().map(|h| h.at))
        .or_else(|| g.paths.first().and_then(|p| p.first()).map(|s| s.start()))
        .map(|p| [p.x, p.y, g.top.or_else(|| g.holes.first().map(|h| h.top)).unwrap_or(0.0)]);
    left.extend(read_notes);
    if let Some(at) = start {
        for f in &mut left {
            f.at = at;
        }
    }
    findings.extend(left);
    Ok((g, used, findings))
}

/// Whether `face` of `b` is a flat or round wall along `frame`'s tool axis.
fn is_plain_wall(frame: &Frame, b: &ModelBody, face: usize) -> bool {
    match true_shape::face_surface(&b.body, face) {
        Some(FaceSurface::Cylinder { axis, .. }) => dot(arr(axis.vec()), frame.z).abs() > 1.0 - 1e-9,
        _ => super::manufacture_plane::flat_wall(&b.body, face, frame.z),
    }
}

/// What a picked wall is on: a closed loop of walls ([`Walls::Closed`], the area inside them,
/// metal outside), or the part's outline (an open slot's side, [`Walls::Outside`]: the outline
/// and the wall's own points on it, seen from above).
enum Walls {
    Closed(Region2),
    Outside(Loop2, Vec<Vec2>),
}

/// The loop of walls `face` of `b` is on, in `frame`'s XY plane: the hole in the part's section,
/// halfway up the wall, whose outline the wall's level edges lie on (the kernel decides that
/// exactly), or the section's own outline for a wall on the part's outside.
fn wall_loop(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<Walls, String> {
    if !is_plain_wall(frame, b, face) {
        return Err(format!("`{reference}` is not a wall along the tool axis: pick the slot's walls"));
    }
    let mut free = false;
    let all = b.edge_points();
    let edges: Vec<&[Vec3]> = all
        .iter()
        .enumerate()
        .filter(|(_, (fs, _))| fs.iter().any(|f| *f as usize == face))
        .map(|(i, (_, pts))| {
            free |= true_shape::is_free_form_edge(&b.body, i);
            pts.as_slice()
        })
        .collect();
    let (lo, hi) = span(edges.iter().copied().flatten().map(|p| frame.height(*p)))
        .ok_or_else(|| format!("`{reference}`: the wall's edges could not be read"))?;
    if hi - lo <= 1e-6 {
        return Err(format!("`{reference}` has no height: pick the slot's walls"));
    }
    // The wall's level edges, seen from above, lie on its loop.
    let on: Vec<Vec2> = edges
        .iter()
        .copied()
        .filter(|pts| span(pts.iter().map(|p| frame.height(*p))).is_some_and(|(a, z)| z - a <= 1e-6))
        .flatten()
        .map(|p| {
            let q = frame.point_in(arr(*p));
            Vec2::new(q[0], q[1])
        })
        .collect();
    if on.is_empty() {
        return Err(format!("`{reference}`: the wall's top and bottom edges could not be read"));
    }
    // Read at the wall's middle; where another face of the part lies at that very height (a step
    // half way down the slot) the kernel refuses it, so at a quarter and three quarters then.
    let at = |share: f64| lo + (hi - lo) * share;
    let section = section_clear(frame, b, &[at(0.5), at(0.25), at(0.75)]).map_err(|e| format!("`{reference}`: {e}"))?;
    let tol = if free { resolve::TRUE_SHAPE } else { resolve::ON_PLANE };
    for region in &section {
        if edge_on_loop(&Region2 { outer: region.outer.clone(), holes: Vec::new() }, &on, tol) {
            return Ok(Walls::Outside(region.outer.clone(), on));
        }
        for lp in &region.holes {
            let Some(segs) = lp.segs.iter().rev().map(seg_reversed).collect::<Option<Vec<Seg2>>>() else { continue };
            let inside = Region2 { outer: Loop2 { segs }, holes: Vec::new() };
            if edge_on_loop(&inside, &on, tol) {
                return Ok(Walls::Closed(inside));
            }
        }
    }
    Err(format!("`{reference}`: no closed loop of walls runs through it"))
}

/// The centre and diameter of the whole round hole the loop `w` of walls is: arcs about one
/// centre, of one radius, all the way round. `None` for any other loop.
fn round_loop(w: &Walls) -> Option<(Vec2, f64)> {
    use solidcraft_math::prelude::*;
    let Walls::Closed(w) = w else { return None };
    let Some(Seg2::Arc { center, radius, .. }) = w.outer.segs.first().copied() else { return None };
    let mut turn = 0.0;
    for s in &w.outer.segs {
        match *s {
            Seg2::Arc { center: c, radius: r, sweep, .. } if c.dist(center) <= resolve::ON_PLANE && (r - radius).abs() <= resolve::ON_PLANE => {
                turn += sweep;
            }
            _ => return None,
        }
    }
    let whole = w.holes.is_empty() && (f64::abs(turn) - std::f64::consts::TAU).abs() < 1e-6;
    whole.then_some((center, 2.0 * radius))
}

/// Whether two wall loops are the same loop (the same sides, from wherever each starts).
fn same_loop(a: &Region2, b: &Region2) -> bool {
    use solidcraft_math::prelude::*;
    a.outer.segs.len() == b.outer.segs.len()
        && a.outer.segs.iter().all(|s| b.outer.segs.iter().any(|t| s.start().dist(t.start()) <= 1e-9 && s.end().dist(t.end()) <= 1e-9))
}

/// Whether two outlines are the same loop (the same sides, from wherever each starts).
fn same_outline(a: &Loop2, b: &Loop2) -> bool {
    same_loop(&Region2 { outer: a.clone(), holes: Vec::new() }, &Region2 { outer: b.clone(), holes: Vec::new() })
}

/// A picked wall on the part's outside.
struct OutsidePick {
    reference: String,
    /// Its points on the outline.
    on: Vec<Vec2>,
    /// Where it ends, when each wall is bored to its own foot.
    foot: Option<f64>,
    past: Option<Past>,
}

/// A wall the typed bottom takes past its own foot, into the part ([`bored_into_the_part`]).
#[derive(Clone)]
struct Past {
    deeper: f64,
    said: Finding,
}

/// The one that goes deeper past its own foot.
fn deeper_past(a: Past, b: Past) -> Past {
    if b.deeper > a.deeper { b } else { a }
}

/// Keeps `past` for the `k`th bore or loop where it is the deepest of its walls': they can end at
/// two levels, and either can be picked first.
fn keep_deepest(all: &mut Vec<Option<Past>>, k: usize, past: Option<Past>) {
    if all.len() <= k {
        all.resize_with(k + 1, || None);
    }
    all[k] = all[k].take().into_iter().chain(past).reduce(deeper_past);
}

/// The least area (mm²) a run of picked outside walls and its mouth close round for the run to
/// be an open slot.
const NOTCH_AREA: f64 = 1e-6;

/// The open slots the picked walls make on the part's `outline`: each run of the outline's sides
/// that picked walls cover (both ends of a side on one pick's points), its mouth from the run's
/// last end back to its first, the way out square to the mouth away from the slot. A pick on no
/// run, or walls all the way round the outline (no mouth), is left out with why; so is a
/// run that is no notch into the metal (a boss's sides: "bore it outside"). Beside the slots, what
/// to say of each that the typed bottom takes into the part.
fn open_slots(outline: &Loop2, picks: &[OutsidePick]) -> (Vec<solidcraft_cam_toolpath::bore::OpenSlot>, Vec<Finding>, Vec<(String, String)>) {
    use solidcraft_math::prelude::*;
    let near = |p: Vec2, on: &[Vec2]| on.iter().any(|q| q.dist(p) <= 1e-6);
    let segs = &outline.segs;
    let n = segs.len();
    let by: Vec<Option<usize>> = segs.iter().map(|sg| picks.iter().position(|p| near(sg.start(), &p.on) && near(sg.end(), &p.on))).collect();
    let mut unread: Vec<(String, String)> = Vec::new();
    for (k, OutsidePick { reference, .. }) in picks.iter().enumerate() {
        if !by.contains(&Some(k)) {
            unread.push((reference.clone(), format!("`{reference}`: its sides on the part's outline could not be read")));
        }
    }
    if n == 0 || by.iter().all(|b| b.is_some()) {
        for OutsidePick { reference, .. } in picks {
            if !unread.iter().any(|(r, _)| r == reference) {
                unread.push((
                    reference.clone(),
                    format!("`{reference}`: these walls go all the way round the part's outside: there is no slot to bore"),
                ));
            }
        }
        return (Vec::new(), Vec::new(), unread);
    }
    // Runs, starting after a side no pick covers.
    let Some(gap) = by.iter().position(|b| b.is_none()) else { return (Vec::new(), Vec::new(), unread) };
    // Which way the outline runs: metal on its left when counter-clockwise.
    let turn = if outline.signed_area() >= 0.0 { 1.0 } else { -1.0 };
    let (mut slots, mut said) = (Vec::new(), Vec::new());
    let mut run: Vec<Seg2> = Vec::new();
    let mut whose: Vec<usize> = Vec::new();
    for k in 1..=n {
        let i = (gap + k) % n;
        if let Some(p) = by[i] {
            run.push(segs[i]);
            if !whose.contains(&p) {
                whose.push(p);
            }
            continue;
        }
        if let (Some(first), Some(last)) = (run.first(), run.last()) {
            let (s0, e) = (first.start(), last.end());
            // A slot is a notch into the metal: its walls and the mouth across them close round
            // air, against the outline's own turn. A lone outer wall (no area) or a run bowing
            // out (a boss's sides) is not a slot (Iggy 2026-12-16: refuse it as a boss).
            let mouth = Seg2::Line { a: e, b: s0 };
            let notch = (run.iter().map(Seg2::area_term).sum::<f64>() + mouth.area_term()) * turn;
            let m = s0 - e;
            // Metal on the run's left: the slot is on its right, the way out on the mouth's left.
            match Vec2::new(-m.y, m.x).normalized().map(|out| out * turn) {
                Some(out) if notch < -NOTCH_AREA => {
                    // As deep as the deepest of its picked walls.
                    let bottom = whose.iter().filter_map(|p| picks.get(*p)?.foot).reduce(f64::min);
                    slots.push(solidcraft_cam_toolpath::bore::OpenSlot { walls: std::mem::take(&mut run), out, beyond: 0.0, bottom });
                    // One line a slot, for the wall of it that goes deepest past its foot.
                    let past = whose.iter().filter_map(|p| picks.get(*p)?.past.clone()).reduce(deeper_past);
                    said.extend(past.map(|p| p.said));
                }
                _ => {
                    for p in &whose {
                        if let Some(OutsidePick { reference, .. }) = picks.get(*p) {
                            unread.push((reference.clone(), format!("`{reference}` is a boss: bore it outside")));
                        }
                    }
                }
            }
        }
        run.clear();
        whose.clear();
    }
    (slots, said, unread)
}

/// How far under a hole's foot its floor is looked for (mm).
const UNDER_FLOOR: f64 = 0.01;

/// A round wall to bore: a hole's (`internal`) or a boss's, along the tool axis, or a cone round
/// a hole (a countersink, a chamfered edge). Its centre and
/// diameter in `frame`, whether it is a whole cylinder (a closed edge round it), and nothing yet
/// of what is there before it ([`bore_starts`] fills that from the program). `bottom`: how deep it
/// is bored (absolute Z).
fn bore_hole(frame: &Frame, b: &ModelBody, face: usize, reference: &str, internal: bool, bottom: f64) -> std::result::Result<BoreHole, String> {
    let (h, diameter, cone) = match cone_of(frame, b, face, reference)? {
        Some((at, cone)) => {
            (Hole { at, top: cone.top, depth: cone.top - cone.bottom, diameter: Some(cone.top_diameter), open_depth: 0.0, standing: None }, cone.top_diameter, Some(cone))
        }
        None => {
            let (h, diameter) = hole(frame, b, face, reference)?;
            (h, diameter, None)
        }
    };
    let (is_hole, full) = round_wall(frame, b, &BodyQuery::of(&b.body), face, reference, h.at)?;
    if is_hole != internal {
        return Err(if is_hole { format!("`{reference}` is a hole: bore it inside") } else { format!("`{reference}` is a boss: bore it outside") });
    }
    if cone.is_some() && !internal {
        return Err(format!("`{reference}` is a cone round a boss: only a cone in a hole is bored"));
    }
    // Part metal on the axis just under the wall's foot is the hole's floor; so is the metal a bore
    // that stops short of the foot leaves under it (a .005 in skin holds the core on a through
    // hole), until [`bore_starts`] finds something before it that cut up into it.
    let foot = h.top - h.depth;
    let under = frame.point_out([h.at.x, h.at.y, foot - UNDER_FLOOR]);
    let floor = internal
        && (bottom > foot + UNDER_FLOOR
            || (matches!(b.body.classify_point(Vec3 { x: under[0], y: under[1], z: under[2] }), Ok(solidcraft_kernel::PointClass::Inside))
                // Where it can't be told, nothing is known to hold the core.
                && (!stated_loosely(b) || seen_in_metal(b, frame, &[Vec3::from(under)]) == [Some(true)])));
    Ok(BoreHole { at: h.at, diameter, start_diameter: None, start_bottom: None, start_top: None, floor, full, cone, bottom: None, past_end: 0.0 })
}

/// How far a bore may go past its wall's foot without a word (mm, about .002 in): a typed depth is
/// rounded, and points nearer the foot than [`OFF_THE_WALL`] are not read.
const PAST_FOOT: f64 = 0.06;

/// Points of a wall's edges this near its foot (mm) are on its lowest edge.
const LEVEL_FOOT: f64 = 1e-3;

/// How far off what it stands beside a point is read by [`bored_into_the_part`] (mm).
const OFF_THE_WALL: f64 = 0.05;

/// What to say of each of `walls` (a body and a face of it) bored down to `bottom` (absolute Z, the
/// axial stock on it), one typed for every pick, where that is under the wall's own foot and into
/// the part's metal: a counterbore picked with deeper holes loses its floor. `None` where the wall
/// ends in air down to there, so running past a through hole's foot says nothing, and where the
/// part can't be read there (the part check still looks).
///
/// Read exactly against the body beside the wall's lowest points: just under the foot, from just
/// off the wall on in to the end of the tool's corner, then straight down from there, each only
/// where the tool goes. A floor's fillet the tool's own corner fits is not cut into. All the walls
/// of a body are read together: the kernel makes its search structures once for a call, far more
/// work than a point (200 holes a call each took seconds).
fn bored_into_the_part(frame: &Frame, walls: &[Option<(&ModelBody, usize)>], bottom: f64, tool: &Tool) -> Vec<Option<Past>> {
    let mut all: Vec<Option<Past>> = walls.iter().map(|_| None).collect();
    let mut bodies: Vec<&ModelBody> = Vec::new();
    for (b, _) in walls.iter().flatten() {
        if !bodies.iter().any(|o| std::ptr::eq(*o, *b)) {
            bodies.push(b);
        }
    }
    for b in bodies {
        let mut digs: Vec<(usize, UnderWall)> = Vec::new();
        let (edges, pieces) = (b.edge_points(), b.face_pieces());
        let lowest = lowest_of(frame, b);
        for (n, wall) in walls.iter().enumerate() {
            let Some((_, face)) = wall.filter(|(o, _)| std::ptr::eq(*o, b)) else { continue };
            let points = wall_points(&edges, &pieces, face);
            digs.extend(under_wall(frame, b, face, &points, bottom, lowest, tool).map(|u| (n, u)));
        }
        meets(frame, b, &mut digs);
        for (n, u) in digs.into_iter().filter(|(_, u)| u.into) {
            let text = "Goes {} deeper than this pick's own bottom, into the part: the Bottom typed is for every pick. Clear the Bottom box and each stops at its own.";
            all[n] = Some(Past { deeper: u.deeper, said: Finding { at: u.foot, kind: FindingKind::note(text, &[u.deeper]) } });
        }
    }
    all
}

/// Marks which of `digs` (each with its wall's place in the picks) run into the metal of `b`, and
/// which could not be read.
fn meets(frame: &Frame, b: &ModelBody, digs: &mut [(usize, UnderWall)]) {
    use solidcraft_kernel::PointClass;
    // Beside a corner a file states loosely the kernel can tell a point on the wrong side, all along
    // a line through it. On such a body every place is looked at another way too, and where the two
    // don't agree it is not known.
    let loose = stated_loosely(b);
    // One point a wall finds nearly every floor; the rest are asked only where it didn't.
    for (from, to) in [(0, 1), (1, usize::MAX)] {
        let asked: Vec<(usize, usize)> = digs
            .iter()
            .enumerate()
            .filter(|(_, (_, u))| !u.into || u.doubted)
            .flat_map(|(d, (_, u))| (from..to.min(u.starts.len())).map(move |k| (d, k)))
            .collect();
        let points: Vec<Vec3> = asked.iter().map(|(d, k)| Vec3::from(digs[*d].1.starts[*k].at)).collect();
        let told = classes_of(b, &points);
        let in_metal: Vec<usize> = (0..told.len()).filter(|i| loose && told[*i] == Some(PointClass::Inside)).collect();
        let seen = seen_in_metal(b, frame, &in_metal.iter().map(|i| points[*i]).collect::<Vec<_>>());
        let seen_as_air: Vec<usize> = in_metal.into_iter().zip(seen).filter_map(|(i, metal)| (metal == Some(false)).then_some(i)).collect();
        for (i, ((d, k), class)) in asked.into_iter().zip(told).enumerate() {
            let u = &mut digs[d].1;
            if class == Some(PointClass::Inside) {
                // Metal for sure at one place settles it, whatever is doubted at another.
                u.doubted = seen_as_air.contains(&i) && (u.doubted || !u.into);
                u.into = true;
            }
            u.starts[k].air = class == Some(PointClass::Outside);
            u.unread |= !u.into && !u.starts[k].air;
        }
    }
    if loose {
        let asked: Vec<(usize, Vec3)> = digs
            .iter()
            .enumerate()
            .filter(|(_, (_, u))| !u.into && !u.unread)
            .flat_map(|(d, (_, u))| u.starts.iter().filter(|p| p.air).map(move |p| (d, Vec3::from(p.at))))
            .collect();
        let points: Vec<Vec3> = asked.iter().map(|(_, p)| *p).collect();
        for ((d, _), metal) in asked.into_iter().zip(seen_in_metal(b, frame, &points)) {
            digs[d].1.doubted |= metal != Some(false);
        }
    }
    // Air just under the foot: what the tool comes to further down.
    let down = Vec3::from([0, 1, 2].map(|i| -frame.z[i]));
    let asked: Vec<(usize, f64, Vec3)> = digs
        .iter()
        .enumerate()
        .filter(|(_, (_, u))| !u.into)
        .flat_map(|(d, (_, u))| u.starts.iter().filter(|p| p.air && p.deepest).map(move |p| (d, p.reach, Vec3::from(p.at))))
        .collect();
    let rays: Vec<(Vec3, Vec3)> = asked.iter().map(|(_, _, from)| (*from, down)).collect();
    // The kernel reads the whole body for a call, one with no rays too.
    let hits = if rays.is_empty() { Vec::new() } else { b.body.fire_rays(&rays) };
    for ((d, reach, _), hit) in asked.into_iter().zip(hits) {
        let u = &mut digs[d].1;
        u.unread |= hit.is_err();
        u.into |= matches!(hit, Ok(Some(hit)) if hit.depth + OFF_THE_WALL < reach);
    }
}

/// The least reach (mm) a hole's end is read to be open below: a break through of less is asked as
/// this much, so a floor right under the wall is met.
const LEAST_REACH: f64 = 0.2;

/// Less of a hole than this left tight at its end (mm) is not worth a word.
const TIGHT: f64 = 1e-3;

/// How far (mm) past its own foot each of `walls` (a body and a face of it) is bored, 0 for one that
/// is not open below for that far (a blind hole, a counterbore, one that ends on another of the
/// part's `bodies`), and what to say where the tool's corner radius leaves the end of an open one
/// tight. `typed`: the `break_through` asked for, else [`Tool::bore_break_through`]. `bottom`: one
/// typed for every pick, which is kept to: nothing goes past, and only the line is made.
fn past_open_ends(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    walls: &[Option<(&ModelBody, usize)>],
    bottom: Option<f64>,
    typed: Option<f64>,
    tool: &Tool,
) -> (Vec<f64>, Vec<Finding>) {
    use solidcraft_doc::manufacture::model::ToolKind;
    let past = typed.unwrap_or_else(|| tool.bore_break_through());
    let round = tool.round_end().clamp(0.0, 0.5 * tool.diameter.max(0.0));
    let mut ends = vec![0.0; walls.len()];
    let mut owners: Vec<&ModelBody> = Vec::new();
    for (b, _) in walls.iter().flatten() {
        if !owners.iter().any(|o| std::ptr::eq(*o, *b)) {
            owners.push(b);
        }
    }
    let mut tight: Vec<(f64, [f64; 3])> = Vec::new();
    let mut blocked: Vec<usize> = Vec::new();
    let mut unsure: Vec<[f64; 3]> = Vec::new();
    for b in owners {
        let (edges, pieces) = (b.edge_points(), b.face_pieces());
        let lowest = lowest_of(frame, b);
        let (mut at_the_end, mut higher): (Vec<(usize, UnderWall)>, Vec<(usize, UnderWall)>) = Default::default();
        for (n, wall) in walls.iter().enumerate() {
            let Some((_, face)) = wall.filter(|(o, _)| std::ptr::eq(*o, b)) else { continue };
            let points = wall_points(&edges, &pieces, face);
            let Some((foot, _)) = span(points.iter().map(|p| frame.height(Vec3::from(*p)))) else { continue };
            // A bottom typed well short of the hole's end was not meant to go through it, and one
            // the whole corner past it leaves nothing.
            let reach = match bottom {
                Some(z) if foot - z < -PAST_FOOT || foot - z >= round - TIGHT => continue,
                Some(_) => round,
                None => past.max(round),
            };
            // Every place under it is asked, also where the wall ends as low as its body.
            let Some(u) = under_wall(frame, b, face, &points, foot - reach.max(LEAST_REACH), f64::NEG_INFINITY, tool) else { continue };
            if foot - lowest <= OFF_THE_WALL { at_the_end.push((n, u)) } else { higher.push((n, u)) }
        }
        if !higher.is_empty() {
            meets(frame, b, &mut higher);
        }
        let mut digs = at_the_end;
        digs.append(&mut higher);
        // The part's other bodies: one right under the hole is its floor.
        for other in bodies.iter().filter_map(|name| st.body(name)).filter(|o| !std::ptr::eq(*o, b) && !o.body.is_mesh()) {
            let (low, high) = (lowest_of(frame, other), highest_of(frame, other));
            if digs.iter().any(|(_, u)| !u.into && low < u.foot[2] && high > u.foot[2] - u.deeper) {
                meets(frame, other, &mut digs);
            }
        }
        for (n, u) in digs {
            // What can't be read may be metal: such a hole stops at its own end.
            if u.doubted && bottom.is_none() {
                unsure.push(u.foot);
                continue;
            }
            if u.into || u.unread || u.doubted {
                blocked.push(n);
                continue;
            }
            let goes = bottom.map_or(past, |z| u.foot[2] - z);
            if bottom.is_none() {
                ends[n] = past;
            }
            if round - goes > TIGHT {
                tight.push((goes.max(0.0), [u.foot[0], u.foot[1], u.foot[2]]));
            }
        }
    }
    // Asked to go so far, and open below for only some of it: said, for the number isn't kept to.
    let mut said = Vec::new();
    if let Some(past) = typed.filter(|past| bottom.is_none() && *past > LEAST_REACH && !blocked.is_empty()) {
        let only: Vec<_> = (0..walls.len()).map(|n| walls[n].filter(|_| blocked.contains(&n))).collect();
        let flat = Tool { corner_radius: 0.0, kind: ToolKind::FlatEndMill, ..tool.clone() };
        let (open, _) = past_open_ends(st, bodies, frame, &only, None, Some(LEAST_REACH), &flat);
        if let Some(at) = open.iter().position(|z| *z > 0.0).and_then(|n| walls[n]).and_then(|(b, face)| {
            let points = wall_points(&b.edge_points(), &b.face_pieces(), face);
            points.into_iter().map(|p| frame.point_in(p)).min_by(|p, q| p[2].total_cmp(&q[2]))
        }) {
            let text = "The part is closer than {} under a picked hole's end, so the Break through is not used there: it is bored to its own end.";
            said.push(Finding { at, kind: FindingKind::note(text, &[past]) });
        }
    }
    if let Some(at) = unsure.first() {
        let holes = if unsure.len() == 1 { "a picked hole is".to_string() } else { format!("{} picked holes are", unsure.len()) };
        let text = format!("It can't be told if there is metal under the end, so {holes} bored to that end only. Type a Bottom if it goes through.");
        said.push(Finding { at: *at, kind: FindingKind::note(&text, &[]) });
    }
    said.extend(tight.iter().copied().reduce(|a, b| if b.0 < a.0 { b } else { a }).map(|(goes, at)| {
        let many = match tight.len() {
            1 => "The last {} of a through hole stays tight".to_string(),
            n => format!("The last {{}} of {n} through holes stays tight"),
        };
        let fix =
            if bottom.is_some() { "Clear the Bottom box and it goes through by itself" } else { "A Break through of {} or more cuts it to size" };
        let text = format!("{many}: the tool's corner radius ends inside it. {fix}.");
        let lengths = [round - goes, round];
        Finding { at, kind: FindingKind::note(text, &lengths[..if bottom.is_some() { 1 } else { 2 }]) }
    }));
    (ends, said)
}

/// The points of the edges of wall `face` and of the other faces it is drawn in.
fn wall_points(edges: &[(Vec<u32>, Vec<Vec3>)], pieces: &[Vec<usize>], face: usize) -> Vec<[f64; 3]> {
    let round = pieces.get(face).into_iter().flatten().copied().filter(|p| *p != face);
    let faces: Vec<usize> = std::iter::once(face).chain(round).collect();
    let of_wall = |fs: &[u32]| fs.iter().any(|f| faces.contains(&(*f as usize)));
    edges.iter().filter(|(fs, _)| of_wall(fs)).flat_map(|(_, pts)| pts.iter().map(|p| arr(*p))).collect()
}

/// A wall whose foot the typed bottom is under, and where to look for the part there.
struct UnderWall {
    deeper: f64,
    /// A point of its foot, in the operation's frame.
    foot: [f64; 3],
    starts: Vec<UnderFoot>,
    /// Whether the part was met.
    into: bool,
    /// Whether a place under it could not be read, so metal there can't be ruled out.
    unread: bool,
    /// Whether two ways of telling metal from air there don't agree ([`seen_in_metal`]).
    doubted: bool,
}

/// A point just under a wall's foot (model space).
struct UnderFoot {
    at: [f64; 3],
    /// How far down from it the tool goes there.
    reach: f64,
    /// Where the tool's corner ends, so it goes the deepest.
    deepest: bool,
    /// Whether it is outside the part.
    air: bool,
}

/// Where to look under wall `face` of `b`, whose edges have `points`, bored to `bottom`: four places
/// round its foot. `None` for a wall `bottom` doesn't go past, one that ends at the body's `lowest`
/// (most through holes) and a face that is no round or flat wall.
fn under_wall(frame: &Frame, b: &ModelBody, face: usize, points: &[[f64; 3]], bottom: f64, lowest: f64, tool: &Tool) -> Option<UnderWall> {
    let height = |p: &[f64; 3]| frame.height(Vec3::from(*p));
    let (foot, _) = span(points.iter().map(height))?;
    let deeper = foot - bottom;
    if !(deeper.is_finite() && deeper > PAST_FOOT) || foot - lowest <= OFF_THE_WALL {
        return None;
    }
    let low: Vec<[f64; 3]> = points.iter().filter(|p| height(p) < foot + LEVEL_FOOT).copied().collect();
    let first = *low.first()?;
    // Four places spread along it, each with the way off the wall into the air. A round wall's edge
    // has points all round, a flat one's only its ends, which stand on the walls beside it.
    let places: Vec<([f64; 3], [f64; 3])> = match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Plane { normal, .. } => {
            let apart = |p: &[f64; 3]| len(sub(*p, first));
            let end = low.iter().copied().max_by(|p, q| apart(p).total_cmp(&apart(q)))?;
            [0.125, 0.375, 0.625, 0.875].map(|t| ([0, 1, 2].map(|i| first[i] + t * (end[i] - first[i])), arr(normal.vec()))).to_vec()
        }
        FaceSurface::Cylinder { origin, axis, .. } => {
            let (origin, axis) = (arr(origin), arr(axis.vec()));
            let out = |p: [f64; 3]| {
                let r = sub(p, origin);
                let along = dot(r, axis);
                let r = [0, 1, 2].map(|i| r[i] - along * axis[i]);
                [0, 1, 2].map(|i| r[i] / len(r))
            };
            // Into a hole, away from a boss: a cylinder's own normal is away from its axis. A free-form
            // wall's isn't, and reading one at a point copies the body, so only that wall asks for it.
            let read = || {
                let on = points.iter().find_map(|p| Some((*p, arr(b.body.face_normal_at(face, Vec3::from(*p)).ok()??))))?;
                Some(dot(on.1, out(on.0)) > 0.0)
            };
            let own = solidcraft_kernel::face_surface(&b.body, face).and_then(|_| b.body.face_sense(face));
            let turn = if own.or_else(read)? { 1.0 } else { -1.0 };
            (0..4).filter_map(|k| low.get(k * low.len() / 4)).map(|p| (*p, out(*p).map(|x| turn * x))).collect()
        }
        _ => return None,
    };
    let corner = tool.corner_radius.clamp(0.0, 0.5 * tool.diameter.max(0.0));
    // How far in from the wall, and how high over its bottom the tool still is there: where it goes
    // deepest first.
    let mut beside = [1.0, 0.5, 0.25, 0.0].map(|part| (part * corner).max(OFF_THE_WALL)).to_vec();
    beside.dedup();
    let up = |x: f64| corner - (corner * corner - (corner - x).max(0.0).powi(2)).max(0.0).sqrt();
    let starts = beside.iter().enumerate().flat_map(|(k, x)| {
        let reach = deeper - up(*x) - OFF_THE_WALL;
        places.iter().filter(move |_| reach > 0.0).map(move |(p, n)| UnderFoot {
            at: [0, 1, 2].map(|i| p[i] + n[i] * x - frame.z[i] * OFF_THE_WALL),
            reach,
            deepest: k == 0,
            air: false,
        })
    });
    let at = frame.point_in(first);
    Some(UnderWall { deeper, foot: [at[0], at[1], foot], starts: starts.collect(), into: false, unread: false, doubted: false })
}

/// Where each of `points` lies against `b`, read together. One that can't be read fails the call,
/// so each is asked on its own then: `None` for that one.
fn classes_of(b: &ModelBody, points: &[Vec3]) -> Vec<Option<solidcraft_kernel::PointClass>> {
    match b.body.classify_points(points) {
        Ok(all) => all.into_iter().map(Some).collect(),
        Err(_) => points.iter().map(|p| b.body.classify_point(*p).ok()).collect(),
    }
}

/// A corner or an edge stated looser than this (mm) can turn a point's side ([`seen_in_metal`]): a
/// fifth of the way off a wall a point under its foot is asked at ([`OFF_THE_WALL`]).
const LOOSELY: f64 = 0.01;

/// Whether `b` has a corner or an edge stated looser than [`LOOSELY`].
fn stated_loosely(b: &ModelBody) -> bool {
    let loose = |t: Option<f64>| t.is_some_and(|t| t > LOOSELY);
    (0..b.body.vertex_count()).any(|v| loose(b.body.vertex_tolerance(v))) || (0..b.body.edge_count()).any(|e| loose(b.body.edge_tolerance(e)))
}

/// Whether each of `points` is in the metal of `b`, told by the faces seen from it down three ways,
/// askew to the axes and to each other: from in the metal a face is seen from behind, from the air
/// from in front, or none is. `None` where they don't all say the same, or a way ends right at a
/// corner or an edge. The kernel tells it by one line along an axis, which a loosely stated corner on
/// that line leads astray.
fn seen_in_metal(b: &ModelBody, frame: &Frame, points: &[Vec3]) -> Vec<Option<bool>> {
    const WAYS: [[f64; 3]; 3] = [[0.31, 0.17, -1.0], [-0.23, 0.37, -1.0], [-0.11, -0.41, -1.0]];
    let ways = WAYS.map(|[a, c, d]| Vec3::from([0, 1, 2].map(|i| a * frame.x[i] + c * frame.y[i] + d * frame.z[i])));
    let rays: Vec<(Vec3, Vec3)> = points.iter().flat_map(|p| ways.map(|way| (*p, way))).collect();
    if rays.is_empty() {
        return Vec::new();
    }
    let behind = |hit: &solidcraft_kernel::Result<Option<solidcraft_kernel::RayPick>>, way: Vec3| match hit {
        Ok(None) => Some(false),
        Ok(Some(h)) if h.edge.is_none() && h.vertex.is_none() => Some(dot(arr(h.normal), arr(way)) > 0.0),
        _ => None,
    };
    b.body
        .fire_rays(&rays)
        .chunks(ways.len())
        .map(|hits| {
            let mut said = hits.iter().zip(ways).map(|(hit, way)| behind(hit, way));
            let first = said.next().flatten();
            first.filter(|_| said.all(|s| s == first))
        })
        .collect()
}

/// Whether the round wall `face` about `at` is a hole's (its metal outside it), and whether it
/// goes all the way round.
fn round_wall(frame: &Frame, b: &ModelBody, q: &BodyQuery<'_>, face: usize, reference: &str, at: Vec2) -> std::result::Result<(bool, bool), String> {
    // The wall's edges, each read off its own exact curve (never points sampled along it).
    let edges: Vec<Vec<[f64; 3]>> = b
        .edge_points()
        .iter()
        .enumerate()
        .filter(|(_, (fs, _))| fs.iter().any(|f| *f as usize == face))
        .map(|(i, _)| exact_points(b, i, 4).ok_or_else(|| format!("`{reference}`: the wall's edges could not be read")))
        .collect::<std::result::Result<_, _>>()?;
    // Which side the material is on: the face's normal points out of it, away from the axis on
    // a boss, towards it in a hole.
    let on =
        edges.first().and_then(|pts| pts.get(pts.len() / 2)).copied().ok_or_else(|| format!("`{reference}`: the wall's edges could not be read"))?;
    let normal = out_of_metal(b, q, face, Vec3::from(on))
        .ok_or_else(|| format!("`{reference}`: which side of the wall is metal could not be read"))?;
    let p = frame.point_in(on);
    let out = [p[0] - at.x, p[1] - at.y];
    let n = frame.point_in(add(frame.origin, arr(normal)));
    // A whole cylinder has a closed edge going all the way round: its exact curve starts and
    // ends at one point and goes somewhere between. A half hole or a slot end has none.
    let full = edges.iter().any(|pts| match (pts.first(), pts.last()) {
        (Some(a), Some(e)) => len(sub(*a, *e)) <= solidcraft_cam_toolpath::resolve::ON_PLANE && pts.iter().any(|q| len(sub(*q, *a)) > 1e-6),
        _ => false,
    }) || pieces_go_round(frame, b, face, at);
    Ok((n[0] * out[0] + n[1] * out[1] < 0.0, full))
}

/// Where a round wall's metal is, as a Bore or a Thread Mill has to know: it goes inside a hole and
/// round a boss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallSide {
    Hole,
    Boss,
}

/// Whether the metal is outside each of the round faces `faces` of `b` (a hole's wall, a cone in a
/// hole) rather than inside it (a boss's, an outside corner's round), read off its exact surface.
/// `None` where it is not round or can't be read.
#[must_use]
pub fn rounds_inside(b: &ModelBody, faces: &[usize]) -> Vec<Option<bool>> {
    if faces.is_empty() {
        return Vec::new();
    }
    let q = BodyQuery::of(&b.body);
    let mut on: HashMap<usize, Vec3> = HashMap::new();
    for (beside, points) in b.edge_points().iter() {
        let Some(p) = points.first() else { continue };
        for f in beside {
            on.entry(*f as usize).or_insert(*p);
        }
    }
    faces.iter().map(|face| looks_in(b, &q, *face, *on.get(face)?)).collect()
}

/// The way out of the metal at `on`, a point of `b`'s face `face`, read off that face alone. `q` is
/// `b`'s own, made once for all of its faces: making it goes over the whole body, as
/// [`solidcraft_kernel::Body::face_normal_at`] does each time it is asked. That still answers where the
/// face alone doesn't.
fn out_of_metal(b: &ModelBody, q: &BodyQuery<'_>, face: usize, on: Vec3) -> Option<Vec3> {
    let own = q.face_uv(face, on, 1e-3).and_then(|uv| q.face_normal(face, uv));
    own.or_else(|| b.body.face_normal_at(face, on).ok().flatten())
}

/// [`rounds_inside`] at `on`, a point of the face: the way out of the metal there against the way out
/// from the axis.
fn looks_in(b: &ModelBody, q: &BodyQuery<'_>, face: usize, on: Vec3) -> Option<bool> {
    let (origin, axis) = match true_shape::face_surface(&b.body, face)? {
        FaceSurface::Cylinder { origin, axis, .. } => (origin, axis),
        FaceSurface::Cone { apex, axis, .. } => (apex, axis),
        _ => return None,
    };
    let normal = arr(out_of_metal(b, q, face, on)?);
    let (axis, from) = (arr(axis.vec()), sub(arr(on), arr(origin)));
    let along = dot(from, axis);
    Some(dot(normal, sub(from, scale(axis, along))) < 0.0)
}

/// Whether each of the round walls `refs`, along `plane`'s tool axis in `setup` (`None` = its WCS),
/// goes all the way round: a hole's or a boss's, not a pocket's corner or a slot's end.
#[must_use]
pub fn go_round(st: &ModelState, s: &Session, setup: &str, plane: Option<&super::manufacture_plane::Plane>, refs: &[&str]) -> Vec<bool> {
    let Some(su) = s.doc.manufacture.setup(setup) else { return vec![false; refs.len()] };
    let Some(frame) = super::manufacture_plane::frame_of(su, plane) else { return vec![false; refs.len()] };
    let mut queries: Vec<(&ModelBody, BodyQuery<'_>)> = Vec::new();
    refs.iter()
        .map(|reference| {
            let (b, face) = locate(st, &su.part_bodies, reference, RefKind::Face).ok()?;
            let Some(FaceSurface::Cylinder { origin, .. }) = true_shape::face_surface(&b.body, face) else { return None };
            let at = frame.point_in(arr(origin));
            let known = queries.iter().position(|(o, _)| std::ptr::eq(*o, b)).unwrap_or_else(|| {
                queries.push((b, BodyQuery::of(&b.body)));
                queries.len() - 1
            });
            Some(round_wall(&frame, b, &queries.get(known)?.1, face, reference, Vec2::new(at[0], at[1])).ok()?.1)
        })
        .map(|whole| whole == Some(true))
        .collect()
}

/// What each of `refs`, walls along `plane`'s tool axis in `setup` (`None` = its WCS), is to a Bore or
/// a Thread Mill. A flat wall is a slot's or a pocket's, cut from the inside. `None` where the wall
/// doesn't say: one bowing out that doesn't go all the way round can be a pocket's corner as well as
/// a piece of a boss.
#[must_use]
pub fn wall_sides(st: &ModelState, s: &Session, setup: &str, plane: Option<&super::manufacture_plane::Plane>, refs: &[String]) -> Vec<Option<WallSide>> {
    let Some(su) = s.doc.manufacture.setup(setup) else { return vec![None; refs.len()] };
    let Some(frame) = super::manufacture_plane::frame_of(su, plane) else { return vec![None; refs.len()] };
    // A point on each face of each body asked about.
    let mut bodies: Vec<(&ModelBody, HashMap<u32, Vec3>, BodyQuery<'_>)> = Vec::new();
    refs.iter()
        .map(|reference| {
            let (b, face) = locate(st, &su.part_bodies, reference, RefKind::Face).ok()?;
            if super::manufacture_plane::flat_wall(&b.body, face, frame.z) {
                return Some(WallSide::Hole);
            }
            let known = bodies.iter().position(|(o, ..)| std::ptr::eq(*o, b)).unwrap_or_else(|| {
                let mut on = HashMap::new();
                for (faces, points) in b.edge_points().iter() {
                    let Some(p) = points.get(points.len() / 2) else { continue };
                    for f in faces {
                        on.entry(*f).or_insert(*p);
                    }
                }
                bodies.push((b, on, BodyQuery::of(&b.body)));
                bodies.len() - 1
            });
            let (_, on, q) = bodies.get(known)?;
            if looks_in(b, q, face, *on.get(&(face as u32))?)? {
                return Some(WallSide::Hole);
            }
            let origin = match true_shape::face_surface(&b.body, face)? {
                FaceSurface::Cylinder { origin, .. } => origin,
                FaceSurface::Cone { apex, .. } => apex,
                _ => return None,
            };
            let at = frame.point_in(arr(origin));
            let (_, whole) = round_wall(&frame, b, q, face, reference, Vec2::new(at[0], at[1])).ok()?;
            whole.then_some(WallSide::Boss)
        })
        .collect()
}

/// The cone `face` is, opening up the tool axis: its axis in `frame`'s XY plane, and its sizes and
/// heights there. `None` for any other surface.
fn cone_of(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<Option<(Vec2, Cone)>, String> {
    let Some(FaceSurface::Cone { apex, axis, half_angle }) = true_shape::face_surface(&b.body, face) else {
        return Ok(None);
    };
    let up = dot(arr(axis.vec()), frame.z);
    if up.abs() < 1.0 - 1e-9 {
        return Err(format!("`{reference}`: the cone is not along the tool axis"));
    }
    if up < 0.0 {
        return Err(format!("`{reference}`: the cone opens away from the tool, so it can't be cut from this side"));
    }
    let (lo, hi) = span(face_edge_points(b, face).into_iter().map(|p| frame.height(p)))
        .ok_or_else(|| format!("`{reference}`: the cone's ends could not be read"))?;
    let point = frame.point_in(arr(apex));
    // One edge only: the cone runs down to its point.
    let lo = if hi - lo < 1e-6 { point[2] } else { lo };
    let across = |z: f64| 2.0 * (z - point[2]).max(0.0) * half_angle.tan();
    let cone = Cone { top_diameter: across(hi), bottom_diameter: across(lo), top: hi, bottom: lo, reach: None };
    Ok(Some((Vec2::new(point[0], point[1]), cone)))
}

/// The facets (mm) a part is measured on for where a tool fits down a cone, as the part check's.
/// The kernel's own distance will not do: near a hole it is measured to a face's whole untrimmed
/// surface (the plate's top runs on over the hole), so a ball in a countersink never reads clear.
const CONE_FACETS: f64 = 0.00125;
/// Arithmetic of the distances (mm).
const CLEAR_WITHIN: f64 = 1e-4;

/// Fills each cone's `reach`: the lowest and highest the tool may touch its wall with none of the
/// rest of it (the ball or corner, the flat, the side of the flutes) in the part. Read at 16 places
/// round the hole; the part check looks at every move after. A part that can't be measured is left
/// to that check, which says so.
fn cone_reaches(st: &ModelState, bodies: &[String], frame: &Frame, tool: &Tool, passes: &solidcraft_doc::manufacture::model::Passes, stop: Stop<'_>, g: &mut Geometry) {
    if g.bores.iter().all(|h| h.cone.is_none()) {
        return;
    }
    let part: Vec<_> = bodies.iter().filter_map(|n| st.body(n)).map(|b| b.body.clone()).collect();
    let Ok(part) = solidcraft_cam_part::PartSolid::new(part) else { return };
    let Ok(part) = solidcraft_cam_part::FacetSolid::from_part(part, CONE_FACETS, CLEAR_WITHIN) else { return };
    // What a touching wall may read over its true distance. With a face that has no facets that
    // is not known: left to the part check.
    let Some(over_by) = part.over() else { return };
    let over_by = over_by + CLEAR_WITHIN;
    let (r, Some(corner)) = (tool.diameter / 2.0, bore_cone::corner_of(tool)) else { return };
    let flat = (r - corner).max(0.0);
    let turn = 2.0 * std::f64::consts::PI;
    // The cone before and where it stopped, not yet backed off.
    let mut before: Option<(Cone, (f64, f64))> = None;
    for hole in &mut g.bores {
        // The strategy asks again before it cuts, and says so.
        if stopped(stop) {
            return;
        }
        let Some(cone) = &mut hole.cone else { continue };
        let Some(touch) = bore_cone::Touch::new(cone, r, corner) else { continue };
        // The highest the side of the flutes is looked at: up out of the cut.
        let over = passes.top.max(cone.top);
        // Whether the tool is clear of the part where it touches the wall at height `z`.
        let clear = |z: f64| -> bool {
            let (rc, tip) = touch.tool(z, 0.0);
            let rc = rc.max(0.0);
            // Read at its most, so all that truly clears does, and a loose corner of the part
            // counts beside itself only.
            let free = |x: f64, y: f64, z: f64| {
                let [x, y, z] = frame.point_out([x, y, z]);
                part.most_at(Vec3::new(x, y, z)) >= corner - CLEAR_WITHIN
            };
            for i in 0..16 {
                let (ax, ay) = ((turn * f64::from(i) / 16.0).cos(), (turn * f64::from(i) / 16.0).sin());
                let middle = [hole.at.x + rc * ax, hole.at.y + rc * ay];
                // The corner's middles: straight out, and round the flat of a bull nose.
                let round = if flat > 1e-9 { 8 } else { 1 };
                for k in 0..round {
                    let (kx, ky) = ((turn * f64::from(k) / f64::from(round)).cos(), (turn * f64::from(k) / f64::from(round)).sin());
                    let at = [middle[0] + flat * (kx * ax - ky * ay), middle[1] + flat * (kx * ay + ky * ax)];
                    if !free(at[0], at[1], tip + corner) {
                        return false;
                    }
                    // Up the side of the flutes, a corner's radius at a time.
                    let steps = (((over - tip - corner) / corner).ceil()).clamp(0.0, 12.0);
                    if !(1..=steps as usize).all(|up| free(at[0], at[1], tip + corner + (over - tip - corner) * up as f64 / steps)) {
                        return false;
                    }
                }
                // The flat's middle: metal standing up under it.
                if flat > 1e-9 && !free(middle[0], middle[1], tip + corner) {
                    return false;
                }
            }
            true
        };
        // To the cone's own top: stock over it may raise the operation's (`start_over_stock`).
        let (low, high) = (cone.bottom.max(hole.bottom.unwrap_or(passes.bottom)), cone.top);
        if high <= low {
            continue;
        }
        // Somewhere up the wall the tool is clear, if anywhere; from there down, and up.
        let Some(good) = (0..=8).map(|k| low + (high - low) * f64::from(k) / 8.0).find(|z| clear(*z)) else {
            cone.reach = Some((high, low));
            continue;
        };
        // How far towards `bad` the tool is clear, to within `over_by`; `hint` is where the cone before
        // stopped, so forty alike are each looked at there first.
        let end = |bad: f64, hint: Option<f64>| {
            if good == bad || clear(bad) {
                return bad;
            }
            let (mut ok, mut no) = (good, bad);
            if let Some(h) = hint.filter(|h| (h - good) * (h - bad) < 0.0) {
                for z in [h, h + over_by * (bad - good).signum()] {
                    if (z - ok) * (z - no) < 0.0 {
                        if clear(z) { ok = z } else { no = z }
                    }
                }
            }
            for _ in 0..40 {
                if (ok - no).abs() <= 1.01 * over_by {
                    break;
                }
                let m = 0.5 * (ok + no);
                if clear(m) { ok = m } else { no = m }
            }
            ok
        };
        let alike = Cone { reach: None, ..*cone };
        let hint = before.filter(|(c, _)| *c == alike).map(|(_, ends)| ends);
        let ends = (end(low, hint.map(|h| h.0)), end(high, hint.map(|h| h.1)));
        before = Some((alike, ends));
        // Off what is in the way by all the measure may have missed.
        let back = |ok: f64, bad: f64| if ok == bad { ok } else if good > ok { (ok + over_by).min(good) } else { (ok - over_by).max(good) };
        cone.reach = Some((back(ends.0, low), back(ends.1, high)));
    }
}

/// Whether the wall `face` is on (one face, or a hole that came in as two half faces) goes all the
/// way round the axis at `at`: some closed run of the edges it shares with other faces winds once
/// round it, however many edges its rim is in (a countersink in a counterbore's floor has both its
/// rims in pieces). A half hole's or a slot end's edges come back the way they went.
fn pieces_go_round(frame: &Frame, b: &ModelBody, face: usize, at: Vec2) -> bool {
    let wall = super::manufacture_plane::whole_round_faces(b, &[face]);
    // Each rim edge as its ends and the angle it turns round the axis, read off its exact curve.
    let mut rims: Vec<([f64; 3], [f64; 3], f64)> = Vec::new();
    for (i, (fs, _)) in b.edge_points().iter().enumerate() {
        let on = |f: &u32| wall.contains(&(*f as usize));
        if !fs.iter().any(on) || fs.iter().all(on) {
            continue;
        }
        let Some(pts) = exact_points(b, i, 16) else { return false };
        let round: Vec<Vec2> = pts
            .iter()
            .map(|p| {
                let q = frame.point_in(*p);
                Vec2::new(q[0] - at.x, q[1] - at.y)
            })
            .collect();
        let turn = round.windows(2).map(|w| (w[0].x * w[1].y - w[0].y * w[1].x).det_atan2(w[0].x * w[1].x + w[0].y * w[1].y)).sum();
        let (Some(first), Some(last)) = (pts.first(), pts.last()) else { return false };
        rims.push((*first, *last, turn));
    }
    // Two edges meet where their ends are one point to the body's own tolerance (a file's may be
    // as loose as 0.01 mm).
    let one_point = solidcraft_cam_toolpath::resolve::ON_PLANE.max(2.0 * b.body.tolerance());
    let meet = |a: [f64; 3], c: [f64; 3]| len(sub(a, c)) <= one_point;
    while let Some((start, mut end, mut turned)) = rims.pop() {
        while !meet(start, end) {
            let Some(k) = rims.iter().position(|(a, e, _)| meet(*a, end) || meet(*e, end)) else { break };
            let (a, e, turn) = rims.swap_remove(k);
            if meet(a, end) {
                (end, turned) = (e, turned + turn);
            } else {
                (end, turned) = (a, turned - turn);
            }
        }
        if meet(start, end) && turned.abs() > std::f64::consts::PI {
            return true;
        }
    }
    false
}

/// `n + 1` points evenly along edge `index`'s own exact curve, from its start vertex to its end,
/// in design coordinates; `None` when the edge can't be read exactly.
fn exact_points(b: &ModelBody, index: usize, n: usize) -> Option<Vec<[f64; 3]>> {
    let e = true_shape::edge_exact(&b.body, index)?;
    let c = solidcraft_kernel::record_curve(e.parameters()).ok()?;
    let [t0, t1] = e.interval;
    (0..=n).map(|k| c.point(t0 + (t1 - t0) * k as f64 / n as f64).map(|p| [p.x, p.y, p.z])).collect()
}

/// Steps along a free-form edge read for the line or arc it is.
const FREE_FORM_POINTS: usize = 96;

/// Whether operation `oi` of `setup` reads what earlier operations left: an inside thread mill
/// asks whether they opened its holes ([`opened_before`]), an inside bore starts
/// from the holes earlier drilling cycles made, in this setup and in those its stock comes from
/// ([`bore_starts`]), a tap stops above what the drill before it leaves ([`tap_stops`]), a probed
/// bore may put its ball past the wall's foot, where they may have left stock
/// ([`under_short_walls`]), and one on the stock an earlier setup left touches it only
/// where they left it (`manufacture_probe_picks`).
fn reads_earlier(setup: &Setup, oi: usize) -> bool {
    use solidcraft_doc::manufacture::model::ProbeKind;
    setup.operations.get(oi).and_then(strategy_of).is_some_and(|s| {
        matches!(s, Strategy::Bore { internal: true, .. } | Strategy::ThreadMill { internal: true, .. })
            || taps_a_hole(s)
            || matches!(s, Strategy::Probe(p) if p.probe == ProbeKind::Bore
                || (matches!(setup.stock, Stock::FromSetup { .. })
                    && (p.on_stock() || matches!(p.probe, ProbeKind::PocketX | ProbeKind::PocketY | ProbeKind::RectPocket))))
    })
}

/// How far (mm) above a drill's or reamer's tip it first cuts its whole diameter (90° assumed when
/// the tool gives no angle, which over-states the point of any wider tip); 0 for any other tool.
fn drill_point(tool: &Tool) -> f64 {
    use solidcraft_doc::manufacture::model::ToolKind;
    if !matches!(tool.kind, ToolKind::Drill | ToolKind::Reamer) {
        return 0.0;
    }
    let half = tool.tip_angle.filter(|a| a.is_finite() && *a > 0.0 && *a < std::f64::consts::PI).unwrap_or(std::f64::consts::FRAC_PI_2) / 2.0;
    tool.diameter / 2.0 / half.tan()
}

/// The depth below a cycle's top where `tool` still cuts its whole diameter, from the cycle's
/// depth to its tip: a drill's or reamer's point (90° assumed when the tool gives none, which
/// over-states the point of any wider tip), an end mill's corner. `None` for a tool whose hole
/// is not trusted as a pilot (spot and centre drills, countersinks, taps and the rest).
fn full_diameter_depth(tool: &Tool, depth: f64) -> Option<f64> {
    use solidcraft_doc::manufacture::model::ToolKind;
    let short = match tool.kind {
        ToolKind::Drill | ToolKind::Reamer => drill_point(tool),
        ToolKind::FlatEndMill | ToolKind::BullNoseEndMill => tool.corner_radius.max(0.0),
        // A ball is round to its whole radius, whatever corner radius it was saved with.
        ToolKind::BallEndMill => tool.corner_radius.max(tool.diameter / 2.0),
        _ => return None,
    };
    Some(depth - short).filter(|d| d.is_finite() && *d > 0.0)
}

/// A drilled hole this much wider than the bore still counts as the bore's own size.
const SAME_SIZE: f64 = 1e-6;

/// How much smaller all round (mm; .010 in) a hole drilled in an earlier setup is taken to be: the
/// part was picked up again since, so it is not exactly where the model has it (Verify Vera,
/// 2026-12-23).
const PICKED_UP_AGAIN: f64 = 0.254;

/// How far apart (mm) the centres of a bore and a hole drilled in another frame may read, and how
/// far from parallel (the sine) their axes, and still be one: the arithmetic between frames.
const SAME_AXIS: f64 = 1e-6;

/// The most stock (mm) an earlier hole may leave under the part's own end where the bore goes past
/// it, and still count as open: the bore's way out shaves it at feed.
const PILOT_SKIN: f64 = 1.3;

/// A hole a drilling cycle made, in the frame of the bore that reads it.
struct HoleMade {
    at: Vec2,
    diameter: f64,
    /// Where its full diameter ends, below and above; `None`: open that way.
    bottom: Option<f64>,
    top: Option<f64>,
}

/// The holes a bore's `toolpath` opened with `tool`: the middle of each flat circle it goes round
/// (two level half turns), up where the tool cuts its full diameter, and how wide that leaves the
/// hole. None when it left a core standing.
fn bored_feet(toolpath: &Toolpath, tool: &Tool) -> Vec<([f64; 3], f64)> {
    if toolpath.findings.iter().any(|f| matches!(f.kind, FindingKind::CoreLeft { .. })) {
        return Vec::new();
    }
    let corner = bore_cone::corner_of(tool).unwrap_or(0.0);
    // Half a level circle from `from` to `to`: the ends stand opposite about the middle.
    let half = |from: [f64; 3], m: &solidcraft_doc::manufacture::model::Move| match &m.kind {
        MoveKind::Arc { center, .. }
            if len(sub(add(sub(from, *center), m.to), *center)) < 1e-6 && (from[2] - m.to[2]).abs() < 1e-9 && (center[2] - m.to[2]).abs() < 1e-9 =>
        {
            Some((*center, len(sub(m.to, *center))))
        }
        _ => None,
    };
    let moves = &toolpath.moves;
    (2..moves.len())
        .filter_map(|i| {
            let (c, r) = half(moves[i - 2].to, &moves[i - 1])?;
            let (c2, _) = half(moves[i - 1].to, &moves[i])?;
            (len(sub(c, c2)) < 1e-6).then_some(([c[0], c[1], c[2] + corner], 2.0 * r + tool.diameter))
        })
        .collect()
}

/// The setups the stock of setup `setup` comes from (`Stock::FromSetup`, followed back), not
/// itself; none when the chain can't be followed.
pub(super) fn setups_before<'a>(m: &'a solidcraft_doc::manufacture::Manufacture, setup: &Setup) -> Vec<&'a Setup> {
    let Some(si) = m.setups.iter().position(|x| x.id == setup.id) else { return Vec::new() };
    let chain = super::manufacture_stock_check::stock_chain(m, si).unwrap_or_default();
    chain.into_iter().filter(|k| *k != si).filter_map(|k| m.setups.get(k)).collect()
}

/// The holes the earlier operations of `setup` before operation `oi`, and of the setups its stock
/// comes from, made along `frame`'s axis, read from their current toolpaths (`make`: made now when
/// missing): by drilling cycles, and with `bores` by bores too. With `usual` (a tap
/// asks) a drill that gives no tip angle has the usual point, not the longest it could have, and a
/// hole of an earlier setup the size it was drilled, not [`PICKED_UP_AGAIN`]. `None` when a toolpath it needs is not
/// made and `make` is off, or `stop` stopped it.
#[allow(clippy::too_many_arguments)]
fn holes_made(s: &Session, st: &ModelState, setup: &Setup, oi: usize, frame: &Frame, (bores, usual): (bool, bool), make: bool, stop: Stop<'_>) -> Option<Vec<HoleMade>> {
    let program = &s.doc.manufacture;
    let mut made: Vec<HoleMade> = Vec::new();
    let here = setup.operations.iter().take(oi).map(|o| (setup, o));
    let before = setups_before(program, setup);
    for (from, earlier) in before.iter().flat_map(|x| x.operations.iter().map(|o| (*x, o))).chain(here).filter(|(_, o)| !o.suppressed) {
        let bored = match strategy_of(earlier) {
            Some(Strategy::Drill { .. }) => false,
            Some(Strategy::Bore { internal: true, .. }) if bores => true,
            _ => continue,
        };
        let Ok(f) = Frame::of_operation(&from.wcs, earlier) else { continue };
        let same_setup = from.id == setup.id;
        // How wide it was drilled, for a tap: it is that size wherever the part was picked up since.
        let again = if usual { 0.0 } else { 2.0 * PICKED_UP_AGAIN };
        // Along the bore's own axis, one way up or the other.
        let up = dot(f.z, frame.z);
        if (same_setup && f != *frame) || len(cross(f.z, frame.z)) > SAME_AXIS {
            continue;
        }
        let Some(tool) = program.tool(&earlier.tool) else { continue };
        let pointed;
        let tool = if usual && tool.tip_angle.is_none() {
            pointed = Tool { tip_angle: Some(solidcraft_cam_toolpath::drill::USUAL_POINT.to_radians()), ..tool.clone() };
            &pointed
        } else {
            tool
        };
        if full_diameter_depth(tool, 1.0e3).is_none() {
            continue;
        }
        let toolpath = if make {
            let made = toolpath_with(s, st, &earlier.id, only_flag(stop));
            // Stopped, not left out: the caller keeps nothing.
            if stopped(stop) {
                return None;
            }
            let Ok((toolpath, _, _)) = made else { continue };
            toolpath
        } else {
            held_for_view(s, st, &earlier.id)?
        };
        // Each hole it made: the middle of its full diameter's foot, and that diameter.
        let feet: Vec<([f64; 3], f64)> = if bored {
            bored_feet(&toolpath, tool)
        } else {
            let cycles = toolpath.moves.iter().filter_map(|m| if let MoveKind::Cycle { depth, .. } = &m.kind { Some((m.to, *depth)) } else { None });
            cycles.filter_map(|(to, depth)| full_diameter_depth(tool, depth).map(|full| ([to[0], to[1], to[2] - full], tool.diameter))).collect()
        };
        for (end, diameter) in feet {
            made.push(if same_setup {
                HoleMade { at: Vec2::new(end[0], end[1]), diameter, bottom: Some(end[2]), top: None }
            } else {
                let end = frame.point_in(f.point_out(end));
                // Cut from the other side, the hole is open below and ends above.
                let (bottom, top) = if up > 0.0 { (Some(end[2]), None) } else { (None, Some(end[2])) };
                HoleMade { at: Vec2::new(end[0], end[1]), diameter: diameter - again, bottom, top }
            });
        }
    }
    Some(made)
}

/// Whether `strategy` taps its holes as deep as they are, no depth typed past them.
fn taps_a_hole(strategy: &Strategy) -> bool {
    use solidcraft_doc::manufacture::model::DrillCycle;
    matches!(strategy, Strategy::Drill { cycle: DrillCycle::Tap { .. }, chamfer: None, break_through, .. } if *break_through == 0.0)
}

/// Stops a tap in each blind hole of `g` one pitch above where the hole is full size: the foot of
/// its wall, or higher where the drill before it leaves its point on a floor modelled flat, which
/// is then said. Down on the drill's point or the floor the tap breaks (Verify Vera, 2026-12-26).
/// `false` as [`bore_starts`]: what was drilled is not known.
#[allow(clippy::too_many_arguments)]
fn tap_stops(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    (strategy, tool): (&Strategy, &Tool),
    make: bool,
    (g, said): (&mut Geometry, &mut Vec<Finding>),
    stop: Stop<'_>,
) -> bool {
    let Some(pitch) = tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0) else { return true };
    let blind = |h: &Hole| h.open_depth <= solidcraft_cam_toolpath::drill::THROUGH_TOL;
    if !taps_a_hole(strategy) || !g.holes.iter().any(blind) {
        return true;
    }
    let Some(made) = holes_made(s, st, setup, oi, frame, (true, true), make, stop) else { return false };
    for h in g.holes.iter_mut().filter(|h| blind(h)) {
        let foot = h.top - h.depth;
        let least = tool.diameter - DEEPEST_TAP_DRILL * pitch;
        let its = made.iter().filter(|m| {
            (m.at.x - h.at.x).abs() <= SAME_HOLE && (m.at.y - h.at.y).abs() <= SAME_HOLE && m.diameter >= least && m.bottom.is_some_and(|z| z < h.top)
        });
        // The deepest of them; none, and the hole is taken to be as modelled.
        let full = its.filter_map(|m| m.bottom).reduce(f64::min).map_or(foot, |z| z.max(foot));
        let depth = h.top - (full + pitch);
        // A hole too shallow for that: as deep as it is, and Simulate and Post say what is wrong.
        if depth <= 0.0 {
            continue;
        }
        if full > foot + solidcraft_cam_toolpath::drill::THROUGH_TOL {
            let text = "The drill before it cuts full size only to {} above this hole's bottom, so the tap stops {} above it: that much less thread than the model";
            said.push(Finding { at: [h.at.x, h.at.y, full], kind: FindingKind::note(text, &[full - foot, full + pitch - foot]) });
        }
        h.depth = depth;
    }
    true
}

/// What is there before each bore of operation `oi` of `setup` starts (`strategy`: its bore, the
/// heights worked out). Inside: the largest hole,
/// no wider than the bore, that a drilling cycle of an earlier operation in the same frame, or of
/// a setup the stock comes from (from either side, along the same axis), cut
/// on the same centre with a drill, reamer or end mill, read from that operation's current
/// toolpath (`make`: made now when missing): its diameter, and the depth it is that wide to. Anything
/// else (a hole the drill skipped or could not make, a spot drill, an earlier bore that may have
/// left stock) is bored from solid. Outside: the stock round the boss, as the circle round the
/// stock's outline in the frame (`None` for stock given as a body or carried from a setup).
/// `false` when a toolpath it needs is not made and `make` is off, or `stop` stopped it: what is
/// there is not known.
#[allow(clippy::too_many_arguments)]
fn bore_starts(s: &Session, st: &ModelState, setup: &Setup, oi: usize, frame: &Frame, strategy: &Strategy, make: bool, g: &mut Geometry, stop: Stop<'_>) -> bool {
    let op = &setup.operations[oi];
    let Strategy::Bore { internal, passes, radial_passes, .. } = strategy else { return true };
    let outline = super::manufacture::outline_of_stock(s, setup);
    let plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    // An open slot runs out past the stock's outline: how far the stock reaches beyond its mouth
    // (the stock's box; for stock given as a body, from the mouth itself, unless it is a typed one
    // changed in Design).
    if !g.open_slots.is_empty()
        && let Ok((lo, hi)) = solidcraft_cam_toolpath::face::stock_extent(&outline, plane.as_ref())
    {
        use solidcraft_math::prelude::*;
        for slot in &mut g.open_slots {
            let Some(e) = slot.walls.last().map(|s| s.end()) else { continue };
            let far = [lo[0], hi[0]].iter().flat_map(|x| [lo[1], hi[1]].map(|y| (Vec2::new(*x, y) - e).dot(slot.out))).fold(0.0_f64, f64::max);
            slot.beyond = far;
        }
    }
    if !*internal {
        let Ok((lo, hi)) = solidcraft_cam_toolpath::face::stock_extent(&outline, plane.as_ref()) else { return true };
        for b in &mut g.bores {
            let far = [lo[0], hi[0]].iter().flat_map(|x| [lo[1], hi[1]].map(|y| len([x - b.at.x, y - b.at.y, 0.0]))).fold(0.0_f64, f64::max);
            b.start_diameter = Some(2.0 * far).filter(|d| *d > b.diameter);
        }
        return true;
    }
    // A cone sits on a hole that is often bored, not drilled: for one, earlier bores count too.
    let cones = g.bores.iter().any(|b| b.cone.is_some());
    let Some(made) = holes_made(s, st, setup, oi, frame, (cones, false), make, stop) else { return false };
    let top = passes.top;
    // A bore that goes past the end of its hole still starts from a hole made to that end: what is
    // under the part there is air, or no more than a skin of the stock.
    let under = solidcraft_cam_toolpath::face::stock_extent(&outline, plane.as_ref()).map_or(f64::NEG_INFINITY, |(lo, _)| lo[2]);
    let through = |m: &HoleMade, bottom: f64| m.top.is_none_or(|z| z >= top - 1e-9) && m.bottom.is_none_or(|z| z <= bottom + 1e-9);
    for b in &mut g.bores {
        let bottom = b.down_to(passes);
        let bottom = (bottom + b.past_end).min((bottom + PILOT_SKIN).max(under)).max(bottom);
        let there = made
            .iter()
            .filter(|m| {
                (m.at.x - b.at.x).abs() <= SAME_AXIS
                    && (m.at.y - b.at.y).abs() <= SAME_AXIS
                    && m.diameter > 0.0
                    && m.diameter <= b.diameter + SAME_SIZE
            })
            // The widest that goes from the bore's top to its bottom, else the widest there is
            // (Verify Vera on #689): a wide blind hole never hides a narrower one right through.
            .max_by(|x, y| through(x, bottom).cmp(&through(y, bottom)).then(x.diameter.total_cmp(&y.diameter)));
        if let Some(m) = there {
            // A drill the bore's own size (Bench Ben, #441) is trusted too: only the finishing
            // ring is left to cut.
            b.start_diameter = Some(m.diameter.min(b.diameter));
            b.start_bottom = m.bottom.filter(|z| b.past_end == 0.0 || *z > bottom + 1e-9);
            b.start_top = m.top;
        }
    }
    if make && radial_passes.is_some() {
        loosen_cores(s, st, setup, oi, frame, passes, g, stop);
    }
    true
}

/// A bore of operation `oi` that stops short of its hole's foot (at [`BoreHole::down_to`]) leaves its core
/// on the metal below only when nothing before it cut up into that bottom: bored from both sides,
/// the two meet and the core drops loose (Verify Vera on #694). Takes [`BoreHole::floor`] off where
/// an operation before it, in this setup or one its stock comes from, gets there on that centre, or
/// where that can't be told. The part's own floor under a bore is left as it is.
#[allow(clippy::too_many_arguments)]
fn loosen_cores(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    passes: &solidcraft_doc::manufacture::model::Passes,
    g: &mut Geometry,
    stop: Stop<'_>,
) {
    let program = &s.doc.manufacture;
    let on_part = |b: &BoreHole| {
        let p = frame.point_out([b.at.x, b.at.y, b.down_to(passes) - UNDER_FLOOR]);
        setup
            .part_bodies
            .iter()
            .filter_map(|n| st.body(n))
            .any(|x| matches!(x.body.classify_point(Vec3 { x: p[0], y: p[1], z: p[2] }), Ok(solidcraft_kernel::PointClass::Inside)))
    };
    let mut held: Vec<&mut BoreHole> = g.bores.iter_mut().filter(|b| b.floor && !on_part(b)).collect();
    if held.is_empty() {
        return;
    }
    let followed =
        program.setups.iter().position(|x| x.id == setup.id).is_some_and(|si| super::manufacture_stock_check::stock_chain(program, si).is_ok());
    if !followed {
        held.iter_mut().for_each(|b| b.floor = false);
        return;
    }
    let before = setups_before(program, setup);
    let here = setup.operations.iter().take(oi).map(|o| (setup, o));
    for (from, earlier) in before.iter().flat_map(|x| x.operations.iter().map(|o| (*x, o))).chain(here).filter(|(_, o)| !o.suppressed) {
        let off = if from.id == setup.id { UNDER_FLOOR } else { PICKED_UP_AGAIN };
        let read = Frame::of_operation(&from.wcs, earlier).ok().zip(toolpath_with(s, st, &earlier.id, only_flag(stop)).ok());
        if stopped(stop) {
            return;
        }
        let cutter = program.tool(&earlier.tool).map_or(0.0, |t| t.diameter.max(t.shaft_diameter) / 2.0);
        held.retain_mut(|b| {
            b.floor = read.as_ref().is_some_and(|(f, (toolpath, _, _))| {
                let at = f.point_in(frame.point_out([b.at.x, b.at.y, b.down_to(passes)]));
                // Seen from a tool that comes in at a slant, the bore's bottom also stands this
                // much higher at its rim.
                let slant = len(cross(f.z, frame.z)) * b.diameter / 2.0;
                !solidcraft_cam_toolpath::bore::reaches(&toolpath.moves, cutter, [at[0], at[1], at[2] + slant + off], b.diameter / 2.0 + off)
            });
            b.floor
        });
    }
}

/// What [`bore_passes`] reads for a bore that may not be saved yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorePasses {
    /// Whether a number of passes applies: inside, and not only slots' and pockets' walls picked.
    pub applies: bool,
    /// The fewest and the most passes that clear the picked round holes, spring pass left out;
    /// `None` when no picked hole can be read or bored with this tool, or an earlier drilling
    /// operation is not generated yet.
    pub all: Option<(usize, usize)>,
}

/// The operation a form has open, as Generate would read it: `editing`, or a new one.
pub(crate) fn unsaved(editing: Option<&str>, tool: &Tool, kind: &OperationKind) -> Operation {
    Operation {
        id: editing.unwrap_or_default().to_string(),
        name: String::new(),
        tool: tool.id.clone(),
        preset: None,
        spindle_rpm: 0.0,
        cutting_feed: 0.0,
        plunge_feed: 0.0,
        coolant: Default::default(),
        compensation: Default::default(),
        feeds_filled: Vec::new(),
        speed_up_light_cuts: true,
        pasted: None,
        both_ways: false,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
        kind: kind.clone(),
        suppressed: false,
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        edits: Vec::new(),
        feeds_source: Default::default(),
        imported: None,
        copy_of: None,
    }
}

/// How many passes clear the holes of the bore `kind`, cut in setup `setup` with tool `tool`, as
/// operation `editing` or (`None`) as the setup's next one: counted by the toolpath's own ring
/// code, from the holes earlier operations left. Generates nothing: while a drilling operation
/// before it has no current toolpath there is no number (ask again when [`toolpaths_made`] moves).
/// `None`: not a bore, or nothing to read it on.
pub fn bore_passes(s: &Session, setup: &str, editing: Option<&str>, tool: &str, kind: &OperationKind) -> Option<BorePasses> {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = kind else { return None };
    let Strategy::Bore { internal, passes, pitch, finishing_passes, spring_pass, .. } = strategy else { return None };
    if !*internal {
        return Some(BorePasses { applies: false, all: None });
    }
    let program = &s.doc.manufacture;
    let tool = program.tool(tool)?;
    let mut setup = match editing {
        Some(op) => program.setups.iter().find(|x| x.operations.iter().any(|o| o.id == op)),
        None => program.setups.iter().find(|x| x.id == setup),
    }?
    .clone();
    // The operation as the form has it, in its place in the setup.
    let oi = editing.and_then(|op| setup.operations.iter().position(|o| o.id == op)).unwrap_or(setup.operations.len());
    let op = unsaved(editing, tool, kind);
    let st = s.world_state().inspect_err(|e| log::warn!("bore passes not counted: {e}")).ok()?;
    let bodies = super::manufacture_own_model::machined_in_form(&st, &setup, editing, kind);
    // Said in the log: the form only shows no count.
    let unread = |why: &dyn std::fmt::Display| log::warn!("bore passes not counted: {why}");
    let frame = Frame::of_operation(&setup.wcs, &op).inspect_err(|e| unread(e)).ok()?;
    match setup.operations.get_mut(oi) {
        Some(o) => *o = op,
        None => setup.operations.push(op),
    }
    let (mut g, _, _) = geometry_of(&st, &setup, &bodies, &frame, strategy, tool, Stop::NEVER).inspect_err(|e| unread(e)).ok()?;
    let known = bore_starts(s, &st, &setup, oi, &frame, strategy, false, &mut g, Stop::NEVER);
    let spec = solidcraft_cam_toolpath::bore::BoreSpec {
        internal: true,
        pitch: *pitch,
        radial_passes: None,
        finishing_passes: *finishing_passes,
        spring_pass: *spring_pass,
        climb: true,
        ae_limit: None,
    };
    let counts = || g.bores.iter().filter_map(|b| solidcraft_cam_toolpath::bore::passes_in(b, &spec, passes, tool));
    Some(BorePasses {
        applies: !g.bores.is_empty() || (g.wall_loops.is_empty() && g.open_slots.is_empty()),
        all: counts().min().zip(counts().max()).filter(|_| known),
    })
}

/// How deep a drilling operation goes in its holes, mm below each hole's top, the shallowest and
/// the deepest: what Generate cuts, for the form to show. `None` while it is not known: nothing
/// picked, or a drill before a tap whose toolpath isn't made yet. The arguments are
/// [`bore_passes`]'.
#[must_use]
pub fn drill_depths(s: &Session, setup: &str, editing: Option<&str>, tool: &str, kind: &OperationKind) -> Option<(f64, f64)> {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = kind else { return None };
    let Strategy::Drill { cycle, chamfer: None, tip_through, break_through, through_only, to_stock_bottom, bottom_face, .. } = strategy else {
        return None;
    };
    let program = &s.doc.manufacture;
    let tool = program.tool(tool)?;
    let mut setup = match editing {
        Some(op) => program.setups.iter().find(|x| x.operations.iter().any(|o| o.id == op)),
        None => program.setups.iter().find(|x| x.id == setup),
    }?
    .clone();
    let oi = editing.and_then(|op| setup.operations.iter().position(|o| o.id == op)).unwrap_or(setup.operations.len());
    let op = unsaved(editing, tool, kind);
    let frame = Frame::of_operation(&setup.wcs, &op).ok()?;
    let st = s.world_state().ok()?;
    let bodies = super::manufacture_own_model::machined_in_form(&st, &setup, editing, kind);
    match setup.operations.get_mut(oi) {
        Some(o) => *o = op,
        None => setup.operations.push(op),
    }
    let (mut g, _, _) = geometry_of(&st, &setup, &bodies, &frame, strategy, tool, Stop::NEVER).ok()?;
    if !tap_stops(s, &st, &setup, oi, &frame, (strategy, tool), false, (&mut g, &mut Vec::new()), Stop::NEVER) {
        return None;
    }
    let by_hole = *through_only && bottom_face.is_none();
    let mut stock_bottom = f64::NEG_INFINITY;
    if (*to_stock_bottom || by_hole) && bottom_face.is_none() {
        let plane = match kind {
            OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
            _ => None,
        };
        let (low, _) = solidcraft_cam_toolpath::face::stock_extent(&super::manufacture::outline_of_stock(s, &setup), plane.as_ref()).ok()?;
        stock_bottom = low[2];
        for h in g.holes.iter_mut().filter(|_| *to_stock_bottom) {
            *h = solidcraft_cam_toolpath::drill::to_stock_bottom(h, stock_bottom);
        }
    }
    use solidcraft_cam_toolpath::drill::{extra_depth, extra_of};
    let past = extra_depth(*cycle, *tip_through, *break_through, tool).ok()?;
    let point = if by_hole { extra_depth(*cycle, true, 0.0, tool).unwrap_or(0.0) } else { 0.0 };
    span(g.holes.iter().map(|h| h.depth + extra_of(h, past, point, by_hole, stock_bottom)))
}

fn strategy_of(op: &Operation) -> Option<&Strategy> {
    match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => Some(s),
        OperationKind::MultiAxis(_) => None,
    }
}

/// A level edge (a line or a circular arc) at right angles to the tool axis, as one segment in
/// `frame`'s XY plane, for a trace. A free-form edge is refused by name.
pub(super) fn level_edge(frame: &Frame, b: &ModelBody, index: usize, reference: &str) -> std::result::Result<Seg2, String> {
    let exact = true_shape::edge_exact(&b.body, index).ok_or_else(|| format!("`{reference}`: the edge could not be read"))?;
    use solidcraft_kernel::api::record::brep::Curve;
    let read = |n: usize| -> std::result::Result<Vec<[f64; 3]>, String> {
        let pts = exact_points(b, index, n).ok_or_else(|| format!("`{reference}`: the edge could not be read"))?;
        Ok(pts.into_iter().map(|q| frame.point_in(q)).collect())
    };
    // A free-form edge that is a level line or arc within .0001 in: that, between its own ends.
    if true_shape::is_free_form_edge(&b.body, index) && !matches!(exact.curve, Curve::Spline { .. } | Curve::RationalSpline { .. }) {
        let pts = read(FREE_FORM_POINTS)?;
        let level = span(pts.iter().map(|p| p[2])).is_some_and(|(lo, hi)| hi - lo <= resolve::ON_PLANE);
        let flat: Vec<Vec2> = pts.iter().map(|p| Vec2::new(p[0], p[1])).collect();
        return level
            .then(|| resolve::line_or_arc(&flat, resolve::TRUE_SHAPE))
            .flatten()
            .ok_or_else(|| format!("`{reference}` is not level: a trace follows edges at right angles to the tool axis"));
    }
    let circle = match &exact.curve {
        Curve::Line { .. } => None,
        Curve::Circle { frame: c, radius } => {
            let axis = unit(cross(c.x_axis, c.y_axis)).ok_or_else(|| format!("`{reference}`: the arc's plane could not be read"))?;
            if (dot(axis, frame.z).abs() - 1.0).abs() > 1e-9 {
                return Err(format!("`{reference}` is an arc tilted to the tool axis: a trace follows level edges"));
            }
            let centre = frame.point_in(c.origin);
            Some(([centre[0], centre[1]], *radius))
        }
        _ => return Err(format!("`{reference}` is a free-form curve: a trace follows lines and arcs")),
    };
    // Its ends and the way round it goes, off its own exact curve: start, quarter, middle,
    // three quarters, end.
    let pts = read(4)?;
    solidcraft_cam_toolpath::resolve::level_edge(&pts, circle).map_err(|e| format!("`{reference}`: {e}"))
}

// ---------------------------------------------------------------------------------------------
// The session's toolpaths

/// A segment of a toolpath drawn in the design: points in design coordinates (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayPath {
    /// A rapid (drawn dashed) rather than a move at feed.
    pub rapid: bool,
    /// What its moves do, for their colour: a path holds moves of one role.
    pub role: ShownRole,
    /// The feed of its moves, mm/min (0 for a rapid): a path holds moves at one feed.
    pub feed: f64,
    pub points: Vec<Vec3>,
    /// For each point, the index in the toolpath's moves of the move drawing the piece that ends
    /// there (the first point: the first piece's), so a click on a piece names its move.
    pub moves: Vec<usize>,
}

/// What a drawn move does, each drawn in its own colour (George, 2026-12-11: "everything should
/// have its own color", only cutting blue).
///
/// Read from each move's `shown_role` (cam-model, Theo): what the strategy tagged it, else worked
/// out from the move (straight down the tool axis a plunge, up a retract, else a cut). The
/// view's colour key lists them in [`ShownRole::ALL`] order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShownRole {
    Cut,
    Rapid,
    Link,
    LeadIn,
    LeadOut,
    Ramp,
    Plunge,
    Retract,
    Cycle,
    Probe,
}

impl ShownRole {
    /// Every role, in the order the colour key lists them.
    pub const ALL: [ShownRole; 10] = [
        ShownRole::Cut,
        ShownRole::Rapid,
        ShownRole::Link,
        ShownRole::LeadIn,
        ShownRole::LeadOut,
        ShownRole::Ramp,
        ShownRole::Plunge,
        ShownRole::Retract,
        ShownRole::Cycle,
        ShownRole::Probe,
    ];

    /// Its place in [`ShownRole::ALL`].
    pub fn index(self) -> usize {
        ShownRole::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }
}

/// The role of the drawn piece of move `m` that starts at `a` (toolpath coordinates), from the
/// move's own [`Move::shown_role`](solidcraft_doc::manufacture::model::Move::shown_role) (what the
/// strategy tagged, else worked out from the move); `rapid` when the drawing made it a rapid (a
/// cycle's moves to and from its R plane are, and stay the cycle's colour).
pub(super) fn piece_role(m: &solidcraft_doc::manufacture::model::Move, rapid: bool, a: [f64; 3]) -> ShownRole {
    use solidcraft_doc::manufacture::model::ShownMove;
    match m.shown_role(a) {
        ShownMove::Drill => ShownRole::Cycle,
        ShownMove::Probe => ShownRole::Probe,
        _ if rapid => ShownRole::Rapid,
        ShownMove::Rapid => ShownRole::Rapid,
        ShownMove::Link => ShownRole::Link,
        ShownMove::LeadIn => ShownRole::LeadIn,
        ShownMove::LeadOut => ShownRole::LeadOut,
        ShownMove::Ramp => ShownRole::Ramp,
        ShownMove::Plunge => ShownRole::Plunge,
        ShownMove::Retract => ShownRole::Retract,
        ShownMove::Cut | ShownMove::None => ShownRole::Cut,
    }
}

/// `p` cut where the role of its pieces changes: each part holds one role, sharing its end point
/// with the next.
fn split_by_role(t: &Toolpath, p: solidcraft_cam_toolpath::figures::Polyline) -> Vec<(ShownRole, Vec<[f64; 3]>, Vec<usize>)> {
    let role_of = |k: usize| {
        let i = p.moves.get(k).copied().unwrap_or(0);
        match (t.moves.get(i), p.points.get(k.wrapping_sub(1))) {
            (Some(m), Some(a)) => piece_role(m, p.rapid, *a),
            _ => if p.rapid { ShownRole::Rapid } else { ShownRole::Cut },
        }
    };
    let mut out: Vec<(ShownRole, Vec<[f64; 3]>, Vec<usize>)> = Vec::new();
    for k in 1..p.points.len() {
        let role = role_of(k);
        match out.last_mut() {
            Some((r, pts, moves)) if *r == role => {
                pts.push(p.points[k]);
                moves.push(p.moves.get(k).copied().unwrap_or(0));
            }
            _ => out.push((
                role,
                vec![p.points[k - 1], p.points[k]],
                vec![p.moves.get(k - 1).copied().unwrap_or(0), p.moves.get(k).copied().unwrap_or(0)],
            )),
        }
    }
    out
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
    /// How long it took to make, s.
    pub generate_time_s: f64,
    /// How long it cuts for.
    pub cut_time: CutTime,
    /// How deep a probing toolpath goes ([`Toolpath::probe_depth`]).
    pub probe_depth: Option<f64>,
}

/// How long a toolpath takes on the machine, as Simulate and the setup sheet add it up before a
/// program is posted: its moves at their feeds, and its rapids at the setup's machine's rapid rate.
/// Speeding up and slowing down, tool changes and the moves between toolpaths are not in it. In a
/// setup cut in several vises it is the time for all of them, without the moves between them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CutTime {
    /// The moves at feed, s.
    pub feed_s: f64,
    /// The rapids, s; `None` while the setup has no machine to give their rate.
    pub rapid_s: Option<f64>,
    /// How many vises the setup is cut in, each in the times above; a vise left out isn't one.
    pub vises: usize,
}

impl CutTime {
    /// Cutting and rapids together, s.
    pub fn total(&self) -> f64 {
        self.feed_s + self.rapid_s.unwrap_or(0.0)
    }
}

/// `e`'s toolpath for the viewport, with what its setup's machine takes for it now.
fn shown_of(s: &Session, e: &Entry) -> ShownToolpath {
    let rapid = rapid_rate(&s.doc.manufacture, &e.setup);
    let vises = s.doc.manufacture.setups.iter().find(|x| x.id == e.setup).map_or(1, |x| x.runs().len());
    let times = vises as f64;
    ShownToolpath {
        operation: e.operation.clone(),
        setup: e.setup.clone(),
        paths: e.paths.clone(),
        axis: e.axis,
        findings: with_travel(s, e),
        generate_time_s: e.stats.generate_time_s,
        cut_time: CutTime { feed_s: e.motion.feed_time * times, rapid_s: e.motion.rapid_time(rapid).map(|r| r * times), vises },
        probe_depth: e.toolpath.probe_depth(),
    }
}

/// `e`'s findings, behind those that say it goes further than its setup's machine travels: read
/// from the machine as it is now, so a change of its travel needs no new toolpath.
fn with_travel(s: &Session, e: &Entry) -> Arc<Vec<ShownFinding>> {
    let mfg = &s.doc.manufacture;
    let machine = mfg.setup(&e.setup).and_then(|x| super::manufacture_surface::machine_of(mfg, x));
    let past = match machine {
        Some(m) if e.upright => super::manufacture_machine_check::past_travel(m, e.motion.xy_range),
        _ => Vec::new(),
    };
    if past.is_empty() {
        return e.findings.clone();
    }
    let at = e.axis.map_or(Vec3::ZERO, |(at, _)| at);
    Arc::new(past.into_iter().map(|kind| ShownFinding { at, kind }).chain(e.findings.iter().cloned()).collect())
}

/// Whether the tool stands along the setup's Z all through `t`: the machine's X and Y are then the
/// toolpath's own.
fn stands_upright(t: &Toolpath) -> bool {
    t.work_plane.is_none() && t.moves.iter().all(|m| m.kind.is_marker() || matches!(m.kind, MoveKind::Manual { .. }) || m.axis[2] > 1.0 - 1e-9)
}

/// The rapid rate of `setup`'s machine, mm/min; `None` while it has none.
pub(super) fn rapid_rate(mfg: &solidcraft_doc::manufacture::Manufacture, setup: &str) -> Option<f64> {
    let machine = mfg.setups.iter().find(|x| x.id == setup)?.machine.as_ref()?;
    mfg.machines.iter().find(|m| m.id == *machine).map(|m| m.rapid_feed).filter(|r| r.is_finite() && *r > 0.0)
}

/// One of a toolpath's findings, at its point in design coordinates.
#[derive(Clone, Debug)]
pub struct ShownFinding {
    pub at: Vec3,
    pub kind: solidcraft_doc::manufacture::model::FindingKind,
}

struct Entry {
    session: u64,
    /// Which toolpath this is: a number no other entry made in this process has.
    made: u64,
    /// The `made` of the first toolpath of this operation that cuts the same: a new feed, or an
    /// edit above that changes nothing here, leaves the stock drawn after it as it is.
    cut: u64,
    operation: String,
    setup: String,
    /// Hash of the operation (its hand edits left out), its tool and its setup (operations left
    /// out): what the strategy's toolpath depends on.
    key: u64,
    /// The same without the operations that only make the stock it starts from ([`own_key`]),
    /// and that stock as it was read ([`stock_read`]; `None` for one that reads none, or could
    /// not): while both are the same the toolpath would come out the same, so a change to an
    /// earlier operation that leaves the same stock (its feed, its speed) takes this one again.
    own: Option<u64>,
    stock: Option<u64>,
    /// What else it was made from, when it reads that stock: how a stock that did change may
    /// still leave this toolpath, or most of the work in it, as it is.
    from: Option<Arc<StockFrom>>,
    /// A 3D finishing toolpath before its plunges were fed down to the stock, with the bodies it
    /// read: on another stock only the feeding is done again, while every hole it asked about is
    /// as full or as empty as it was.
    /// Kept for the operation's newest toolpath alone.
    unfed: Option<Arc<Unfed>>,
    /// Hash of the operation's hand edits: what the edited toolpath also depends on.
    edits: u64,
    /// The strategy's own toolpath, before the hand edits: a change of edits alone runs them
    /// again on it without making it again.
    raw: Arc<Toolpath>,
    /// The bodies read, with the shapes they had.
    bodies: Vec<(String, Body)>,
    /// What its picks, and those of the toolpaths and setups it reads, named then.
    picks: Picks,
    /// What it was last found current at.
    checked: Option<Checked>,
    toolpath: Arc<Toolpath>,
    stats: ToolpathStats,
    /// What its moves add up to, as the setup sheet reads them.
    motion: solidcraft_cam_sheet::motion::Motion,
    /// The tool stands along the setup's Z all through it ([`stands_upright`]).
    upright: bool,
    paths: Arc<Vec<DisplayPath>>,
    axis: Option<(Vec3, Vec3)>,
    findings: Arc<Vec<ShownFinding>>,
    /// Made for an open form's unsaved values (a draft), not for the saved operation.
    draft: bool,
}

/// What a toolpath that reads the stock before it was made from, besides what [`own_key`] names.
struct StockFrom {
    /// The operation with its heights worked out, the setup as the strategy was given it, the
    /// note on its stock and the operations before it that were left out ([`inputs_of`]).
    inputs: super::manufacture_surface::Digest,
    /// What it asked of the stock and was told; `None` when that was not written down.
    asked: Option<super::manufacture_surface::Asked>,
}

/// A 3D finishing toolpath before [`feed_finishing`], the bodies it read, and what it asked of the
/// stock till then (which holes it passes over because they are not drilled yet).
type Unfed = (Toolpath, Vec<String>, super::manufacture_surface::Asked);

/// The moves kept in [`Entry::unfed`] for every open design together (some 100 MB): past it the
/// oldest are let go, and those operations are made again whole.
const MOST_UNFED: usize = 1_000_000;

/// Lets go of the oldest unfed toolpaths past [`MOST_UNFED`] moves.
fn trim_unfed(kept: &mut [Entry], most: usize) {
    let mut moves = 0;
    for e in kept.iter_mut().rev() {
        moves += e.unfed.as_ref().map_or(0, |u| u.0.moves.len());
        if moves > most {
            e.unfed = None;
        }
    }
}

/// What [`strategy_toolpath`] read of the stock before the operation, to be kept with its toolpath.
#[derive(Default)]
struct StockUse {
    /// [`stock_read`].
    stock: Option<u64>,
    from: Option<Arc<StockFrom>>,
    unfed: Option<Arc<Unfed>>,
}

/// Whether `s` is a draft's scratch session: its revision counted down from `u64::MAX` by
/// [`begin_generate_draft`] ([`DRAFT_REVISION`]), far above any design's.
fn is_draft(s: &Session) -> bool {
    s.doc_revision() > u64::MAX / 2
}

fn operation_of<'a>(s: &'a Session, op_id: &str) -> Option<&'a Operation> {
    let (si, oi) = s.doc.manufacture.find_operation(op_id)?;
    s.doc.manufacture.setups.get(si)?.operations.get(oi)
}

/// The strategies' own toolpaths kept that are current in the design `s` as it stands, each with its
/// operation and the bodies it was made from: what a job file keeps ([`super::manufacture_saved_toolpaths`]).
/// One with no moves, or read from the design anyway (imported, typed by hand), is made again as fast.
pub(super) fn made_for_saving(s: &Session, st: &ModelState) -> Vec<(String, Arc<Toolpath>, Vec<(String, Body)>)> {
    if is_draft(s) {
        return Vec::new();
    }
    let files = Files::now(s);
    // The keys first, which take the time: the window waits for the store on every repaint.
    let ours = |e: &&Entry| e.session == s.uid && !e.raw.moves.is_empty();
    let operations: std::collections::BTreeSet<String> = store().iter().filter(ours).map(|e| e.operation.clone()).collect();
    let operations: Vec<String> = operations.into_iter().filter(|op| operation_of(s, op).is_some_and(|o| !is_in_the_design(o))).collect();
    for op in &operations {
        key_kept(s, op, &files);
    }
    let mut kept = store();
    let mut out: Vec<(String, Arc<Toolpath>, Vec<(String, Body)>)> = Vec::new();
    for e in kept.iter_mut().rev().filter(|e| e.session == s.uid && !e.raw.moves.is_empty()) {
        if out.iter().any(|(op, ..)| *op == e.operation) || !operations.contains(&e.operation) {
            continue;
        }
        if current(s, Some(st), e, &files) {
            out.push((e.operation.clone(), e.raw.clone(), e.bodies.clone()));
        }
    }
    out
}

/// Whether `o`'s moves are read from the design itself: typed by hand, or imported.
pub(super) fn is_in_the_design(o: &Operation) -> bool {
    solidcraft_doc::manufacture::is_manual_nc(o) || solidcraft_doc::manufacture_locked::locked_of(&o.kind).is_some()
}

/// The bodies the toolpath kept for `op` was made from (tests).
#[cfg(test)]
pub(super) fn bodies_read_by(s: &Session, op: &str) -> Vec<String> {
    let kept = store();
    kept.iter().rev().find(|e| e.session == s.uid && e.operation == op).map(|e| e.bodies.iter().map(|(n, _)| n.clone()).collect()).unwrap_or_default()
}

/// Toolpaths kept, for every open design together ([`status::make_room`]). The tests share one
/// store and close no design, so theirs has room for all of them.
const MAX_KEPT: usize = if cfg!(test) { 1 << 14 } else { 256 };

static STORE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// The next [`Entry::made`].
static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How often [`STORE`] has changed: counted while it is held, so what was worked out from it is
/// known to be still so ([`status`]).
static STORE_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn store() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
thread_local! {
    /// How many keys this thread worked out (tests).
    pub(crate) static KEYS_WORKED_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What an operation's toolpath depends on, besides the bodies' shapes.
pub(crate) fn key_of(s: &Session, op_id: &str) -> Option<(u64, String)> {
    key_in(s, &s.doc.manufacture, op_id, stamps_now(s).as_deref())
}

/// [`key_of`] in the program `mfg` (the design's, or one with an open form's draft in it).
fn key_in(s: &Session, mfg: &solidcraft_doc::manufacture::Manufacture, op_id: &str, files: Option<&Stamps>) -> Option<(u64, String)> {
    key_with(s, mfg, op_id, true, files)
}

/// [`key_of`] with the operations before it that only make the stock it starts from left out:
/// with that stock itself ([`stock_read`]) it names everything the toolpath is made from.
fn own_key(s: &Session, op_id: &str) -> Option<u64> {
    key_with(s, &s.doc.manufacture, op_id, false, stamps_now(s).as_deref()).map(|(k, _)| k)
}

/// `op` with only what its strategy's toolpath is made from: its hand edits left out, and what
/// cuts nothing: what it is called, its note to the operator, the math its numbers came from, and which of its speeds the shop's table filled in. A new
/// operation's form makes its toolpath before it has a name ([`adopt_draft`]).
fn what_it_cuts(op: &Operation) -> Operation {
    let mut op = op.clone();
    op.edits.clear();
    op.id.clear();
    op.name.clear();
    op.note.clear();
    op.formulas.clear();
    op.auto.clear();
    op.same_size = None;
    op.preset = None;
    op.feeds_source = Default::default();
    op.feeds_filled.clear();
    op.copy_of = None;
    // Whether it may be made at all, not what it cuts.
    op.pasted = op.pasted.filter(|p| p.no_picks).map(|_| solidcraft_doc::manufacture::model::Pasted { no_picks: true, ..Default::default() });
    op
}

/// `setup` with only what its toolpaths depend on besides its operations: its name cuts nothing, so
/// OP50 becoming OP50-2 (`cam.setup.next_part`), or any new name, leaves them all current. The line
/// that a piece came over without its change by hand holds another setup's name, and cuts nothing
/// either. Nor does which component of the design shows its stock: the stock itself is here.
pub(super) fn without_name(setup: &Setup) -> Setup {
    let findings = setup.findings.iter().filter(|f| !matches!(f, SetupFinding::PieceNotCopied { .. })).cloned().collect();
    Setup { name: String::new(), operations: Vec::new(), findings, stock_piece: None, copy_of: None, ..setup.clone() }
}

/// [`without_name`] less what no toolpath reads either, for `op` in it, or with none for what its
/// operations leave of the stock: its op number (engraved text may hold it), the material (speeds
/// and feeds are filled into each operation when it is picked), where its zero stands on the
/// machine, how its stock was sized, and the setup it was made from. The work offset's number is
/// read by a probe and a Manual NC line, and names each of several vises (George, 2026-12-31:
/// "keep track of changes that don't actually need the generation to change"). A value worked out
/// while a toolpath is made that reads one of these has to put it back.
fn read_by_moves(setup: &Setup, op: Option<&Operation>) -> Setup {
    let mut setup = without_name(setup);
    let strategy = op.and_then(|o| o.kind.strategy());
    if !matches!(strategy, Some(Strategy::Engrave(_))) {
        setup.op_number = None;
    }
    // A line about one of several vises may call it by its offset.
    let named = setup.runs().len() > 1 || op.is_some_and(is_probing) || matches!(strategy, Some(Strategy::ManualNc(_)));
    if !named {
        setup.wcs.offset = Default::default();
    }
    (setup.material, setup.material_text, setup.stock_rule, setup.made_by, setup.offset_place) = (None, None, None, None, None);
    for run in &mut setup.run_on {
        run.offset_place = None;
    }
    setup
}

/// Operation `op_id`'s own values, its tool's and its setup's, as one number: nothing of the
/// operations before it.
fn own_values(s: &Session, op_id: &str) -> Option<u64> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id)?;
    let setup = mfg.setups.get(si)?;
    let op = setup.operations.get(oi)?;
    let tool = mfg.tool(&op.tool).map(|t| solidcraft_doc::manufacture::model::Tool { source: None, ..t.clone() });
    let mut h = DefaultHasher::new();
    serde_json::to_string(&(what_it_cuts(op), tool, read_by_moves(setup, Some(op)))).ok()?.hash(&mut h);
    Some(h.finish())
}

/// The key of operation `op_id`, with (`stock_ops`) or without the operations that make its stock;
/// `files`: the fixture library's files as read.
fn key_with(
    s: &Session,
    mfg: &solidcraft_doc::manufacture::Manufacture,
    op_id: &str,
    stock_ops: bool,
    files: Option<&Stamps>,
) -> Option<(u64, String)> {
    #[cfg(test)]
    KEYS_WORKED_OUT.with(|n| n.set(n.get() + 1));
    let mut h = DefaultHasher::new();
    let setup = feed_key(s, mfg, op_id, (stock_ops, false), files, &mut h)?;
    Some((h.finish(), setup))
}

/// Gives `h` everything [`key_with`]'s key is made of, and answers the operation's setup. `lasting`:
/// for a number that has to be the same in another run of the app, so nothing that is only this
/// run's goes in it.
pub(super) fn feed_key<H: Hasher>(
    s: &Session,
    mfg: &solidcraft_doc::manufacture::Manufacture,
    op_id: &str,
    (stock_ops, lasting): (bool, bool),
    files: Option<&Stamps>,
    h: &mut H,
) -> Option<String> {
    let (si, oi) = mfg.find_operation(op_id)?;
    let setup = mfg.setups.get(si)?;
    let op = setup.operations.get(oi)?;
    // The tool's library link (and its copy of the master) cuts nothing: linking, sending to the
    // library or relinking leaves the toolpath current; taking the master's settings does not.
    let tool = mfg.tool(&op.tool).map(|t| solidcraft_doc::manufacture::model::Tool { source: None, ..t.clone() });
    let mut bare = read_by_moves(setup, Some(op));
    // One with its own clearance to fixtures doesn't follow the setup's, unless it reads what
    // earlier ones left: those may follow it. (Rest roughing's setups are hashed whole below.)
    if op.fixture_avoid.is_some() && !reads_earlier(setup, oi) {
        bare.fixture_avoid = None;
    }
    let op = what_it_cuts(op);
    serde_json::to_string(&op).ok()?.hash(h);
    serde_json::to_string(&tool).ok()?.hash(h);
    serde_json::to_string(&bare).ok()?.hash(h);
    // The machine's spindle, as the toolpath is kept off things by it (which machine is hashed above).
    if super::manufacture_surface::minds_spindle(&op) {
        let machine = super::manufacture_surface::machine_of(mfg, setup);
        format!("{:?}", machine.map(super::manufacture_stock_check::spindle_of)).hash(h);
    }
    // Rest roughing also depends on every operation before it in the setups it starts from.
    for k in rest_chain(mfg, si, oi).iter().flatten() {
        let su = mfg.setups.get(*k)?;
        let ops = if *k == si { su.operations.get(..oi)? } else { &su.operations[..] };
        serde_json::to_string(&read_by_moves(su, None)).ok()?.hash(h);
        for o in ops.iter().filter(|_| stock_ops) {
            serde_json::to_string(&o.without_note()).ok()?.hash(h);
            serde_json::to_string(&mfg.tool(&o.tool)).ok()?.hash(h);
        }
    }
    // A zero taken from an earlier setup's: that setup's zero as it stands (Verify Vera on #630).
    for named in super::manufacture_zero::setups_named(setup.zero_from.as_deref().unwrap_or_default()) {
        serde_json::to_string(&mfg.setup(named).map(|o| o.wcs.origin)).ok()?.hash(h);
    }
    // What it reads of earlier operations (an inside bore, the holes they left): every earlier
    // operation and its tool, and the whole of each setup its stock comes from: more than it
    // reads, never less. Speeds and feeds move none of their holes.
    if reads_earlier(setup, oi) {
        let slow = |o: &Operation| Operation { spindle_rpm: 0.0, cutting_feed: 0.0, plunge_feed: 0.0, note: String::new(), ..o.clone() };
        for before in setups_before(mfg, setup) {
            serde_json::to_string(&read_by_moves(before, None)).ok()?.hash(h);
            for earlier in &before.operations {
                serde_json::to_string(&slow(earlier)).ok()?.hash(h);
                serde_json::to_string(&mfg.tool(&earlier.tool)).ok()?.hash(h);
            }
        }
        for earlier in setup.operations.iter().take(oi) {
            serde_json::to_string(&slow(earlier)).ok()?.hash(h);
            serde_json::to_string(&mfg.tool(&earlier.tool)).ok()?.hash(h);
        }
    }
    // An imported toolpath also depends on its stored moves being there (their content is named by
    // the operation's checksum).
    if let Some(l) = solidcraft_doc::manufacture_locked::locked_of(&op.kind) {
        solidcraft_doc::manufacture_locked::key(&l.moves).and_then(|k| s.doc.plugin_data.get(&k)).map(|b| b.len()).hash(h);
    }
    if lasting {
        // What can't be read has no lasting number.
        for print in [super::manufacture_scribe::curve_print(s, &op), super::manufacture_trace::sketch_print(s, &op)].into_iter().flatten() {
            print?.hash(h);
        }
    } else {
        super::manufacture_scribe::curve_key(s, &op).hash(h);
        super::manufacture_trace::sketch_key(s, &op).hash(h);
    }
    // A tool break check reads the tool of the operation before it.
    if is_break_check(&op) {
        let before = tool_before(mfg, setup, oi);
        before.hash(h);
        serde_json::to_string(&before.and_then(|t| mfg.tool(t))).ok()?.hash(h);
    }
    // The library fixtures it keeps out of: what the library says of them and the model files as
    // they were read (the setup and the operation's frame are hashed above; the design's fixture
    // bodies are among the bodies read).
    if !setup.workholding.is_empty()
        && let Some(frame) = super::manufacture_fixture_keepout::wcs_to_operation(&op)
    {
        let folder = folder_of(s, files);
        // A jaw a probe touches or passes stands where the stock's box puts it, also for stock from
        // an earlier setup or a body, which the setup's own text doesn't tell (Verify Vera).
        let probing = matches!(&op.kind, OperationKind::ThreeAxis(Strategy::Probe(_)) | OperationKind::Positional { strategy: Strategy::Probe(_), .. });
        // So does a height measured from what holds the part.
        let placed = probing || super::manufacture_height_levels::from_fixtures(&op);
        let stock_box = if placed { fixture_stock_box(s, setup) } else { None };
        let setup = &*super::manufacture_stock_joint::follow(s, setup);
        // Both or neither: there are files whenever a folder is set and a setup holds a fixture.
        super::manufacture_fixture_keepout::fixture_keepout_key_from(setup, folder.zip(files), stock_box, &frame).hash(h);
    }
    // A rebuilt operation's kept compare names its original and the original's tool, so its
    // findings change with them.
    if let Some(id) = op.imported.as_ref().and_then(|i| i.original.as_deref()) {
        let original = setup.operations.iter().find(|o| o.id == id);
        serde_json::to_string(&original).ok()?.hash(h);
        serde_json::to_string(&original.and_then(|o| mfg.tool(&o.tool))).ok()?.hash(h);
    }
    Some(setup.id.clone())
}

/// Whether `strategy` is a 2D contour that steps in to its edge over several roughing passes,
/// which are cut only where the stock before it stands (`cam-toolpath`'s
/// `contour_passes_around`), or a face inside a picked outline, which goes over what is cut away.
fn trims_to_stock(strategy: &Strategy) -> bool {
    match strategy {
        Strategy::Contour2d { stepovers, .. } => *stepovers > 1,
        Strategy::Face { outline, boundary, .. } => !outline.is_empty() || boundary.is_some(),
        _ => false,
    }
}

/// Whether `strategy` comes down over a hole or boss whose own top may still be under material (a
/// counterbore not cut yet): it reads the stock the operations before it left there
/// ([`start_over_stock`]).
fn starts_over_stock(strategy: &Strategy) -> bool {
    matches!(strategy, Strategy::Drill { .. } | Strategy::ThreadMill { .. } | Strategy::Bore { .. })
}

/// For a rest-roughing operation (`oi` of setup `si`), or a 3D finishing one (Parallel, Steep
/// and shallow, 3D Contour: their plunges feed from above the stock left, see
/// [`super::manufacture_surface::feed_into_stock`]) or a 2D contour of several roughing passes
/// ([`trims_to_stock`]: they are cut only where stock is left) or one that comes down over holes
/// ([`starts_over_stock`]) or a 2D one whose heights raw stock may stand over
/// ([`super::manufacture_over_stock`]), the setups whose operations make the stock
/// it starts from, first to run first: its own, and before it each setup whose leftover stock
/// that one starts from. `None` for any other operation.
fn rest_chain(mfg: &solidcraft_doc::manufacture::Manufacture, si: usize, oi: usize) -> Option<Vec<usize>> {
    let op = mfg.setups.get(si)?.operations.get(oi)?;
    let (rest, finish) = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => (
            matches!(st, Strategy::Adaptive3d { rest: true, .. }),
            matches!(
                st,
                Strategy::Parallel3d { .. }
                    | Strategy::Flow3d { .. }
                    | Strategy::Blend3d { .. }
                    | Strategy::SteepShallow3d { .. }
                    | Strategy::Contour3d { .. }
            ) || trims_to_stock(st)
                || starts_over_stock(st)
                || super::manufacture_over_stock::reads_stock(mfg, si, oi),
        ),
        OperationKind::MultiAxis(_) => (false, false),
    };
    if !rest && !finish {
        return None;
    }
    // The first operation to cut in a setup cut from its own stock has nothing before it to rest from:
    // it roughs plainly, so it can come in from outside the stock (George, 2026-12-09: "we want
    // to avoid these little circles when it is open"; the form turns rest on for every new 3D
    // Adaptive). Any other reads the setup's own stock, and so does one whose stock is a body: a
    // predrilled block or a cored casting has holes in it already (one that is a plain box is
    // roughed as a box, see [`box_body`]).
    if rest && nothing_cut_before(mfg, si, oi) && !matches!(mfg.setups.get(si).map(|su| &su.stock), Some(Stock::FromSetup { .. } | Stock::Body { .. })) {
        return None;
    }
    Some(stock_chain(mfg, si))
}

/// Whether nothing before operation `oi` of setup `si` cuts there: it comes first, or only after
/// ones that are off, that probe, or that hold typed lines, a stop or a tool check.
fn nothing_cut_before(mfg: &solidcraft_doc::manufacture::Manufacture, si: usize, oi: usize) -> bool {
    let before = mfg.setups.get(si).and_then(|su| su.operations.get(..oi)).unwrap_or_default();
    before.iter().all(|o| o.suppressed || is_probe_op(mfg, o) || matches!(strategy_of(o), Some(Strategy::ManualNc(_))))
}

/// Whether the setup's stock is one body that is a plain box square to the setup's axes: every
/// face of it is flat and lies on a side of the box around it. Judged on the exact faces; a mesh,
/// or a body that can't be measured, is not one.
fn box_body(st: &ModelState, setup: &Setup) -> bool {
    if !matches!(setup.stock, Stock::Body { .. }) {
        return false;
    }
    let bodies = setup.stock.bodies();
    let [name] = bodies.as_slice() else { return false };
    let (Some(b), Ok(frame)) = (st.body(name), Frame::of_wcs(&setup.wcs)) else { return false };
    let Ok((lo, hi)) = super::manufacture::body_box_in_wcs(&b.body, &setup.wcs) else { return false };
    let axes = [frame.x, frame.y, frame.z];
    let near = b.body.tolerance().max(1e-6);
    let on_a_side = |face: usize| {
        let Some(FaceSurface::Plane { normal, point }) = true_shape::face_surface(&b.body, face) else { return false };
        let (n, p) = (arr(normal.vec()), frame.point_in(arr(point)));
        (0..3).any(|k| dot(n, axes[k]).abs() > 1.0 - 1e-9 && ((p[k] - lo[k]).abs() <= near || (p[k] - hi[k]).abs() <= near))
    };
    let faces = b.body.face_count();
    !b.body.is_mesh() && faces > 0 && (0..faces).all(on_a_side)
}

/// The setups whose operations make setup `si`'s stock, first to run first: itself, and before it
/// each setup whose leftover stock that one starts from.
fn stock_chain(mfg: &solidcraft_doc::manufacture::Manufacture, si: usize) -> Vec<usize> {
    let mut chain = vec![si];
    let mut k = si;
    while let Some(Stock::FromSetup { setup: earlier, .. }) = mfg.setups.get(k).map(|su| &su.stock) {
        // Only a setup that runs earlier, each once: a loop of setups is a broken design.
        match mfg.setups.iter().position(|su| su.id == *earlier) {
            Some(j) if j < k && !chain.contains(&j) => {
                chain.push(j);
                k = j;
            }
            _ => break,
        }
    }
    chain.reverse();
    chain
}

/// The setup whose own stock the setups of `chain` (first to run first) cut, or `None` when a face
/// was sawn by hand between two of them: such a face is as rough as the blank's.
fn blank_setup<'a>(mfg: &'a solidcraft_doc::manufacture::Manufacture, chain: &[usize]) -> Option<&'a Setup> {
    let sawn = |k: &usize| matches!(mfg.setups.get(*k).map(|su| &su.stock), Some(Stock::FromSetup { cuts, .. }) if !cuts.is_empty());
    if chain.iter().any(sawn) {
        return None;
    }
    mfg.setups.get(*chain.first()?)
}

/// One setup's operations as a [`KeptStock`] holds them: id, tool as text, toolpath.
type SimulatedRuns = Vec<(String, String, Arc<Toolpath>)>;

/// One answer of [`stock_before`] kept: everything it was made from, and each setup's stock at
/// its end.
struct KeptStock {
    session: u64,
    /// The setup the stock is before an operation of.
    setup: String,
    /// What the stock reads of each setup of the chain ([`setup_of_stock`]), as text.
    setups: Vec<String>,
    /// The stock bodies read, with the shapes they had.
    bodies: Vec<(String, Body)>,
    /// Per setup of the chain, each operation simulated: its id, its tool as text, its toolpath.
    runs: Vec<SimulatedRuns>,
    skipped: Vec<(String, String)>,
    options: ProcessOptions,
    ends: Arc<ProcessEnds>,
    /// The memory the stocks of `ends` hold.
    bytes: usize,
}

impl KeptStock {
    /// How many operations it simulated.
    fn ran(&self) -> usize {
        self.runs.iter().map(Vec::len).sum()
    }

    /// Whether it was made as `now` asks, its own setups' spindles alone compared: a chain gone on
    /// from it has those of the setups after it too.
    fn same_options(&self, now: &ProcessOptions) -> bool {
        let rest = |o: &ProcessOptions| ProcessOptions { spindles: Default::default(), ..o.clone() };
        rest(&self.options) == rest(now) && self.ends.setups.iter().all(|e| self.options.spindles.get(&e.setup) == now.spindles.get(&e.setup))
    }

    /// Whether it is the start of a job of `setups`, `shapes` and `runs`, exactly: its setups
    /// the first of them, each whole and the same; its stock bodies the first of them, the same
    /// shapes; every operation it simulated the same (id, tool, toolpath), all of each setup's
    /// but its last one's, where it may have stopped earlier. Then the stock it ends with is the
    /// stock a run of the whole job has at that point (`cam_sim::run_from`).
    fn starts(&self, setups: &[String], shapes: &[(String, Body)], runs: &[Vec<(String, String, Arc<Toolpath>)>]) -> bool {
        let same = |was: &[(String, String, Arc<Toolpath>)], is: &[(String, String, Arc<Toolpath>)]| {
            was.iter().zip(is).all(|((a, ta, pa), (b, tb, pb))| a == b && ta == tb && same_cut(pa, pb))
        };
        !self.runs.is_empty()
            && self.runs.len() == self.setups.len()
            && self.setups.len() <= setups.len()
            && self.runs.len() <= runs.len()
            && self.setups.iter().zip(setups).all(|(a, b)| a == b)
            && self.bodies.len() <= shapes.len()
            && self.bodies.iter().zip(shapes).all(|((a, was), (b, is))| a == b && same_part(is, was))
            && self.runs.iter().zip(runs).enumerate().all(|(i, (was, is))| {
                let last = i + 1 == self.runs.len();
                (if last { was.len() <= is.len() } else { was.len() == is.len() }) && same(was, is)
            })
    }
}

impl KeptStock {
    /// Whether it ran all of a job of `setups`, `shapes` and `runs`, whatever it went on to after:
    /// the same setups, stock bodies and operations first, every one of each setup's. Then its
    /// stock after the last of those setups is the one that job leaves.
    fn ran_all_of(&self, setups: &[String], shapes: &[(String, Body)], runs: &[SimulatedRuns]) -> bool {
        !setups.is_empty()
            && setups.len() == runs.len()
            && self.setups.get(..setups.len()) == Some(setups)
            && self.bodies.len() >= shapes.len()
            && self.bodies.iter().zip(shapes).all(|((a, was), (b, is))| a == b && same_part(is, was))
            && self.runs.get(..runs.len()).is_some_and(|was| {
                was.iter().zip(runs).all(|(was, is)| {
                    was.len() == is.len() && was.iter().zip(is).all(|((a, ta, pa), (b, tb, pb))| a == b && ta == tb && same_cut(pa, pb))
                })
            })
    }
}

/// Said where rest roughing can't tell the walls an earlier tool finished
/// ([`super::manufacture_surface::StockLeft::tells_walls`]).
const WALLS_AGAIN: &str = "Finished walls are gone round again: the stock can't be read finely enough there to tell them from stock left on them";

/// The most stocks kept for one design (each is one in-process stock for every setup of its
/// chain).
const MAX_KEPT_STOCKS: usize = 24;

/// The memory the kept stocks may hold: of one design, and of every open design together. A job of
/// many operations that read the stock keeps the stock before each, so a change that leaves a
/// stock as it was has nothing to cut again.
const MOST_KEPT_BYTES: [usize; 2] = if cfg!(target_arch = "wasm32") { [64 << 20, 128 << 20] } else { [256 << 20, 512 << 20] };

/// Lets go of the stocks used longest ago: those of `session`, the design being worked on, past
/// `most` of them or while they hold over `design` bytes, then, while every design's together hold
/// over `all`, the other designs' and last its own. The one it used last always stays.
fn trim_stocks(kept: &mut Vec<KeptStock>, session: u64, most: usize, [design, all]: [usize; 2]) {
    loop {
        let mine = kept.iter().filter(|e| e.session == session).count();
        let bytes = |own_only: bool| kept.iter().filter(|e| !own_only || e.session == session).map(|e| e.bytes).sum::<usize>();
        let of = |own: bool| kept.iter().position(|e| (e.session == session) == own);
        // A finer one first ([`stock_before_on`]): made again it only takes time.
        let finer = kept.iter().position(|e| e.session == session && e.options.cell.is_some());
        let own = || finer.or_else(|| of(true)).filter(|_| mine > 1);
        let oldest = if mine > most || bytes(true) > design { own() } else { None };
        let oldest = oldest.or_else(|| if bytes(false) > all { of(false).or_else(own) } else { None });
        let Some(oldest) = oldest else { return };
        kept.remove(oldest);
    }
}

/// The in-process stocks rest roughing last read, newest last: an operation generated again with
/// nothing before it changed (every value of its own form that is tried) reads the same stock
/// without the earlier operations being simulated again. In memory only, never in the design.
static STOCKS: Mutex<Vec<KeptStock>> = Mutex::new(Vec::new());

fn stocks() -> std::sync::MutexGuard<'static, Vec<KeptStock>> {
    held(&STOCKS)
}

fn held(stocks: &Mutex<Vec<KeptStock>>) -> std::sync::MutexGuard<'_, Vec<KeptStock>> {
    stocks.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The stocks last cut for the view ([`shown_stocks`]), newest last: the closest picture of the
/// stock, so another copy than [`STOCKS`].
static SHOWN_STOCKS: Mutex<Vec<KeptStock>> = Mutex::new(Vec::new());

/// The most memory [`SHOWN_STOCKS`] hold, as [`MOST_KEPT_BYTES`].
const MOST_SHOWN_BYTES: [usize; 2] = if cfg!(target_arch = "wasm32") { [48 << 20, 64 << 20] } else { [192 << 20, 256 << 20] };

/// Whether two toolpaths cut the same: the very same one, or equal but for what no simulation
/// reads (feeds, speeds, notes).
fn same_cut(a: &Arc<Toolpath>, b: &Arc<Toolpath>) -> bool {
    Arc::ptr_eq(a, b) || solidcraft_cam_sim::same_cut(a, b)
}

/// The conservative in-process stock after the operations before `oi` of setup `si` (those of
/// the setups in `chain` before it whole), made from their toolpaths, and the operations left out
/// because they could not be made (name, why).
///
/// The stock is kept ([`STOCKS`]) and handed out again only while everything it was made from is
/// the same: the chain's setups whole (their operations aside), the stock bodies' shapes, every
/// operation simulated with its tool and its toolpath move for move, those left out, and the
/// simulation's options. Failing that, a kept stock that is exactly the start of this job
/// ([`KeptStock::starts`], same options) is gone on from, so only the operations after it are
/// simulated. Anything else simulates again from the start.
fn stock_before(
    s: &Session,
    st: &ModelState,
    chain: &[usize],
    si: usize,
    oi: usize,
    stop: Stop<'_>,
) -> std::result::Result<(Arc<ProcessEnds>, Vec<(String, String)>), String> {
    stock_before_on(s, st, chain, si, oi, None, stop)
}

#[cfg(test)]
thread_local! {
    /// Has every finer stock refused on this thread.
    static FINER_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`stock_before`] on a grid of `cell` mm (`None`: the usual one).
fn stock_before_on(
    s: &Session,
    st: &ModelState,
    chain: &[usize],
    si: usize,
    oi: usize,
    cell: Option<f64>,
    stop: Stop<'_>,
) -> std::result::Result<(Arc<ProcessEnds>, Vec<(String, String)>), String> {
    #[cfg(test)]
    if cell.is_some() && FINER_REFUSED.with(std::cell::Cell::get) {
        return Err("refused for a test".into());
    }
    let asked = s.doc.manufacture.setups.get(si).ok_or("the setup is not in the program")?.id.clone();
    let (made, skipped) = runs_before(s, st, chain, si, oi, stop)?;
    stock_of(s, st, chain, &asked, &made, &skipped, cell, stop).map(|ends| (ends, skipped))
}

/// The toolpaths [`stock_before`] simulates, each made now when it has none, and the operations
/// left out because they could not be made (name, why). Errs only when `stop` stopped it.
#[allow(clippy::type_complexity)]
fn runs_before<'a>(
    s: &'a Session,
    st: &ModelState,
    chain: &[usize],
    si: usize,
    oi: usize,
    stop: Stop<'_>,
) -> std::result::Result<(Vec<(usize, Vec<CurrentRun<'a>>)>, Vec<(String, String)>), String> {
    let mfg = &s.doc.manufacture;
    let mut skipped = Vec::new();
    let mut made = Vec::new();
    for &k in chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let ops = if k == si { su.operations.get(..oi).unwrap_or_default() } else { &su.operations[..] };
        let mut runs = Vec::new();
        for o in ops.iter().filter(|o| !o.suppressed) {
            // Typed lines, a stop or a tool check: nothing to simulate, and nothing left out.
            if matches!(strategy_of(o), Some(Strategy::ManualNc(_))) {
                continue;
            }
            // One that can't be made counts as cutting nothing: the stock is then more than is
            // there, still a superset, so the rest toolpath stays safe and says so.
            let Some(tool) = mfg.tool(&o.tool) else {
                leave_out(&mut skipped, o, format!("its tool {:?} is not in the program", o.tool));
                continue;
            };
            match toolpath_with(s, st, &o.id, only_flag(stop)) {
                // Generate never refuses: one it could not make is an empty toolpath saying why,
                // and it is skipped the same way.
                Ok((t, _, _)) => match super::manufacture_output::why_not_made(s, &t) {
                    Some(why) => leave_out(&mut skipped, o, why),
                    None => runs.push((t, tool, o.id.as_str())),
                },
                Err(_) if stopped(stop) => return Err(STOPPED.into()),
                Err(e) => leave_out(&mut skipped, o, e),
            }
        }
        made.push((k, runs));
    }
    Ok((made, skipped))
}

/// [`stock_before`] operation `oi` of `setup`, for a toolpath that is made again whenever an
/// operation before it changes ([`reads_earlier`]).
#[allow(clippy::type_complexity)]
pub(super) fn stock_before_operation(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    stop: Stop<'_>,
) -> std::result::Result<(Arc<ProcessEnds>, Vec<(String, String)>), String> {
    let mfg = &s.doc.manufacture;
    let si = mfg.setups.iter().position(|x| x.id == setup.id).ok_or("the setup is not in the program")?;
    stock_before(s, st, &stock_chain(mfg, si), si, oi, only_flag(stop))
}

/// What the toolpaths before operation `oi` of `setup` leave of a block of solid material, its
/// sides along those of the first stock its own comes from, on a grid of `cell` mm, and that grid:
/// wider when there would be more than `most` columns. `corners` are what the block holds for a
/// grid (design coordinates). Small, so the grid can be far finer than the whole stock's; and each
/// column is cut where its middle is, so a wall reads within half a cell of where it was cut, not
/// up to a skin fuller. Shows what a cutter did there, not what stock there was.
///
/// # Errors
/// The simulation's refusal, or [`STOPPED`].
pub(super) fn block_before_operation(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    corners: &dyn Fn(f64) -> Vec<[f64; 3]>,
    (cell, most): (f64, f64),
    stop: Stop<'_>,
) -> std::result::Result<(ProcessEnds, f64), String> {
    let mfg = &s.doc.manufacture;
    let si = mfg.setups.iter().position(|x| x.id == setup.id).ok_or("the setup is not in the program")?;
    let chain = stock_chain(mfg, si);
    let (made, _) = runs_before(s, st, &chain, si, oi, only_flag(stop))?;
    let mut first = chain.first().and_then(|k| mfg.setups.get(*k)).ok_or("the setup is not in the program")?.clone();
    let into = Frame::new(first.wcs.origin, first.wcs.x_axis, first.wcs.z_axis)?;
    let mut cell = cell;
    let (min, max) = loop {
        let (min, max) = box_round(corners(cell).into_iter().map(|c| into.point_in(c)));
        // The columns stand along the first setup's Z, whichever way the block's long side goes.
        let columns = (max[0] - min[0]) / cell * ((max[1] - min[1]) / cell);
        if columns.is_nan() || columns <= most {
            break (min, max);
        }
        cell *= 1.01 * (columns / most).sqrt();
    };
    first.operations.clear();
    // A hair smaller: a block a whole number of cells wide but for the last digit got a column more,
    // which put the first one's middle on the wall itself, and a tool that only met the wall was
    // said to cut into it.
    let hair = 1e-6 * cell;
    let (min, max) = (min.map(|x| x + hair), max.map(|x| x - hair));
    first.stock = Stock::Box { min, max, tenon: None };
    let block: Vec<[f64; 3]> = box_corners(min, max).map(|c| into.point_out(c)).collect();
    let near: Vec<Vec<Arc<Toolpath>>> = made
        .iter()
        .filter_map(|(k, runs)| {
            let wcs = &mfg.setups.get(*k)?.wcs;
            Some(runs.iter().map(|(t, tool, _)| near_block(t, tool, wcs, &block, cell)).collect())
        })
        .collect();
    let setups: Vec<SetupRun<'_>> = made
        .iter()
        .zip(&near)
        .filter_map(|((k, runs), near)| {
            let own = mfg.setups.get(*k)?;
            let setup = if own.id == first.id { &first } else { own };
            Some(SetupRun { setup, operations: runs.iter().zip(near).map(|((_, tool, _), t)| OperationRun { toolpath: t, tool }).collect() })
        })
        .collect();
    let options = ProcessOptions { cell: Some(cell), ..ProcessOptions::default() };
    let ends = solidcraft_cam_sim::run_ends(&setups, &[], &options, &|| stopped(stop));
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    ends.map(|ends| (ends, cell)).map_err(|e| e.to_string())
}

/// The box round `points`, its low and high corners.
fn box_round(points: impl IntoIterator<Item = [f64; 3]>) -> ([f64; 3], [f64; 3]) {
    points.into_iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(low, high), p| {
        (std::array::from_fn(|i| low[i].min(p[i])), std::array::from_fn(|i| high[i].max(p[i])))
    })
}

/// The eight corners of a box.
fn box_corners(low: [f64; 3], high: [f64; 3]) -> impl Iterator<Item = [f64; 3]> {
    (0..8).map(move |k| std::array::from_fn(|i| if k >> i & 1 == 0 { low[i] } else { high[i] }))
}

/// `t` (of a setup at `wcs`) without the moves whose tool stays clear of the block with the corners
/// `block` (design coordinates): what it cuts of that block, and on a grid of `cell` mm, is the
/// same. After a long 3D toolpath this is what a look at one spot costs.
fn near_block(t: &Arc<Toolpath>, tool: &Tool, wcs: &Wcs, block: &[[f64; 3]], cell: f64) -> Arc<Toolpath> {
    let near = || -> Option<Vec<Move>> {
        let frame = solidcraft_cam_sim::process::plane_frame(wcs, t.work_plane).ok()?.inverse();
        let wide = solidcraft_cam_sim::Cutter::from_tool(tool).ok()?.max_radius(|_| true) + cell;
        let (low, high) = box_round(block.iter().map(|c| {
            let q = frame.point(solidcraft_math::Vec3::new(c[0], c[1], c[2]));
            [q.x, q.y, q.z]
        }));
        moves_near(&t.moves, [low[0] - wide, low[1] - wide], [high[0] + wide, high[1] + wide, high[2] + cell])
    };
    // A toolpath that can't be thinned out is run whole.
    near().map_or_else(|| t.clone(), |moves| Arc::new(Toolpath { moves, control_profile: None, findings: Vec::new(), ..(**t).clone() }))
}

/// `moves` without those whose tip stays outside `low` to `high` seen along Z, or above it: the
/// tool stands up from its tip, so it meets nothing in there. Where some are left out the tip goes
/// up over the box, across and down to where the next one starts. `None` for a toolpath that tips
/// its tool.
fn moves_near(moves: &[Move], low: [f64; 2], high: [f64; 3]) -> Option<Vec<Move>> {
    let upright = |m: &Move| m.axis[0].abs() + m.axis[1].abs() < 1e-9 && m.axis[2] > 0.0;
    let mut out: Vec<Move> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    let mut left_out = false;
    for m in moves.iter().filter(|m| !m.kind.is_marker()) {
        if !upright(m) {
            return None;
        }
        let round = |from: [f64; 3]| match &m.kind {
            MoveKind::Rapid | MoveKind::Linear => Some(box_round([from, m.to])),
            MoveKind::Arc { center, .. } => {
                let far = |p: [f64; 3]| (p[0] - center[0]).det_hypot(p[1] - center[1]).det_hypot(p[2] - center[2]);
                let r = far(from).max(far(m.to));
                Some(box_round([from, m.to, center.map(|c| c - r), center.map(|c| c + r)]))
            }
            _ => None,
        };
        let meets = |(a, b): ([f64; 3], [f64; 3])| (0..2).all(|i| b[i] >= low[i] && a[i] <= high[i]) && a[2] <= high[2];
        if at.and_then(round).is_none_or(meets) {
            if let (true, Some(from), Some(last)) = (left_out, at, out.last().map(|m| m.to)) {
                let over = high[2].max(last[2]).max(from[2]);
                let to = |to: [f64; 3]| Move { kind: MoveKind::Rapid, to, ..m.clone() };
                out.extend([to([last[0], last[1], over]), to([from[0], from[1], over]), to(from)]);
            }
            left_out = false;
            out.push(m.clone());
        } else {
            left_out = true;
        }
        at = Some(m.to);
    }
    Some(out)
}

/// The conservative stock at the end of what is `made` of `chain`'s setups, up to setup `asked`
/// ([`kept_process`]).
#[allow(clippy::too_many_arguments)]
fn stock_of(
    s: &Session,
    st: &ModelState,
    chain: &[usize],
    asked: &str,
    made: &[(usize, Vec<(Arc<Toolpath>, &solidcraft_doc::manufacture::model::Tool, &str)>)],
    skipped: &[(String, String)],
    cell: Option<f64>,
    stop: Stop<'_>,
) -> std::result::Result<Arc<ProcessEnds>, String> {
    let mfg = &s.doc.manufacture;
    let mut solids = Vec::new();
    let mut shapes = Vec::new();
    for &k in chain {
        if let Some(su) = mfg.setups.get(k) {
            solids.extend(super::manufacture_stock_check::stock_solid(st, &su.stock)?);
            shapes.extend(super::manufacture_stock_check::stock_shapes(st, &su.stock));
        }
    }
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let bodies: Vec<(&str, &(dyn solidcraft_cam_sim::Obstacle + Sync))> =
        solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn solidcraft_cam_sim::Obstacle + Sync))).collect();
    let stock = kept_process(s, asked, made, skipped, &shapes, &bodies, cell, &|| stopped(stop))?;
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    if stock.after_setup(asked).is_none() {
        return Err("the simulation did not reach this setup".into());
    }
    Ok(stock)
}

/// The stepover a Face with `tool` runs at when `across` is asked for
/// ([`solidcraft_cam_toolpath::face::stepover_for`]).
#[must_use]
pub fn face_stepover(tool: &solidcraft_doc::manufacture::model::Tool, across: f64) -> f64 {
    solidcraft_cam_toolpath::Cutter::of(tool).map_or(across, |c| solidcraft_cam_toolpath::face::stepover_for(c, across))
}

/// The highest point of the stock the operations before `oi` of setup `si` left, along the Z of
/// `work_plane` (or the WCS). Makes no toolpath: `Ok(None)` while one of them has no current one,
/// to be asked again when [`toolpaths_made`] moves. Else the stock's top and how much of it can be
/// the conservative copy's own skin over a floor that was cut; `None` inside when nothing is left.
///
/// # Errors
/// The simulation's refusal, or that it was stopped.
pub(crate) fn stock_left_top(
    s: &Session,
    st: &ModelState,
    si: usize,
    oi: usize,
    work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> std::result::Result<Option<Option<(f64, f64)>>, String> {
    stock_left_with(s, st, si, oi, work_plane, stop, |left| Remaining::top(left).map(|top| (top, left.floor_skin())))
}

/// [`stock_left_top`], with what `read` makes of that stock.
pub(super) fn stock_left_with<R>(
    s: &Session,
    st: &ModelState,
    si: usize,
    oi: usize,
    work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>,
    stop: Option<&std::sync::atomic::AtomicBool>,
    read: impl FnOnce(&super::manufacture_surface::StockLeft<'_>) -> R,
) -> std::result::Result<Option<R>, String> {
    let mfg = &s.doc.manufacture;
    let setup = mfg.setups.get(si).ok_or("the setup is not in the program")?;
    let chain = stock_chain(mfg, si);
    let Some((made, skipped)) = current_runs(s, st, &chain, si, oi) else { return Ok(None) };
    let ends = stock_of(s, st, &chain, &setup.id, &made, &skipped, None, stop.map_or(Stop::NEVER, Stop::on))?;
    let stock = ends.after_setup(&setup.id).ok_or("the simulation did not reach this setup")?;
    let left = super::manufacture_surface::StockLeft::new(stock, setup, work_plane)?;
    Ok(Some(read(&left)))
}

/// A toolpath to simulate, its tool and its operation's id.
pub(crate) type CurrentRun<'a> = (Arc<Toolpath>, &'a solidcraft_doc::manufacture::model::Tool, &'a str);

/// The operations of `chain`'s setups to simulate, as their toolpaths are now (of setup `si` those
/// before operation `oi`), and those left out with why. `None` while one has no current toolpath.
#[allow(clippy::type_complexity)]
fn current_runs<'a>(
    s: &'a Session,
    st: &ModelState,
    chain: &[usize],
    si: usize,
    oi: usize,
) -> Option<(Vec<(usize, Vec<CurrentRun<'a>>)>, Vec<(String, String)>)> {
    let mfg = &s.doc.manufacture;
    let mut skipped = Vec::new();
    let mut made = Vec::new();
    for &k in chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let ops = if k == si { su.operations.get(..oi).unwrap_or_default() } else { &su.operations[..] };
        let mut runs = Vec::new();
        for o in ops.iter().filter(|o| !o.suppressed && !matches!(strategy_of(o), Some(Strategy::ManualNc(_)))) {
            let Some(tool) = mfg.tool(&o.tool) else {
                leave_out(&mut skipped, o, format!("its tool {:?} is not in the program", o.tool));
                continue;
            };
            let t = current_toolpath_in(s, st, &o.id)?;
            match super::manufacture_output::why_not_made(s, &t) {
                Some(why) => leave_out(&mut skipped, o, why),
                None => runs.push((t, tool, o.id.as_str())),
            }
        }
        made.push((k, runs));
    }
    Some((made, skipped))
}

/// The conservative in-process stock (each setup's end and every operation's report) of the
/// setups `made` (each setup's index and the operations simulated in it: toolpath, tool, id, in
/// order; `skipped` those left out), whose stock bodies are `shapes` (read as `bodies`), run to
/// the end of the last one, `asked`. Kept ([`STOCKS`]) and handed out again while everything it
/// was made from is the same; else gone on from the longest kept exact start of it
/// ([`KeptStock::starts`]); else simulated from the start. Shared by rest roughing (the stock
/// before an operation) and the stock check of Simulate and Post (the whole setup), so each
/// reads what the other simulated (Sam, 2026-12-19: the check simulated the whole job again,
/// ~6 of Simulate's 10 s on the sample plate, after Generate had simulated all but its last
/// operation).
#[allow(clippy::too_many_arguments)]
pub(crate) fn kept_process(
    s: &Session,
    asked: &str,
    made: &[(usize, Vec<(Arc<Toolpath>, &solidcraft_doc::manufacture::model::Tool, &str)>)],
    skipped: &[(String, String)],
    shapes: &[(String, Body)],
    bodies: &[(&str, &(dyn solidcraft_cam_sim::Obstacle + Sync))],
    cell: Option<f64>,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<Arc<ProcessEnds>, String> {
    let setups: Vec<usize> = made.iter().map(|(k, _)| *k).collect();
    let spindles = super::manufacture_stock_check::spindles(&s.doc.manufacture, &setups);
    // Every toolpath's shortest stick-out comes with it, at about the price of one holder check.
    let sim = solidcraft_cam_sim::SimOptions { shortest: Some(super::manufacture_stick_out::CLEARANCE), ..Default::default() };
    let options = ProcessOptions { cell, model: StockModel::Conservative, spindles, sim, ..ProcessOptions::default() };
    kept_run((&STOCKS, MOST_KEPT_BYTES), s, asked, made, skipped, shapes, bodies, options, cancel).map(|(ends, _)| ends)
}

/// The stock `made` leaves for the view to draw, and the one before the last toolpath of its last
/// setup, when that has any and it is at hand. Of what was cut for it before only the toolpaths that are new or changed
/// and those after them are cut again: how many comes with it. Each step on the way is kept for the next
/// edit. `finer` is for a picture on a finer grid, `cell` or near it: one stock on such a grid is
/// kept, the one before the last toolpath.
#[allow(clippy::type_complexity)]
pub(crate) fn shown_stocks(
    s: &Session,
    asked: &str,
    made: &[(usize, Vec<CurrentRun<'_>>)],
    shapes: &[(String, Body)],
    bodies: &[(&str, &(dyn solidcraft_cam_sim::Obstacle + Sync))],
    (cell, finer): (Option<f64>, bool),
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<(Option<Arc<ProcessEnds>>, Arc<ProcessEnds>, usize), String> {
    let total = made.last().map_or(0, |(_, runs)| runs.len());
    let up_to = |n: usize| {
        let mut part = made.to_vec();
        if let Some((_, runs)) = part.last_mut() {
            runs.truncate(n);
        }
        part
    };
    let from = simulated_from(&s.doc.manufacture, made);
    // A picture of the stock lists no hit: the check runs on its own and says them.
    let sim = solidcraft_cam_sim::SimOptions { only_cut: true, ..Default::default() };
    let mut options = ProcessOptions { cell, sim, ..ProcessOptions::default() };
    // How many of the last setup's toolpaths each stock at hand is cut with.
    let mut at_hand = Vec::new();
    if let Some((setups, runs)) = &from {
        let kept = held(&SHOWN_STOCKS);
        let mine = |e: &&KeptStock| e.session == s.uid && e.starts(setups, shapes, runs);
        // The grid of the finer one there is, when it is about the one asked for.
        if let Some(near) = cell.filter(|_| finer) {
            let close = |c: &f64| (0.95 * near..=1.25 * near).contains(c);
            options.cell = kept.iter().rev().filter(mine).find_map(|e| e.options.cell.filter(close)).or(cell);
        }
        at_hand = kept.iter().filter(mine).filter(|e| e.options == options && e.runs.len() == runs.len()).filter_map(|e| Some(e.runs.last()?.len())).collect();
    }
    let mut cut = 0;
    let mut run = |n: usize, keep: bool| {
        let bytes = if keep { MOST_SHOWN_BYTES } else { [0, 0] };
        let (ends, new) = kept_run((&SHOWN_STOCKS, bytes), s, asked, &up_to(n), &[], shapes, bodies, options.clone(), cancel)?;
        cut += new;
        Ok::<_, String>(ends)
    };
    let mut before = None;
    // It is cut from the nearest of them on. On a finer grid only the last two are asked.
    let nearest = at_hand.iter().copied().max().unwrap_or(0);
    let one_less = total.saturating_sub(1);
    for n in if finer || (nearest == total && at_hand.contains(&one_less)) { one_less } else { nearest }..total {
        before = Some(run(n, true)?);
    }
    let last = run(total, !finer)?;
    if !cfg!(test) && super::manufacture_memory::low() {
        let mut kept = held(&SHOWN_STOCKS);
        let newest = kept.pop();
        kept.clear();
        kept.extend(newest.filter(|e| e.options.cell.is_none()));
    }
    Ok((before, last, cut))
}

/// [`kept_process`] with `options`, kept in `stocks` with at most so many bytes (none of them: this one
/// isn't kept), and how many of its operations were simulated now.
#[allow(clippy::too_many_arguments)]
fn kept_run(
    (stocks, most_bytes): (&Mutex<Vec<KeptStock>>, [usize; 2]),
    s: &Session,
    asked: &str,
    made: &[(usize, Vec<CurrentRun<'_>>)],
    skipped: &[(String, String)],
    shapes: &[(String, Body)],
    bodies: &[(&str, &(dyn solidcraft_cam_sim::Obstacle + Sync))],
    options: ProcessOptions,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<(Arc<ProcessEnds>, usize), String> {
    let mfg = &s.doc.manufacture;
    // What this stock is made from, whole, for keeping it. A part of it that cannot be written
    // out keeps nothing.
    let from = simulated_from(mfg, made);
    if let Some((setups, runs)) = &from {
        let mut kept = held(stocks);
        let found = kept.iter().position(|e| {
            e.session == s.uid
                && e.setup == asked
                && e.options == options
                && e.skipped == skipped
                && &e.setups == setups
                && e.bodies.len() == shapes.len()
                && e.bodies.iter().zip(shapes).all(|((a, was), (b, is))| a == b && same_part(is, was))
                && e.runs.len() == runs.len()
                && e.runs.iter().zip(runs).all(|(was, is)| {
                    was.len() == is.len() && was.iter().zip(is).all(|((a, ta, pa), (b, tb, pb))| a == b && ta == tb && same_cut(pa, pb))
                })
        });
        if let Some(i) = found {
            // The newest last.
            let e = kept.remove(i);
            let ends = e.ends.clone();
            kept.push(e);
            solidcraft_cam_surface::stage_times::print("in-process stock: kept, nothing simulated", 0.0);
            return Ok((ends, 0));
        }
    }
    let began = web_time::Instant::now();
    // The kept stock that is the longest exact start of this job, to go on from.
    let prior = from.as_ref().and_then(|(setups, runs)| {
        let mut kept = held(stocks);
        let (i, _) = kept
            .iter()
            .enumerate()
            .filter(|(_, e)| e.session == s.uid && e.same_options(&options) && e.starts(setups, shapes, runs))
            .max_by_key(|(_, e)| e.ran())?;
        // Used now, so the last to be let go.
        let e = kept.remove(i);
        let found = (e.ran(), e.ends.clone());
        kept.push(e);
        Some(found)
    });
    // Said in the timing log (the big plate: Simulate's stock check had no line of its own).
    let (all, moves): (usize, usize) = made.iter().flat_map(|(_, ops)| ops.iter()).fold((0, 0), |(n, m), (t, _, _)| (n + 1, m + t.moves.len()));
    let from_kept = prior.as_ref().map_or(0, |(ran, _)| *ran);
    let prior = prior.map(|(_, ends)| ends);
    let setups: Vec<SetupRun<'_>> = made
        .iter()
        .filter_map(|(k, runs)| {
            let setup = mfg.setups.get(*k)?;
            Some(SetupRun { setup, operations: runs.iter().map(|(t, tool, _)| OperationRun { toolpath: t, tool }).collect() })
        })
        .collect();
    let stock = match prior.map(|p| solidcraft_cam_sim::run_from(&p, &setups, bodies, &options, cancel)) {
        Some(Ok(ends)) => Ok(ends),
        // Not a start of this job after all (the simulation checks ids and order itself), or it
        // could not go on: from the start.
        _ if cancel() => return Err(STOPPED.into()),
        _ => solidcraft_cam_sim::run_ends(&setups, bodies, &options, cancel),
    };
    if cancel() {
        return Err(STOPPED.into());
    }
    let seconds = began.elapsed().as_secs_f64();
    let bytes: usize = stock.iter().flat_map(|e| &e.setups).map(|s| s.end.dexels.bytes()).sum();
    let mb = bytes as f64 / 1e6;
    let said = format!("in-process stock ({mb:.1} MB): {} of {all} operations simulated ({moves} moves in all, {from_kept} kept)", all.saturating_sub(from_kept));
    solidcraft_cam_surface::stage_times::print(&said, seconds);
    log::info!("{said}: {seconds:.2} s");
    let stock = Arc::new(stock.map_err(|e| e.to_string())?);
    if stock.complete
        && most_bytes != [0, 0]
        && let Some((setups, runs)) = from
    {
        let mut kept = held(stocks);
        // A finer one is far bigger than the usual ones: one at a time.
        if options.cell.is_some() {
            kept.retain(|e| e.options.cell.is_none());
        }
        kept.push(KeptStock {
            session: s.uid,
            setup: asked.to_string(),
            setups,
            bodies: shapes.to_vec(),
            runs,
            skipped: skipped.to_vec(),
            options,
            ends: stock.clone(),
            bytes,
        });
        trim_stocks(&mut kept, s.uid, MAX_KEPT_STOCKS, most_bytes);
    }
    Ok((stock, all.saturating_sub(from_kept)))
}

/// What the simulation reads of a tool, written out: which it is, its shape down to its shank and
/// holder, and whether it cuts at its center. Its number, what it is called, bought as, fed at and
/// linked to take nothing off. Every field is named, so a new one has to be put on one side or the other.
pub(super) fn tool_of_stock(tool: &solidcraft_doc::manufacture::model::Tool) -> Option<String> {
    use solidcraft_doc::manufacture::model::{Holder, Tool};
    let Tool {
        id,
        kind,
        diameter,
        corner_radius,
        tip_angle,
        flute_length,
        shoulder_length,
        body_length,
        overall_length,
        shaft_diameter,
        neck_diameter,
        shaft,
        taper_angle,
        centre_cutting,
        thread_pitch,
        thread_teeth,
        profile_angle,
        tip_diameter,
        holder,
        number: _,
        length_offset: _,
        diameter_offset: _,
        flutes: _,
        description: _,
        vendor: _,
        product_id: _,
        material: _,
        coolant: _,
        manual_tool_change: _,
        presets: _,
        extra: _,
        source: _,
    } = tool;
    let holder = holder.as_ref().map(|Holder { segments, description: _, product_id: _ }| segments);
    let cuts = (kind, diameter, corner_radius, tip_angle, flute_length, taper_angle, centre_cutting, tip_diameter);
    let thread = (thread_pitch, thread_teeth, profile_angle);
    let over = (shoulder_length, body_length, overall_length, shaft_diameter, neck_diameter, shaft, holder);
    serde_json::to_string(&(id, cuts, thread, over)).ok()
}

/// What the simulation reads of a setup besides its operations, written out: which it is, the
/// stock it starts from and where its zero and axes are. Its machine's spindle goes with the
/// options. What holds the stock, the machine's offsets and the part change a stock only through
/// the toolpaths, and those are compared move by move. Every field is named, as in [`tool_of_stock`].
pub(super) fn setup_of_stock(setup: &Setup) -> Option<String> {
    use solidcraft_doc::manufacture::model::Wcs;
    let Setup {
        id,
        stock,
        wcs: Wcs { origin, x_axis, z_axis, offset: _ },
        name: _,
        op_number: _,
        machine: _,
        zero_from: _,
        made_by: _,
        offset_place: _,
        run_on: _,
        run_order: _,
        stock_rule: _,
        stock_piece: _,
        stock_typed: _,
        copy_of: _,
        fixture_bodies: _,
        workholding: _,
        fixture_links: _,
        fixture_avoid: _,
        part_bodies: _,
        operations: _,
        material: _,
        material_text: _,
        findings: _,
    } = setup;
    serde_json::to_string(&(id, stock, origin, x_axis, z_axis)).ok()
}

/// What a stock of `made` is made from, as a [`KeptStock`] holds it: what is read of each setup
/// ([`setup_of_stock`]), and those simulated. `None` when a part of it cannot be written out.
fn simulated_from(mfg: &solidcraft_doc::manufacture::Manufacture, made: &[(usize, Vec<CurrentRun<'_>>)]) -> Option<(Vec<String>, Vec<SimulatedRuns>)> {
    let mut setups = Vec::new();
    let mut runs = Vec::new();
    for (k, ops) in made {
        setups.push(setup_of_stock(mfg.setups.get(*k)?)?);
        let run = ops.iter().map(|(t, tool, id)| Some(((*id).to_string(), tool_of_stock(tool)?, t.clone())));
        runs.push(run.collect::<Option<Vec<_>>>()?);
    }
    Some((setups, runs))
}

/// What the setups before one left of its stock, for its setup sheet ([`stock_left`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct StockLeft {
    /// Its box in the setup's WCS.
    pub size: solidcraft_cam_fixture::StockBox,
    /// Whether what those setups cut is taken off; else it is the stock they started from.
    pub cut: bool,
    /// How much smaller than `size` the stock can be, mm: the simulation's grid never shows less
    /// than is there. `None` where that isn't known (a stock turned to this setup at an angle).
    pub within: Option<f64>,
}

/// What the setups before `setup` left of its stock; `None` for a stock of its own. What they cut
/// is taken off only when a stock already simulated for exactly their toolpaths is kept (Generate,
/// Simulate and Post keep one), since nothing is simulated here.
///
/// No side is moved to the part's or the bar's near it: .030 left for this setup must not read as
/// the finished size (Vera, 2026-12-25).
pub(crate) fn stock_left(s: &Session, setup: &Setup) -> Option<StockLeft> {
    let Stock::FromSetup { setup: earlier, cuts, .. } = &setup.stock else { return None };
    let (mut lo, mut hi) = super::manufacture::stock_box("cam.post", s, &setup.wcs, &setup.stock, 0).ok()?;
    let left = kept_stock_after(s, earlier).and_then(|ends| {
        let stock = ends.after_setup(earlier)?;
        let (a, b) = stock.dexels.bounds()?;
        let corner = |k: usize| {
            let pick = |bit: usize, a: f64, b: f64| if k & bit == 0 { a } else { b };
            let p = stock.frame.point(Vec3::new(pick(1, a.x, b.x), pick(2, a.y, b.y), pick(4, a.z, b.z)));
            super::manufacture::to_wcs(&setup.wcs, [p.x, p.y, p.z])
        };
        let mut out = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for q in (0..8).map(corner) {
            out = (std::array::from_fn(|i| out.0[i].min(q[i])), std::array::from_fn(|i| out.1[i].max(q[i])));
        }
        // Square to this setup: each edge of the grid's box goes along one axis.
        let from = corner(0);
        let square = [1, 2, 4].into_iter().all(|k| (0..3).filter(|&i| (corner(k)[i] - from[i]).abs() > 1e-6).count() <= 1);
        let skin = solidcraft_cam_sim::process::conservative_skin(stock.dexels.cell(), true);
        // The size, so both sides of it: each can be out by the skin and a cell.
        let within = 2.0 * (skin.across.max(skin.along) + stock.dexels.cell());
        Some((out, square.then_some(within)))
    });
    let cut = left.is_some();
    let within = left.and_then(|(_, w)| w);
    if let Some(((min, max), _)) = left {
        for i in 0..3 {
            lo[i] = lo[i].max(min[i]);
            hi[i] = hi[i].min(max[i]);
        }
    }
    // What was sawn off between the setups, where the cut is square to an axis of this setup.
    for c in cuts {
        let at = super::manufacture::to_wcs(&setup.wcs, c.point);
        let tip = super::manufacture::to_wcs(&setup.wcs, std::array::from_fn(|i| c.point[i] + c.normal[i]));
        let n: [f64; 3] = std::array::from_fn(|i| tip[i] - at[i]);
        let len = n.iter().map(|v| v * v).sum::<f64>().sqrt();
        for i in 0..3 {
            if len > 0.0 && n[i] / len > 1.0 - 1e-9 {
                hi[i] = hi[i].min(at[i]);
            } else if len > 0.0 && n[i] / len < -1.0 + 1e-9 {
                lo[i] = lo[i].max(at[i]);
            }
        }
    }
    (0..3).all(|i| lo[i].is_finite() && hi[i].is_finite() && hi[i] > lo[i]).then_some(StockLeft { size: (lo, hi), cut, within })
}

/// The kept stock that ran every operation of setup `id`, and of the setups its own stock comes
/// from, as their toolpaths are now; `None` while one has no current toolpath or none is kept.
fn kept_stock_after(s: &Session, id: &str) -> Option<Arc<ProcessEnds>> {
    let mfg = &s.doc.manufacture;
    let si = mfg.setups.iter().position(|x| x.id == id)?;
    let st = s.world_state().ok()?;
    let chain = stock_chain(mfg, si);
    let (made, _) = current_runs(s, &st, &chain, si, mfg.setups.get(si)?.operations.len())?;
    let (setups, runs) = simulated_from(mfg, &made)?;
    let mut shapes = Vec::new();
    for &k in &chain {
        shapes.extend(super::manufacture_stock_check::stock_shapes(&st, &mfg.setups.get(k)?.stock));
    }
    let kept = stocks();
    kept.iter().rev().find(|e| e.session == s.uid && e.options.model == StockModel::Conservative && e.options.cell.is_none() && e.ran_all_of(&setups, &shapes, &runs)).map(|e| e.ends.clone())
}

/// Whether `op` is a Manual NC tool break check.
fn is_break_check(op: &Operation) -> bool {
    use solidcraft_doc::manufacture::model::ManualAction;
    matches!(
        &op.kind,
        OperationKind::ThreeAxis(Strategy::ManualNc(m)) | OperationKind::Positional { strategy: Strategy::ManualNc(m), .. }
            if matches!(m.action, ManualAction::BreakCheck { .. })
    )
}

/// The tool of the nearest operation before operation `oi` in `setup` that runs and has a tool:
/// the one a tool break check with no tool of its own checks (plan "Manual NC finish"). Probe
/// operations are passed over: a probe is never sent to the tool setter (Vera on #604).
pub(crate) fn tool_before<'a>(mfg: &solidcraft_doc::manufacture::Manufacture, setup: &'a Setup, oi: usize) -> Option<&'a str> {
    setup
        .operations
        .iter()
        .take(oi)
        .rev()
        .filter(|o| !o.suppressed && !solidcraft_doc::manufacture::is_manual_nc(o) && !o.tool.is_empty() && !is_probe_op(mfg, o))
        .map(|o| o.tool.as_str())
        .next()
}

/// Whether `op` is a probe operation: it measures and cuts nothing, so there is no cut of it for
/// the stock or the part check to look at.
pub(crate) fn is_probing(op: &Operation) -> bool {
    matches!(&op.kind, OperationKind::ThreeAxis(Strategy::Probe(_)) | OperationKind::Positional { strategy: Strategy::Probe(_), .. })
}

/// Whether `op` probes a fixture's own faces: it touches them on purpose.
fn measures_a_fixture(op: &Operation) -> bool {
    use solidcraft_doc::manufacture::model::ZeroPick;
    let on_one = |p: &ZeroPick| matches!(p, ZeroPick::Fixture { .. } | ZeroPick::DesignFixture { .. });
    matches!(strategy_of(op), Some(Strategy::Probe(p)) if p.picks.iter().any(on_one))
}

/// `t`, the toolpath of a probing `op`, with its tip followed down every side it measures, and the
/// move of `t` each move came from; `None` for any other operation.
pub(crate) fn probed_as_run(op: &Operation, t: &Toolpath) -> Option<(Toolpath, Vec<usize>)> {
    if !is_probing(op) {
        return None;
    }
    let (mut moves, from) = solidcraft_cam_toolpath::probe::as_run(&t.moves, measures_a_fixture(op));
    // The sides stand on their own now: a cycle left in would be followed once more, down its whole
    // overtravel, into the very face it measures.
    for m in moves.iter_mut().filter(|m| matches!(m.kind, MoveKind::Probe { .. })) {
        m.kind = MoveKind::Linear;
    }
    Some((Toolpath { moves, ..t.clone() }, from))
}

/// Adds `op`, which could not be made, to those a stock is cut without (`skipped`), with why. A
/// probe operation takes nothing off, so the stock lacks nothing by it and it isn't named.
fn leave_out(skipped: &mut Vec<(String, String)>, op: &Operation, why: String) {
    if !is_probing(op) {
        skipped.push((op.name.clone(), why));
    }
}

/// Whether `op` probes: a probe operation, or any operation whose tool is a probe.
pub(super) fn is_probe_op(mfg: &solidcraft_doc::manufacture::Manufacture, op: &Operation) -> bool {
    is_probing(op)
        || mfg.tool(&op.tool).is_some_and(|t| t.kind == solidcraft_doc::manufacture::model::ToolKind::Probe)
}

/// A tool break check naming a tool the program doesn't have: a finding, so Post leaves the entry
/// out with it (George's go-through rule).
fn break_check_tool_known(mfg: &solidcraft_doc::manufacture::Manufacture, tp: &mut Toolpath) {
    use solidcraft_doc::manufacture::model::ManualAction;
    let missing = tp.moves.iter().find_map(|m| match &m.kind {
        MoveKind::Manual { action: ManualAction::BreakCheck { tool: Some(t), .. } } if mfg.tool(t).is_none() => Some(t.clone()),
        _ => None,
    });
    if let Some(t) = missing {
        tp.findings.push(Finding {
            at: [0.0; 3],
            kind: FindingKind::NotMade { why: format!("The tool break check's tool {t:?} is not in the program"), lengths: Vec::new() },
        });
    }
}

/// Hash of operation `op_id`'s hand edits.
fn edits_of(s: &Session, op_id: &str) -> Option<u64> {
    let (si, oi) = s.doc.manufacture.find_operation(op_id)?;
    let op = s.doc.manufacture.setups.get(si)?.operations.get(oi)?;
    let mut h = DefaultHasher::new();
    serde_json::to_string(&op.edits).ok()?.hash(&mut h);
    Some(h.finish())
}

/// The setups and the operations [`key_in`] reads for operation `oi` of setup `si`, itself among
/// them: what `picks` its toolpath goes by. All of a setup its stock comes from, whichever of the
/// two chains ([`rest_chain`], [`setups_before`]) names it: more than it reads, never less.
pub(super) fn read_for(mfg: &solidcraft_doc::manufacture::Manufacture, si: usize, oi: usize) -> (Vec<&Setup>, Vec<&Operation>) {
    let Some(setup) = mfg.setups.get(si) else { return (Vec::new(), Vec::new()) };
    let chain = rest_chain(mfg, si, oi);
    let earlier = reads_earlier(setup, oi);
    let mut setups: Vec<&Setup> = chain.iter().flatten().filter(|k| **k != si).filter_map(|k| mfg.setups.get(*k)).collect();
    if earlier {
        setups.extend(setups_before(mfg, setup));
    }
    let mut operations: Vec<&Operation> = setups.iter().flat_map(|su| &su.operations).collect();
    let own = setup.operations.get(oi);
    if chain.is_some() || earlier {
        operations.extend(setup.operations.iter().take(oi));
    } else if let Some(id) = own.and_then(|o| o.imported.as_ref()).and_then(|i| i.original.as_deref()) {
        operations.extend(setup.operations.iter().find(|o| o.id == id));
    }
    operations.extend(own);
    setups.push(setup);
    (setups, operations)
}

/// Whether the bodies a toolpath was made from are the same part now, with its `picks` on the same
/// faces, edges and corners of them.
fn bodies_unchanged(st: &ModelState, bodies: &[(String, Body)], picks: &Picks) -> bool {
    bodies.iter().all(|(name, shape)| st.body(name).is_some_and(|b| same_part(&b.body, shape))) && picks.hold(st)
}

/// The fixture library's files as an answer about toolpaths takes them. Got before the store is
/// held: reading them is slow, and the window waits for the store on every repaint.
struct Files {
    stamps: Option<Arc<Stamps>>,
    /// They were read for the design as it is now.
    read: bool,
}

impl Files {
    /// For making, posting or handing out a toolpath: read for the design as it is now.
    fn now(s: &Session) -> Files {
        Files { stamps: stamps_now(s), read: true }
    }

    /// For drawing only: those held, never waiting for the disk while a window reads them beside.
    fn held(s: &Session) -> Files {
        let (stamps, read) = super::manufacture_fixture_files::stamps_held(s);
        Files { stamps, read }
    }
}

/// What an answer that a toolpath is current was worked out from. The model stands beside the
/// design's revision: a repaired import, or a rebuild taken in, gives other bodies from the same
/// document, while a view-only change (the active component, a move not captured) keeps it.
struct Checked {
    revision: u64,
    model: std::sync::Weak<ModelState>,
    folder: Option<String>,
    stamps: Option<Arc<Stamps>>,
}

impl Checked {
    fn now(s: &Session, stamps: Option<Arc<Stamps>>) -> Checked {
        Checked { revision: s.doc_revision(), model: Arc::downgrade(&s.model.state()), folder: s.cam_fixture_folder.clone(), stamps }
    }

    fn holds(&self, s: &Session, stamps: &Option<Arc<Stamps>>) -> bool {
        self.revision == s.doc_revision()
            && std::ptr::eq(self.model.as_ptr(), Arc::as_ptr(&s.model.state()))
            && self.folder == s.cam_fixture_folder
            && same_files(&self.stamps, stamps)
    }
}

/// Whether two answers were worked out from the same reading of the files: files found to hold what
/// they did keep their stamps (`manufacture_fixture_files`).
fn same_files(a: &Option<Arc<Stamps>>, b: &Option<Arc<Stamps>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Whether `e` still matches the design as it is now. Remembered on it for this revision, model
/// and fixture library folder once `files` were read for them: an answer from the files held before is
/// for drawing, and Post never takes it.
fn current(s: &Session, st: Option<&ModelState>, e: &mut Entry, files: &Files) -> bool {
    if e.checked.as_ref().is_some_and(|c| c.holds(s, &files.stamps)) {
        return true;
    }
    let ok = matches_key(&key_kept(s, &e.operation, files), e)
        && st.is_some_and(|st| bodies_unchanged(st, &e.bodies, &e.picks))
        && edits_of(s, &e.operation) == Some(e.edits);
    if ok && files.read {
        e.checked = Some(Checked::now(s, files.stamps.clone()));
        // Current for the design's own operation (OK saved the draft's values): it is that
        // operation's toolpath now, drawn faded once out of date (Verify Vera on #460).
        if !is_draft(s) {
            e.draft = false;
        }
    }
    ok
}

/// An operation's key as last worked out for the design at a revision, a fixture library folder
/// and its files as read ([`key_kept`]).
struct KeyKept {
    session: u64,
    operation: String,
    revision: u64,
    folder: Option<String>,
    stamps: Option<Arc<Stamps>>,
    key: Option<(u64, String)>,
}

static KEYS: Mutex<Vec<KeyKept>> = Mutex::new(Vec::new());

/// How many operations' keys are kept; the oldest go first.
const MAX_KEYS: usize = 1024;

/// [`key_of`], worked out once per design revision, fixture library folder and `files`: the view
/// asks for the current toolpaths on every repaint, and each one kept that is out of date, an open
/// form's older values among them, would have it worked out again each time (George's window stood
/// still while a form was open, 2026-12-23). A draft's session is asked afresh: its revision is its
/// own.
fn key_kept(s: &Session, op_id: &str, files: &Files) -> Option<(u64, String)> {
    let work_out = || key_in(s, &s.doc.manufacture, op_id, files.stamps.as_deref());
    if is_draft(s) {
        return work_out();
    }
    let (revision, folder) = (s.doc_revision(), &s.cam_fixture_folder);
    let keys = || KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let same = |k: &&KeyKept| k.revision == revision && k.folder == *folder && same_files(&k.stamps, &files.stamps);
    if let Some(k) = keys().iter().filter(|k| k.session == s.uid && k.operation == op_id).find(same) {
        return k.key.clone();
    }
    let key = work_out();
    let mut keys = keys();
    keys.retain(|k| !(k.session == s.uid && k.operation == op_id));
    if keys.len() >= MAX_KEYS {
        keys.remove(0);
    }
    keys.push(KeyKept {
        session: s.uid,
        operation: op_id.to_string(),
        revision,
        folder: folder.clone(),
        stamps: files.stamps.clone(),
        key: key.clone(),
    });
    key
}

/// Whether `e` was made under `key` (an operation's key and its setup).
fn matches_key(key: &Option<(u64, String)>, e: &Entry) -> bool {
    key.as_ref().is_some_and(|(k, setup)| *k == e.key && *setup == e.setup)
}

/// Whether the strategy's toolpath in `e` still matches the design (its hand edits aside).
/// `key`: its operation's, as it is now.
fn strategy_current(st: Option<&ModelState>, e: &Entry, key: &Option<(u64, String)>) -> bool {
    matches_key(key, e) && st.is_some_and(|st| bodies_unchanged(st, &e.bodies, &e.picks))
}

/// The current toolpath of `op_id` (hand edits run), when there is one.
pub(crate) fn current_toolpath(s: &Session, op_id: &str) -> Option<Arc<Toolpath>> {
    let st = s.world_state().ok()?;
    current_toolpath_in(s, &st, op_id)
}

/// [`current_toolpath`], with the design's state in hand.
pub(crate) fn current_toolpath_in(s: &Session, st: &ModelState, op_id: &str) -> Option<Arc<Toolpath>> {
    cached(s, st, op_id).map(|(t, _)| t)
}

/// What a setup's toolpaths are now, as one number, for work that follows them (Simulate run in
/// the background): it changes whenever any of the setup's operations gets a different current
/// toolpath (made again, edited, added, removed, suppressed or reordered), and it is `None` while
/// any of them has no current toolpath (not generated yet, or out of date). One that nothing could
/// be made for has one, empty, with its [`FindingKind::NotMade`]. Each call checks the
/// operations' keys, so ask it when the design's revision changes or a Generate ends, not every
/// frame.
///
/// Toolpaths only: a check that reads anything else (the machine, the tool holders, the stock
/// body, fixture library files, the setup's zero) must add those to its own key.
pub fn setup_toolpaths_key(s: &Session, setup: &str) -> Option<u64> {
    s.doc.manufacture.setup(setup)?;
    let read = statuses_to_post(s);
    let mut h = DefaultHasher::new();
    setup.hash(&mut h);
    for op in read.statuses().iter().filter(|o| o.setup == setup && o.has != Has::Off) {
        op.operation.hash(&mut h);
        op.has.made()?.hash(&mut h);
    }
    Some(h.finish())
}

/// How many toolpaths have been made in this process: another number whenever one joins the
/// session's. Cheap, so what follows the toolpaths asks this each frame and the rest only when it
/// changes.
pub fn toolpaths_made() -> u64 {
    // Counted while the store is held, so a toolpath counted here is one that can be found.
    let _kept = store();
    MADE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The number of `op_id`'s current toolpath ([`Entry::made`]), when it has one, for what follows
/// the toolpaths drawn.
pub(crate) fn current_made(s: &Session, st: Option<&ModelState>, op_id: &str) -> Option<u64> {
    let files = Files::held(s);
    let mut kept = store();
    kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op_id).find_map(|e| current(s, st, e, &files).then_some(e.made))
}

/// As [`current_made`], the same number while the toolpaths made one after another cut the same
/// ([`Entry::cut`]).
pub(crate) fn current_cut(s: &Session, st: Option<&ModelState>, op_id: &str) -> Option<u64> {
    let files = Files::held(s);
    let mut kept = store();
    kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op_id).find_map(|e| current(s, st, e, &files).then_some(e.cut))
}

/// Whether the design has any operation: the view asks for its toolpaths in every frame, and one
/// without any must not have its bodies placed for that (a dragged joint moves them on the GPU).
fn has_toolpaths(s: &Session) -> bool {
    s.doc.manufacture.setups.iter().any(|su| !su.operations.is_empty())
}

/// Every generated toolpath of this session's design that is still current, in program order.
pub fn shown_toolpaths(s: &Session) -> Vec<ShownToolpath> {
    let mut out = statuses(s).current().to_vec();
    // Asked every frame: a design without toolpaths isn't placed for it.
    let st = if out.is_empty() { None } else { s.world_state().ok() };
    if let Some(st) = st.as_deref() {
        let ops: Vec<&str> = out.iter().map(|t| t.operation.as_str()).collect();
        let old = super::manufacture_import_compare::old_compares(s, st, &ops);
        for (op, gone) in old.iter() {
            if let Some(t) = out.iter_mut().find(|t| t.operation == *op) {
                t.findings = Arc::new(not_compared(&t.findings, gone));
            }
        }
    }
    out
}

/// `findings` with one of each kind in `gone` taken out and "not yet compared" in their place.
fn not_compared(findings: &[ShownFinding], gone: &[Finding]) -> Vec<ShownFinding> {
    let mut left = findings.to_vec();
    let mut at = None;
    for g in gone {
        if let Some(k) = left.iter().position(|f| f.kind == g.kind) {
            at.get_or_insert(left.remove(k).at);
        }
    }
    if let Some(at) = at {
        left.push(ShownFinding { at, kind: FindingKind::ImportNotCompared });
    }
    left
}

fn cached(s: &Session, st: &ModelState, op_id: &str) -> Option<(Arc<Toolpath>, ToolpathStats)> {
    let files = Files::now(s);
    let mut kept = store();
    kept.iter_mut()
        .filter(|e| e.session == s.uid && e.operation == op_id)
        .find_map(|e| current(s, Some(st), e, &files).then(|| (e.toolpath.clone(), e.stats.clone())))
}

/// [`cached`] for what a form shows, asked on the window's thread: by the fixture files as held, never
/// waiting for the drive they are on, and with the keys worked out before the store is locked
/// (a Generate holds it to keep what it made). Never what a program is posted from.
pub(super) fn held_for_view(s: &Session, st: &ModelState, op_id: &str) -> Option<Arc<Toolpath>> {
    let files = Files::held(s);
    key_kept(s, op_id, &files);
    let mut kept = store();
    let mut mine = kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op_id);
    mine.find_map(|e| current(s, Some(st), e, &files).then(|| e.toolpath.clone()))
}

/// What a stopped generate answers (never kept: a failure is never cached).
pub(super) const STOPPED: &str = "stopped";

/// The share of a rest operation's progress bar spent on the stock its earlier operations leave.
const STOCK_SHARE: f64 = 0.3;

/// Whether `stop` asks the work to stop.
pub(super) fn stopped(stop: Stop<'_>) -> bool {
    stop.flag().is_some_and(|f| f.load(Ordering::Relaxed))
}

/// `stop`'s flag alone, without its progress (for work that is one piece of a larger bar).
fn only_flag(stop: Stop<'_>) -> Stop<'_> {
    stop.flag().map_or(Stop::NEVER, Stop::on)
}

/// The toolpath of operation `op_id`, made now or taken from the session's toolpaths when nothing
/// it depends on changed (`true`). An error says why it could not be made, in the person's words.
pub(crate) fn toolpath_of(s: &Session, st: &ModelState, op_id: &str) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    toolpath_with(s, st, op_id, Stop::NEVER)
}

/// [`toolpath_of`], stopping when `stop` is set.
pub(crate) fn toolpath_until(
    s: &Session,
    st: &ModelState,
    op_id: &str,
    stop: &AtomicBool,
) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    toolpath_with(s, st, op_id, Stop::on(stop))
}

/// How often the kernel is told of a stop ([`kernel_hears`]).
#[cfg(not(target_arch = "wasm32"))]
const KERNEL_LOOK: std::time::Duration = std::time::Duration::from_millis(50);

/// `f` with the kernel stopping on `stop` too: one offset or boolean over a whole plate can run
/// for many seconds and looks only at the kernel's own stop. What the kernel answers once
/// stopped may be cut short, so the caller asks [`stopped`] afterwards and keeps nothing (the
/// flag is always set before the kernel hears).
#[cfg(not(target_arch = "wasm32"))]
fn kernel_hears<R>(stop: Stop<'_>, f: impl FnOnce() -> R) -> R {
    kernel_until(stop, None, f)
}

/// [`kernel_hears`], the kernel stopping at `end` too: the caller looks at the clock afterwards as well.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn kernel_until<R>(stop: Stop<'_>, end: Option<web_time::Instant>, f: impl FnOnce() -> R) -> R {
    let flag = stop.flag();
    if flag.is_none() && end.is_none() {
        return f();
    }
    let kernel = solidcraft_kernel::Stop::new();
    let ended = AtomicBool::new(false);
    /// Lets the watching thread go whichever way `f` ends, a panic included.
    struct End<'a>(&'a AtomicBool, Option<std::thread::Thread>);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
            if let Some(t) = &self.1 {
                t.unpark();
            }
        }
    }
    std::thread::scope(|scope| {
        let watch = std::thread::Builder::new().name("cam-stop".into()).spawn_scoped(scope, || {
            while !ended.load(Ordering::Acquire) {
                if flag.is_some_and(|f| f.load(Ordering::Relaxed)) || end.is_some_and(|end| web_time::Instant::now() >= end) {
                    kernel.stop();
                    return;
                }
                std::thread::park_timeout(KERNEL_LOOK);
            }
        });
        let _end = End(&ended, watch.ok().map(|w| w.thread().clone()));
        kernel.within(f)
    })
}

/// The browser has no second thread to watch with: only the strategies' own looks stop it.
#[cfg(target_arch = "wasm32")]
fn kernel_hears<R>(_: Stop<'_>, f: impl FnOnce() -> R) -> R {
    f()
}

#[cfg(target_arch = "wasm32")]
pub(super) fn kernel_until<R>(_: Stop<'_>, _: Option<web_time::Instant>, f: impl FnOnce() -> R) -> R {
    f()
}

/// [`toolpath_of`], stopping when `stop`'s flag is set ([`STOPPED`]) and telling it how far it
/// has got.
fn toolpath_with(s: &Session, st: &ModelState, op_id: &str, stop: Stop<'_>) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    let (toolpath, stats, reused) = made_toolpath(s, st, op_id, stop)?;
    let toolpath = with_findings_now(s, op_id, toolpath);
    Ok((super::manufacture_import_compare::with_stock_check(s, st, op_id, toolpath), stats, reused))
}

/// `toolpath` with the findings asked afresh every time one is handed out, which are never kept
/// with it: a moved zero, a casting stock's change that no longer works, an original that is
/// also on.
fn with_findings_now(s: &Session, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    let toolpath = super::manufacture_paste::with_paste_findings(s, op_id, toolpath);
    let toolpath = super::manufacture_feeds::with_speed_findings(s, op_id, toolpath);
    with_original_finding(s, op_id, with_angle_order_finding(s, op_id, with_stock_findings(s, op_id, with_zero_finding(s, op_id, toolpath))))
}

/// `toolpath` with a [`FindingKind::AngleProbeNotFirst`](solidcraft_doc::manufacture::model::FindingKind)
/// added when it is an angle probe that is not the first operation its setup runs
/// (`cam_model::angle_probe_not_first`). Asked afresh every time a toolpath is handed out, kept
/// toolpaths too: moving or suppressing another operation changes no toolpath's key.
fn with_angle_order_finding(s: &Session, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    let mfg = &s.doc.manufacture;
    let Some(before) = mfg
        .find_operation(op_id)
        .and_then(|(si, _)| mfg.setups.get(si))
        .and_then(|setup| solidcraft_doc::manufacture::model::angle_probe_not_first(setup, op_id))
    else {
        return toolpath;
    };
    let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
    let mut held = (*toolpath).clone();
    held.findings.push(Finding { at, kind: FindingKind::AngleProbeNotFirst { before } });
    Arc::new(held)
}

/// `toolpath` with a [`FindingKind::StockChangeBroken`] for each change of its setup's casting
/// stock that no longer works. No toolpath's key notices: the copy may have the same shape as
/// before the change was made.
fn with_stock_findings(s: &Session, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    let mfg = &s.doc.manufacture;
    let broken = mfg
        .find_operation(op_id)
        .and_then(|(si, _)| mfg.setups.get(si))
        .map(|setup| super::manufacture_casting::broken_changes(s, setup))
        .unwrap_or_default();
    if broken.is_empty() {
        return toolpath;
    }
    let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
    let mut held = (*toolpath).clone();
    held.findings.extend(broken.into_iter().map(|(setup, change)| Finding { at, kind: FindingKind::StockChangeBroken { setup, change } }));
    Arc::new(held)
}

/// A rebuilt operation's own findings ([`Operation::imported`]): one red line per gap, then what
/// its kept compare with the original found when that compare is of this toolpath, original, tool
/// and stock, else "not yet compared". The setup and operation are in the toolpath's key, so they
/// are kept with it.
fn import_findings(setup: &Setup, op: &Operation, tool: Option<&Tool>, original_tool: Option<&Tool>, toolpath: &mut Toolpath) {
    let Some(i) = &op.imported else { return };
    let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
    toolpath.findings.extend(i.gaps.iter().map(|g| Finding { at, kind: FindingKind::ImportGap { text: g.clone() } }));
    let now = tool.zip(original_tool).and_then(|(t, ot)| super::manufacture_import_compare::key(setup, op, t, ot, toolpath));
    match (&i.compared, now) {
        (Some(c), Some(k)) if c.key == k => toolpath.findings.extend(super::manufacture_import_compare::findings(c)),
        _ => toolpath.findings.push(Finding { at, kind: FindingKind::ImportNotCompared }),
    }
}

/// `toolpath` with a [`FindingKind::ImportOriginalActive`] added when its operation was rebuilt from
/// an imported job and it and the original imported toolpath kept beside it are both on (both
/// would cut). Asked every time a toolpath is handed out, because suppressing the original changes
/// no key of this operation.
fn with_original_finding(s: &Session, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    let mfg = &s.doc.manufacture;
    let Some((setup, op)) = mfg.find_operation(op_id).and_then(|(si, oi)| mfg.setups.get(si).and_then(|su| Some((su, su.operations.get(oi)?))))
    else {
        return toolpath;
    };
    let original =
        op.imported.as_ref().and_then(|i| i.original.as_deref()).and_then(|id| setup.operations.iter().find(|o| o.id == id && o.id != op.id));
    match original {
        Some(o) if !op.suppressed && !o.suppressed => {
            let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
            let mut held = (*toolpath).clone();
            held.findings.push(Finding { at, kind: FindingKind::ImportOriginalActive { original: o.name.clone() } });
            Arc::new(held)
        }
        Some(o) if op.suppressed && !o.suppressed && op.imported.as_ref().is_some_and(|i| i.waits) => {
            let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
            let mut held = (*toolpath).clone();
            let tilted = matches!(op.kind, OperationKind::Positional { .. });
            held.findings.push(Finding { at, kind: FindingKind::note(if tilted { WAITS_TILTED_NOTE } else { WAITS_NOTE }, &[]) });
            Arc::new(held)
        }
        _ => toolpath,
    }
}

/// Why a rebuilt operation came in switched off.
const WAITS_NOTE: &str =
    "Off until it's compared: its original imported toolpath cuts meanwhile. Compare With Original switches it on when the two match";
const WAITS_TILTED_NOTE: &str =
    "Off until you switch it on: a tilted toolpath can't be compared with its original yet, which cuts meanwhile. Look at both, then switch this one on";

/// A strategy's refusal of heights it can't cut between, in the words on the operation's form
/// (the strategies name the parameter and its value, which reads as nonsense in the shop).
fn height_words(error: String) -> String {
    const BOTTOM_NOT_BELOW_TOP: [&str; 3] = ["bottom (below the top)", "bottom (not below the top)", "bottom height (above the top)"];
    if BOTTOM_NOT_BELOW_TOP.iter().any(|w| error.contains(w)) {
        return "Bottom height must be below Top height: nothing is left to cut between them. Set Bottom lower, or Top higher.".into();
    }
    error
}

/// `toolpath` with a [`FindingKind::ZeroPicksMoved`](solidcraft_doc::manufacture::model::FindingKind)
/// added when its setup's zero was set from picks that no longer give it. It is asked afresh every
/// time a toolpath is handed out, kept toolpaths too, because the faces picked may belong to a
/// body no toolpath reads (a fixture, the stock), so no toolpath's key notices them moving.
fn with_zero_finding(s: &Session, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    let mfg = &s.doc.manufacture;
    let Some(finding) = mfg.find_operation(op_id).and_then(|(si, _)| mfg.setups.get(si)).and_then(|setup| super::manufacture_zero::finding(s, setup))
    else {
        return toolpath;
    };
    let mut held = (*toolpath).clone();
    held.findings.push(finding);
    Arc::new(held)
}

/// The operations whose toolpath a thread is making now, by session: [`Making::start`] holds one
/// while it is made, and a thread asking for the same one waits for it ([`made_toolpath`]).
static MAKING: (Mutex<Vec<Making>>, std::sync::Condvar) = (Mutex::new(Vec::new()), std::sync::Condvar::new());

/// How long a thread waiting for another's toolpath sleeps before it looks again (at the kept
/// toolpaths, and at its own stop).
const MAKING_LOOK: std::time::Duration = std::time::Duration::from_millis(50);

/// An operation's toolpath being made by a thread: no other starts it meanwhile, and those waiting
/// are woken when its [`Claim`] is dropped (made, failed or stopped alike).
struct Making {
    session: u64,
    operation: String,
    /// What it is made from ([`key_kept`]): one edited in an open form is another toolpath than the
    /// one of its values before, and neither waits for the other.
    key: Option<u64>,
    /// The stop its thread listens to, by its address: whose work it is part of ([`let_go_of`]).
    stop: Option<usize>,
    /// Which claim it is: one let go ([`let_go_of`]) may have been taken by another thread since.
    claim: u64,
}

/// A thread's own hold on the toolpath it makes ([`Making`]).
struct Claim(u64);

impl Making {
    /// Marks `operation` of `session`, made from `key`, as being made here for the work that `stop`
    /// ends, or (another thread making it) waits a little and gives `None`: the caller looks at the
    /// kept toolpaths and its stop again.
    fn start(session: u64, operation: &str, key: Option<u64>, stop: Option<&AtomicBool>) -> Option<Claim> {
        static CLAIMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let (list, woken) = &MAKING;
        let mut making = list.lock().unwrap_or_else(|p| p.into_inner());
        if making.iter().any(|m| m.session == session && m.operation == operation && m.key == key) {
            let _ = woken.wait_timeout(making, MAKING_LOOK);
            return None;
        }
        let claim = CLAIMS.fetch_add(1, Ordering::Relaxed);
        making.push(Making { session, operation: operation.to_string(), key, stop: stop.map(address), claim });
        Some(Claim(claim))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let (list, woken) = &MAKING;
        let mut making = list.lock().unwrap_or_else(|p| p.into_inner());
        making.retain(|m| m.claim != self.0);
        woken.notify_all();
    }
}

fn address(stop: &AtomicBool) -> usize {
    std::ptr::from_ref(stop).addr()
}

/// The toolpaths that the worker told to stop by `stops` ([`GenerateJob::run_each`]) still holds
/// are free to be made again, those it was making on the way to one it was asked for included: the
/// next Generate doesn't wait for a worker that is minutes from hearing its stop.
/// Whatever that worker makes after its stop is never kept.
pub fn let_go_of(stops: &[AtomicBool]) {
    let theirs: Vec<usize> = stops.iter().map(address).collect();
    let (list, woken) = &MAKING;
    let mut making = list.lock().unwrap_or_else(|p| p.into_inner());
    making.retain(|m| m.stop.is_none_or(|s| !theirs.contains(&s)));
    woken.notify_all();
}

/// [`toolpath_with`] before the setup's zero is looked at. Every operation gives a toolpath
/// (George, 2026-12-08: "the programmer takes all responsibility"): one the strategy can't make
/// is an empty toolpath carrying a [`FindingKind::NotMade`] that says why, kept like any
/// other until what it depends on changes. Only an operation that isn't in the program, or a
/// stop ([`STOPPED`], never kept), is an error.
fn made_toolpath(s: &Session, st: &ModelState, op_id: &str, stop: Stop<'_>) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    if let Some(why) = super::manufacture_paste::waits_for_picks(s, op_id) {
        return Err(why);
    }
    // One thread makes an operation's toolpath at a time: another asking for it meanwhile (the
    // in-process stock view and Generate both start on opening a file, Bill 2026-12-19: every
    // toolpath of the big plate was made twice at once) waits and takes the toolpath it keeps.
    let _making = loop {
        if let Some((t, stats)) = cached(s, st, op_id) {
            stop.report(1.0);
            return Ok((t, stats, true));
        }
        if stopped(stop) {
            return Err(STOPPED.into());
        }
        let key = key_kept(s, op_id, &Files::now(s)).map(|(key, _)| key);
        if let Some(making) = Making::start(s.uid, op_id, key, stop.flag()) {
            break making;
        }
    };
    kernel_hears(stop, || make_and_keep(s, st, op_id, stop))
}

/// Keeps the toolpath the job file has for `op_id`, if it still holds; makes nothing.
pub(super) fn take_saved(s: &Session, st: &ModelState, op_id: &str) {
    if super::manufacture_saved_toolpaths::saved(s, st, op_id).is_some() {
        // Made from the file's: nothing it reads has to be made first.
        let _ = made_toolpath(s, st, op_id, Stop::NEVER);
    } else {
        status::file_one_changed(s, op_id);
    }
}

/// [`made_toolpath`] once this thread is the one making it: made, and kept unless `stop` was set
/// before it was done.
fn make_and_keep(s: &Session, st: &ModelState, op_id: &str, stop: Stop<'_>) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    let started = web_time::Instant::now();
    // The fixture files as read before any fixture's shape is: one changed while the toolpath is
    // made leaves it out of date, never current round the old shape (Verify Vera).
    let files = stamps_now(s);
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id).ok_or_else(|| format!("no operation {op_id:?}"))?;
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    solidcraft_cam_surface::stage_times::begin(&format!("generate (whole): {}", op.name));
    // Heights given as references are worked out again now; one that can't be keeps its last
    // absolute height and becomes a finding.
    let mut clock = solidcraft_cam_surface::stage_times::Clock::new("generate (whole)");
    let (resolved, unresolved) = {
        let fixtures = |from: &_| super::manufacture_height_levels::fixture_level(s, st, setup, op, from, &|| stopped(stop));
        super::manufacture_heights::resolved_operation(st, &super::manufacture_heights::measurable(s, setup), op, &fixtures)
    };
    clock.lap("heights read from the model");
    // Stopped while a vise was read: its height is not lost, it was not read.
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let op = resolved.as_ref().unwrap_or(op);
    // A Manual NC entry has no tool (plan "Manual NC"); every other strategy needs its tool.
    let manual = solidcraft_doc::manufacture::is_manual_nc(op);
    let tool = if manual { None } else { mfg.tool(&op.tool) };
    let frame = Frame::of_operation(&setup.wcs, op);
    let made = match (tool, &frame) {
        (None, _) if !manual => Err(format!("its tool {:?} is not in the program", op.tool)),
        (_, Ok(frame)) => strategy_toolpath(s, st, (si, oi), op, tool, frame, stop),
        (_, Err(why)) => Err(why.clone()),
    };
    clock.lap("strategy (with in-process stock)");
    // A stop is never kept, nor turned into a finding: the operation is simply not made yet.
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    stop.report(1.0);
    let (raw, mut used, bodies_read, stock) = match made {
        Ok(made) => made,
        Err(why) => (Arc::new(not_generated(op, height_words(why))), Vec::new(), None, StockUse::default()),
    };
    // Made just now (not kept from before): what the heights and the stock read go with it.
    let raw = if bodies_read.is_none() {
        let model = super::manufacture_own_model::model_of(st, setup, op);
        let model_said = super::manufacture_own_model::findings(op, &model);
        used.extend(model.bodies);
        used.extend(super::manufacture_heights::bodies_read(op));
        used.extend(super::manufacture_boundary::bodies_read(op));
        used.extend(setup.stock.bodies());
        let gone = bodies_gone(st, setup, op, &raw);
        if unresolved.is_empty() && gone.is_empty() && model_said.is_empty() {
            raw
        } else {
            let mut raw = (*raw).clone();
            let at = raw.moves.first().map_or([0.0; 3], |m| m.to);
            let said = |u: super::manufacture_heights::Unresolved| FindingKind::HeightUnresolved { height: u.height.to_string(), why: u.why };
            raw.findings.extend(unresolved.into_iter().map(|u| Finding { at, kind: said(u) }));
            raw.findings.extend(gone);
            raw.findings.extend(model_said);
            Arc::new(raw)
        }
    } else {
        raw
    };
    // The hand edits, run on it and checked (`manufacture_toolpath_edit`). A Manual NC entry
    // takes no edits (`doc::manufacture` refuses them): it has no tool, so it skips them here.
    let mut toolpath = match (tool, &frame) {
        (Some(tool), Ok(frame)) => super::manufacture_toolpath_edit::edited(st, setup, op, tool, frame, &raw),
        _ => (*raw).clone(),
    };
    clock.lap("hand edits run and checked");
    import_findings(setup, op, tool, super::manufacture_import_compare::original_tool(mfg, setup, op), &mut toolpath);
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let paths = Arc::new(display_paths(&wcs, &toolpath));
    clock.lap("display paths");
    let axis = tool_axis(&wcs, &toolpath);
    let findings = Arc::new(placed_findings(&wcs, &toolpath));
    let mut stats = stats_of(&toolpath);
    let motion = solidcraft_cam_sheet::motion::of_toolpath(&toolpath);
    let upright = stands_upright(&toolpath);
    clock.lap("findings and stats");
    clock.report();
    stats.generate_time_s = started.elapsed().as_secs_f64();
    solidcraft_cam_surface::stage_times::print(&format!("generate (whole): {}: shown as the generate time", op.name), stats.generate_time_s);
    // With no hand edits it is the strategy's own: held once, not twice.
    let toolpath = if toolpath == *raw { raw.clone() } else { Arc::new(toolpath) };
    let bodies = match bodies_read {
        Some(b) => b,
        None => {
            used.extend(setup.part_bodies.iter().cloned());
            used.sort();
            used.dedup();
            used.into_iter().filter_map(|n| st.body(&n).map(|b| (n, b.body.clone()))).collect()
        }
    };
    // Again after the hand edits: the kernel work in them hears the stop too.
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    if let (Some((key, setup_id)), Some(edits)) = (key_in(s, mfg, op_id, files.as_deref()), edits_of(s, op_id)) {
        let own = key_with(s, mfg, op_id, false, files.as_deref()).map(|(k, _)| k);
        let (setups, operations) = read_for(mfg, si, oi);
        let picks = Picks::named(st, &setups, &operations, bodies.iter().map(|(name, _)| name.as_str()));
        let mut kept = store();
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cut = kept.iter().find(|e| e.session == s.uid && e.operation == op_id && same_cut(&e.toolpath, &toolpath)).map_or(made, |e| e.cut);
        kept.retain(|e| !(e.session == s.uid && e.operation == op_id && e.key == key && e.edits == edits));
        let raw = raw.clone();
        let draft = is_draft(s);
        // Full: drafts of operations the design doesn't have (a new operation's form cancelled)
        // go before any toolpath of the design's. A draft's own session holds its draft, so only
        // the design's tells.
        if kept.len() >= MAX_KEPT && !draft {
            let mfg = &s.doc.manufacture;
            kept.retain(|e| !(e.session == s.uid && e.draft && mfg.find_operation(&e.operation).is_none()));
        }
        status::make_room(&mut kept, s.uid, op_id, draft, MAX_KEPT);
        STORE_CHANGES.fetch_add(1, Ordering::Release);
        // One unfed toolpath an operation is enough, the last one used: a long one is many megabytes.
        kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op_id).for_each(|e| e.unfed = None);
        let StockUse { stock, from, unfed } = stock;
        kept.push(Entry {
            session: s.uid,
            made,
            cut,
            operation: op_id.to_string(),
            setup: setup_id,
            key,
            own,
            stock,
            from,
            unfed,
            edits,
            raw,
            bodies,
            picks,
            checked: Some(Checked::now(s, files)),
            toolpath: toolpath.clone(),
            stats: stats.clone(),
            motion,
            upright,
            paths,
            axis,
            findings,
            draft,
        });
        trim_unfed(&mut kept, MOST_UNFED);
    }
    Ok((toolpath, stats, false))
}

/// What a strategy makes of `op` (operation `oi` of setup `si`, its heights resolved) before the
/// hand edits: the toolpath, the bodies it read, (when kept from before) those bodies' shapes, and
/// what it read of the stock ([`StockUse`]).
/// An error says why nothing could be made, or that `stop` stopped it ([`STOPPED`]).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn strategy_toolpath(
    s: &Session,
    st: &ModelState,
    (si, oi): (usize, usize),
    op: &Operation,
    tool: Option<&Tool>,
    frame: &Frame,
    stop: Stop<'_>,
) -> std::result::Result<(Arc<Toolpath>, Vec<String>, Option<Vec<(String, Body)>>, StockUse), String> {
    // An adaptive level's separate pockets (2D adaptive, and each level of 3D adaptive) are
    // planned on the kernel's threads at once. Told once; later calls do nothing.
    solidcraft_cam_toolpath::adaptive::use_spreader(pieces_at_once);
    let mfg = &s.doc.manufacture;
    let setup = mfg.setups.get(si).ok_or("the toolpath's setup is gone")?;
    let op_id = op.id.as_str();
    // Only a Manual NC entry comes without its tool (`made_toolpath`).
    let need_tool = || tool.ok_or_else(|| format!("its tool {:?} is not in the program", op.tool));
    // An imported toolpath is read from the design, never made: its findings are red warnings
    // (not checked, model changed, moves missing, holder unproved) that post with it.
    if let Some(tool) = tool
        && let Some(t) = solidcraft_doc::manufacture_locked::toolpath(&s.doc.plugin_data, setup, op, tool, None)
    {
        return Ok((Arc::new(t), Vec::new(), None, StockUse::default()));
    }
    let sided = super::manufacture_probe_picks::by_sides(st, setup, op);
    let op = &*sided;
    let strategy = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(_) => return Err("simultaneous multi-axis strategies are not written yet".into()),
    };
    // The strategy's toolpath: kept when only the hand edits changed, else made again.
    let kept_raw = {
        let key = key_of(s, op_id);
        let kept = store();
        kept.iter()
            .filter(|e| e.session == s.uid && e.operation == op_id)
            .find(|e| strategy_current(Some(st), e, &key))
            .map(|e| (e.raw.clone(), e.bodies.clone(), StockUse { stock: e.stock, from: e.from.clone(), unfed: e.unfed.clone() }))
    };
    if let Some((raw, bodies, stock)) = kept_raw {
        return Ok((raw, Vec::new(), Some(bodies), stock));
    }
    // Kept in the job file, made from the very same: taken as it is.
    if let Some((raw, bodies)) = super::manufacture_saved_toolpaths::saved(s, st, op_id) {
        return Ok((Arc::new(raw), Vec::new(), Some(bodies), StockUse::default()));
    }
    // A stop, dwell, comment or typed lines: nothing cut (plan "Manual NC").
    // A tool break check takes the tool of the operation before it (plan "Manual NC finish").
    if matches!(strategy, Strategy::ManualNc(_)) {
        let mut tp = solidcraft_doc::manufacture::model::ManualNc::toolpath(op)?;
        solidcraft_doc::manufacture::model::ManualNc::with_tool_before(&mut tp, tool_before(mfg, setup, oi));
        break_check_tool_known(mfg, &mut tp);
        return Ok((Arc::new(tp), Vec::new(), None, StockUse::default()));
    }
    // Contract only so far (plan "Dovetail pre-op OP 40"): nothing cut yet, said so.
    if matches!(strategy, Strategy::DovetailFlanks { .. }) {
        return Ok((Arc::new(not_generated(op, "dovetail flanks are not made yet".into())), Vec::new(), None, StockUse::default()));
    }
    let tool = need_tool()?;
    // Rest roughing reads what the operations before it leave: their toolpaths run through the
    // simulation's conservative stock (never less than is there).
    // The first one in a setup whose stock is a body reads that body's own shape; a body that is
    // a plain box is roughed as any box stock is.
    let roughs = matches!(strategy, Strategy::Adaptive3d { .. });
    let first_from_body = roughs && nothing_cut_before(mfg, si, oi) && matches!(setup.stock, Stock::Body { .. });
    let chain = rest_chain(mfg, si, oi).filter(|_| !(first_from_body && box_body(st, setup)));
    let stock_clock = std::time::Instant::now();
    let finishing = matches!(strategy, Strategy::Parallel3d { .. } | Strategy::Flow3d { .. } | Strategy::Blend3d { .. } | Strategy::SteepShallow3d { .. } | Strategy::Contour3d { .. });
    // A finishing operation whose stock can't be made still goes ahead, feeding its plunges from
    // the raw stock's top, a 2D contour with full laps, and a drill starting from the raw stock's
    // top (each said in a note); a stop still stops it.
    let trims = trims_to_stock(strategy);
    let over_stock = starts_over_stock(strategy);
    let lifts = super::manufacture_over_stock::links(strategy).is_some();
    // A stock body that can't be read is roughed as the box around it, said in a note.
    let goes_on = finishing || trims || over_stock || lifts || first_from_body;
    let mut unread: Option<String> = None;
    let before = match &chain {
        Some(chain) => {
            stop.report(0.0);
            let made = match stock_before(s, st, chain, si, oi, stop) {
                Ok(made) => Some(made),
                Err(why) if goes_on && !stopped(stop) => {
                    unread = Some(why);
                    None
                }
                Err(why) => return Err(why),
            };
            stop.report(STOCK_SHARE);
            made
        }
        None => None,
    };
    if chain.is_some() {
        solidcraft_cam_surface::stage_times::print("3D toolpath: in-process stock simulated", stock_clock.elapsed().as_secs_f64());
    }
    let from = if chain.is_some() { STOCK_SHARE } else { 0.0 };
    let share = |f: f64| stop.report(from + (1.0 - from) * f);
    let inner = only_flag(stop).with_progress(&share);
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    // 3D Adaptive's rest on a stock big enough that the usual grid can't tell a finished wall from
    // stock left on it reads what there is to cut by its columns, on a finer grid where it must.
    // Everything that keeps the tool out of stock stays with the usual one.
    let rests_at = match strategy {
        Strategy::Adaptive3d { tolerance, rest: true, .. } => Some(*tolerance),
        _ => None,
    };
    let mut finer = None;
    let closer = match (rests_at, &before, &chain) {
        (Some(tol), Some((usual, _)), Some(chain)) => {
            let usual = usual.after_setup(&setup.id).and_then(|stock| super::manufacture_surface::StockLeft::new(stock, setup, work_plane).ok());
            match usual.as_ref().and_then(|left| Some((left.finer_cell(tol)?, left.cell()))) {
                Some((cell, was)) if cell < was => {
                    let clock = std::time::Instant::now();
                    match stock_before_on(s, st, chain, si, oi, Some(cell), only_flag(stop)) {
                        Ok((ends, _)) => {
                            solidcraft_cam_surface::stage_times::print("3D toolpath: finer in-process stock for its walls", clock.elapsed().as_secs_f64());
                            finer = Some(ends);
                        }
                        Err(why) if stopped(stop) => return Err(why),
                        // As safe without it: it goes round the finished walls again.
                        Err(_) => {}
                    }
                    finer.as_ref()
                }
                Some(_) => before.as_ref().map(|(ends, _)| ends),
                None => None,
            }
        }
        _ => None,
    };
    let closer = closer
        .and_then(|ends| ends.after_setup(&setup.id))
        .and_then(|stock| super::manufacture_surface::StockLeft::new(stock, setup, work_plane).ok())
        .map(super::manufacture_surface::StockLeft::by_columns);
    let skipped = before.as_ref().map(|(_, k)| k.clone()).unwrap_or_default();
    let left = match before.as_ref().map(|(p, _)| {
        p.after_setup(&setup.id)
            .ok_or_else(|| "the simulation did not reach this setup".to_string())
            .and_then(|stock| super::manufacture_surface::StockLeft::new(stock, setup, work_plane))
            .map(|left| left.with_blank(chain.as_deref().and_then(|c| blank_setup(mfg, c)), setup, work_plane))
            .map(|left| left.with_closer(closer))
    }) {
        Some(Ok(left)) => Some(left),
        Some(Err(why)) if goes_on => {
            unread = Some(why);
            None
        }
        Some(Err(why)) => return Err(why),
        None => None,
    };
    // The 3D strategies have their own entry (`manufacture_surface`), which answers `None` for
    // every other strategy. Only rest roughing reads the stock left; finishing feeds its plunges
    // from above it afterwards.
    let rest_stock = if finishing { None } else { left.as_ref().map(|l| l as &dyn Remaining) };
    // Rest off: the whole block is roughed, but going straight down into it is judged on the stock
    // body's own shape, as it is with rest on. As the body stands before any toolpath, never less
    // than is there.
    let as_it_came = if roughs && chain.is_none() && matches!(setup.stock, Stock::Body { .. }) && !box_body(st, setup) {
        match stock_before(s, st, &[si], si, 0, only_flag(stop)) {
            Ok((ends, _)) => Some(ends),
            Err(why) if stopped(stop) => return Err(why),
            Err(_) => None,
        }
    } else {
        None
    };
    let body_stock =
        as_it_came.as_ref().and_then(|p| p.after_setup(&setup.id)).and_then(|stock| super::manufacture_surface::StockLeft::new(stock, setup, work_plane).ok());
    // Stock given as a body or as an earlier setup's in-process stock: the strategies read
    // heights and face areas from the box around it, said so (go-through rule).
    let mut whole = matches!(setup.stock, Stock::Box { .. } | Stock::Cylinder { .. } | Stock::Tube { .. }).then(|| setup.stock.clone());
    let boxed = match strategy {
        Strategy::Engrave(_) | Strategy::Scribe { .. } => None,
        _ => super::manufacture::stock_as_box(s, setup).map(|b| {
            let why = said_of_box(strategy, op, &b);
            let mut all = b.stock.clone();
            if let Stock::Box { min, .. } = &mut all {
                min[2] = b.low;
            }
            whole = (!b.part_box).then_some(all);
            (Setup { stock: b.stock, ..setup.clone() }, why, b.part_box)
        }),
    };
    // Where it may come down at rapid beside the metal: none where the part's box stands in for
    // stock that can't be measured.
    let room = super::manufacture_open_air::asks(strategy)
        .then(|| super::manufacture_open_air::room(setup, &setups_before(&s.doc.manufacture, setup)))
        .filter(|_| whole.is_some());
    let cut_setup = boxed.as_ref().map_or(setup, |(su, _, _)| su);
    // Holes the stock before the operation still fills. A stock that can't be read says no, and the
    // holes are cut as they stand in the part.
    // A roughing that reads no stock (rest off, or first on a plain block) takes the block as whole, or
    // the stock body as it came; a tube is open down its middle.
    let filled = |at: [f64; 2], z: f64| match left.as_ref().or(body_stock.as_ref()) {
        Some(l) => matches!(l.top_near(at[0], at[1], 0.0), Ok(Some(top)) if top > z),
        None => roughs && !matches!(setup.stock, Stock::Tube { .. }),
    };
    // An operation before it changed. The toolpath made last time from the same operation, tool,
    // setup and bodies stands when the stock is the very same (a feed or a speed changed, most
    // often) or, wherever it changed, still answers everything the strategy asked of it as it
    // did; of a finishing one all but its feeding down stands while the holes it asked about are
    // as they were.
    let stock = before.as_ref().and_then(|(p, skipped)| stock_read(p, &setup.id, skipped)).filter(|_| left.is_some());
    // The finer one can tell apart cuts the usual one can't.
    let stock = match &finer {
        Some(finer) => stock.zip(stock_read(finer, &setup.id, &skipped)).map(|two| {
            let mut h = DefaultHasher::new();
            two.hash(&mut h);
            h.finish()
        }),
        None => stock,
    };
    let own = chain.as_ref().and_then(|_| own_key(s, op_id));
    let cut_before = oi > 0 || matches!(setup.stock, Stock::FromSetup { .. });
    let inputs = inputs_of(op, cut_setup, boxed.as_ref().map(|(_, why, part)| (why.as_slice(), *part)), &skipped, (cut_before, room));
    let last = own.and_then(|own| {
        let kept = store();
        let same = || {
            kept.iter()
                .rev()
                .filter(|e| e.session == s.uid && e.operation == op_id && e.own == Some(own))
                .filter(|e| e.from.as_ref().is_some_and(|f| f.inputs == inputs) && bodies_unchanged(st, &e.bodies, &e.picks))
        };
        // One made from this very stock first, else the newest.
        let e = same().find(|e| e.stock == stock).or_else(|| same().next())?;
        Some((e.raw.clone(), e.bodies.clone(), e.stock, e.from.clone(), same().find_map(|e| e.unfed.clone())))
    });
    let mut unfed = None;
    if let Some((raw, bodies, was, from, kept_unfed)) = last {
        let answers = |asked: &super::manufacture_surface::Asked| left.as_ref().is_some_and(|left| left.answers_the_same(asked, &|| stopped(stop)));
        if stock.is_some() && (was == stock || from.as_ref().and_then(|f| f.asked.as_ref()).is_some_and(answers)) {
            solidcraft_cam_surface::stage_times::print("nothing it reads of the stock changed: toolpath kept", 0.0);
            return Ok((raw, Vec::new(), Some(bodies), StockUse { stock, from, unfed: kept_unfed }));
        }
        unfed = kept_unfed.filter(|u| finishing && (u.2.count() == 0 || answers(&u.2)));
        if stopped(stop) {
            return Err(STOPPED.into());
        }
    }
    // 3D Adaptive and the 3D finishing keep clear of the setup's fixtures as 2.5D does.
    let made_3d = if let Some(kept) = &unfed {
        solidcraft_cam_surface::stage_times::print("only the feeding down to the stock is done again", 0.0);
        Some((kept.0.clone(), kept.1.clone()))
    } else {
        let fixtures = match strategy {
            Strategy::Adaptive3d { .. }
            | Strategy::Parallel3d { .. }
            | Strategy::Flow3d { .. }
            | Strategy::Blend3d { .. }
            | Strategy::SteepShallow3d { .. }
            | Strategy::Contour3d { .. } => {
                fixtures_of(s, st, setup, op, stop)
            }
            _ => None,
        };
        let made = super::manufacture_surface::generate_3d_with(
            st,
            &mfg.setups,
            cut_setup,
            op,
            tool,
            rest_stock,
            body_stock.as_ref().map(|l| l as &dyn Remaining),
            fixtures.as_ref().map(|(f, _, _)| f as &(dyn solidcraft_cam_toolpath::fixtures::Fixtures + Sync)),
            (left.is_some() || roughs).then_some(&filled as super::manufacture_surface::Filled<'_>),
            super::manufacture_surface::machine_of(mfg, setup),
            inner,
        )?;
        made.map(|(mut t, mut used)| {
            if let Some((_, notes, bodies)) = fixtures {
                t.findings.extend(notes);
                used.extend(bodies);
            }
            (t, used)
        })
    };
    let mut heights_said = false;
    let (mut raw, mut used) =
        match made_3d {
            Some(mut made) => {
                if first_from_body && let Some(why) = unread.take() {
                    let at = made.0.moves.first().map_or([0.0; 3], |m| m.to);
                    let text = format!("The box around the stock body was roughed: its own shape could not be read ({why})");
                    made.0.findings.push(Finding { at, kind: FindingKind::note(text, &[]) });
                }
                if let (Some(tol), Some(left)) = (rests_at, &left)
                    && cut_before
                    && !left.tells_walls(tol)
                    && let Some(first) = made.0.moves.first()
                {
                    made.0.findings.push(Finding { at: first.to, kind: FindingKind::note(WALLS_AGAIN, &[]) });
                }
                if finishing {
                    // Made without the stock it should have read, or asked too much of it: not kept.
                    if unfed.is_none()
                        && let Some(asked) = left.as_ref().and_then(|l| l.asked())
                        && !stopped(stop)
                    {
                        unfed = Some(Arc::new((made.0.clone(), made.1.clone(), asked)));
                    }
                    let t = std::time::Instant::now();
                    feed_finishing(setup, op, tool, work_plane, left.as_ref(), unread.take(), &mut made.0, stop);
                    solidcraft_cam_surface::stage_times::print("3D toolpath: feed plunges over the stock left", t.elapsed().as_secs_f64());
                    // Stopped, its stock was only partly looked at: never kept as finished.
                    if stopped(stop) {
                        return Err(STOPPED.into());
                    }
                }
                made
            }
            None => {
                let mut clock = solidcraft_cam_surface::stage_times::Clock::new("2.5D toolpath");
                // What it is made from. A pick on a body that isn't in that is left out, and said.
                let model = super::manufacture_own_model::made_from(st, setup, op);
                let mut said_of_model = Vec::new();
                let on_model = if model.is_part {
                    None
                } else {
                    let (on, said) = super::manufacture_own_model::picked_on(st, &model, strategy)?;
                    said_of_model = said;
                    let mut o = op.clone();
                    if let OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } = &mut o.kind {
                        *s = on;
                    }
                    Some(o)
                };
                let op = on_model.as_ref().unwrap_or(op);
                let strategy = strategy_of(op).unwrap_or(strategy);
                let (mut geometry, mut used, picks) = geometry_of(st, setup, &model.bodies, frame, strategy, tool, inner)?;
                clock.lap("the picks and the part round them read");
                // A named thread gives the sizes the operation leaves blank.
                let (named, named_notes) = super::manufacture_thread_name::sized(op);
                let op = &*named;
                // Before `start_over_stock`, with the operation's own heights: under a raised top a
                // hole drilled right through would not count as through (Verify Vera on #689).
                bore_starts(s, st, setup, oi, frame, strategy, true, &mut geometry, stop);
                let mut picks = picks;
                tap_stops(s, st, setup, oi, frame, (strategy, tool), true, (&mut geometry, &mut picks), stop);
                if stopped(stop) {
                    return Err(STOPPED.into());
                }
                let probed = match strategy {
                    Strategy::Probe(p) => super::manufacture_probe_picks::read(s, st, setup, (oi, work_plane), frame, p, tool, &mut geometry, &mut used, stop)?,
                    _ => Vec::new(),
                };
                if let Strategy::Bore { passes, .. } = strategy {
                    cone_reaches(st, &model.bodies, frame, tool, passes, stop, &mut geometry);
                }
                let OtherParts { parts, read, findings: mut not_kept } = other_parts(st, setup, &model.bodies, frame, strategy, &used, stop);
                if stopped(stop) {
                    return Err(STOPPED.into());
                }
                // One red line a body: the picks' own reading may have named it already.
                let body = |f: &Finding| if let FindingKind::PartNotKept { body, .. } = &f.kind { Some(body.clone()) } else { None };
                not_kept.retain(|f| !picks.iter().any(|p| body(p).is_some() && body(p) == body(f)));
                used.extend(read);
                geometry.other_parts = parts;
                if let Strategy::Face { outline, boundary, passes, .. } = strategy {
                    let picks = boundary.is_none().then_some(&outline[..]);
                    let (walls, unread) = stands_over_face(st, &model.bodies, frame, tool, picks, passes, geometry.part_top, stop);
                    if stopped(stop) {
                        return Err(STOPPED.into());
                    }
                    geometry.own_part = walls;
                    not_kept.extend(unread);
                }
                if !model.is_part {
                    // The machine holds the part all the same: all but the flutes keep off it.
                    let left: Vec<&String> = setup.part_bodies.iter().filter(|n| !model.bodies.contains(n)).collect();
                    let real = part_prisms(st, setup, frame, &left, strategy, stop);
                    if stopped(stop) {
                        return Err(STOPPED.into());
                    }
                    geometry.real_part = real.parts;
                    not_kept.extend(real.findings);
                    used.extend(setup.part_bodies.iter().cloned());
                    not_kept.extend(said_of_model);
                }
                // The bodies the earlier toolpaths it reads were made from: one of them changing
                // changes what is there before it (Verify Vera on #694). After `other_parts`, which
                // leaves out the bodies already listed.
                if reads_earlier(setup, oi) {
                    for from in setups_before(&s.doc.manufacture, setup).into_iter().chain([setup]) {
                        used.extend(from.part_bodies.iter().chain(&from.fixture_bodies).cloned());
                        used.extend(from.stock.bodies());
                        used.extend(from.operations.iter().filter_map(|o| o.model.as_ref()).flat_map(|m| m.bodies.iter().cloned()));
                    }
                }
                clock.lap("the other bodies and what stands before it");
                let trim_stock = if trims { rest_stock } else { None };
                let lifted = if over_stock { start_over_stock(cut_setup, op, tool, work_plane, left.as_ref(), unread.take(), &mut geometry) } else { None };
                let (op, tops, lift_notes) = match &lifted {
                    Some(l) => (&l.op, Some(&l.tops), l.notes.clone()),
                    None => (op, None, Vec::new()),
                };
                // The 2.5D strategies ask the same flag through their own crate's handle.
                let quit = stop.flag().map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
                let mut raw = match strategy {
                    // Engraving has its own crate: the text's font and the control's engraving cycle.
                    Strategy::Engrave(_) => solidcraft_cam_engrave::toolpath(op).map_err(|e| e.to_string())?,
                    // So has scribing: imported curves followed on the part's exact faces.
                    // It never refuses: what it can't scribe is named in its findings.
                    Strategy::Scribe { .. } => match super::manufacture_scribe::toolpath(s, st, setup, op, tool, frame, inner) {
                        Some((toolpath, read)) => {
                            used.extend(read);
                            toolpath
                        }
                        None => super::manufacture_scribe::nothing_scribed(op, "this scribe toolpath does not have a fixed tool axis"),
                    },
                    // The 2.5D strategies keep the tool clear of the setup's fixtures, by the
                    // operation's avoid distances; a fixture it ignores is a note instead.
                    _ => match fixtures_of(s, st, setup, op, stop) {
                        Some((fixtures, notes, bodies)) => {
                            used.extend(bodies);
                            if let Some((room, stock)) = room.zip(whole.as_ref()) {
                                geometry.metal = super::manufacture_open_air::metal(st, setup, stock, work_plane.as_ref(), &fixtures, room);
                                // Any of them grown is in the way of coming down.
                                used.extend(setup.part_bodies.iter().cloned());
                            }
                            let mut t =
                                solidcraft_cam_toolpath::generate_with(&Solidcore, cut_setup, op, tool, &geometry, trim_stock, Some(&fixtures), quit)
                                    .map_err(|e| e.to_string())?;
                            t.findings.extend(notes);
                            t
                        }
                        None => solidcraft_cam_toolpath::generate_with(&Solidcore, cut_setup, op, tool, &geometry, trim_stock, None, quit).map_err(|e| e.to_string())?,
                    },
                };
                clock.lap("the moves, with the fixtures");
                let (uncut, all_read) = floors_not_cut(st, &model.bodies, frame, strategy, tool, &raw);
                quiet_stretches(strategy, all_read && !uncut.iter().any(|f| matches!(f.kind, FindingKind::PickLeftOut { .. })), &mut raw);
                raw.findings.extend(uncut);
                clock.lap("floors left uncut looked for");
                clock.report();
                // What reading the picks found (an edge left out, a modelled chamfer the tool won't match).
                raw.findings.extend(picks);
                raw.findings.extend(probed);
                if let Strategy::Probe(p) = strategy {
                    raw.findings.extend(under_short_walls(s, st, setup, oi, work_plane, p, tool, &geometry.probe_targets, &raw.moves, stop)?);
                }
                raw.findings.extend(not_kept);
                raw.findings.extend(lift_notes);
                // Before the ways down are fed: a lifted move down starts from the new height.
                if let Some(links) = strategy_of(op).and_then(super::manufacture_over_stock::links)
                    && let Ok(feeds) = solidcraft_cam_toolpath::Feeds::of(op, tool)
                    && let Ok((_, hi)) = solidcraft_cam_toolpath::face::stock_extent(&cut_setup.stock, work_plane.as_ref())
                {
                    use super::manufacture_over_stock::{deep_first_cut, lift};
                    use solidcraft_cam_toolpath::ramp_start::ramps_from_stock;
                    let floor = geometry.threads.iter().map(|t| t.top).reduce(f64::min).map_or(links.floor, |t| links.floor.max(t));
                    let over = standing_stock(left.as_ref(), 0.5 * tool.diameter.max(0.0), &raw.moves, hi[2], cut_before);
                    let deep = super::manufacture_heights::passes_of(&op.kind).and_then(|p| deep_first_cut(p, &raw.moves, &over));
                    let lifted = lift(&mut raw.moves, &over, floor, feeds.plunge);
                    heights_said = deep.is_some() || lifted.is_some();
                    raw.findings.extend(deep.into_iter().chain(lifted));
                    let radius = 0.5 * tool.diameter.max(0.0);
                    ramps_from_stock(&mut raw.moves, radius, feeds.plunge, &|_, at, beside| over.open_at(at, beside), quit)
                        .map_err(|_| STOPPED.to_string())?;
                }
                raw.findings.extend(straight_into_stock(strategy, tool, left.as_ref(), (cut_setup, oi, work_plane), &raw.moves, quit)?);
                if let Some(tops) = tops
                    && !matches!(strategy, Strategy::Drill { .. })
                    && let Ok(feeds) = solidcraft_cam_toolpath::Feeds::of(op, tool)
                {
                    let through = super::manufacture_surface::feed_down_into_stock(&mut raw.moves, tops, 0.5 * tool.diameter.max(0.0), feeds.plunge);
                    let mut closed = holes_not_open(strategy, tops, &raw.moves, tool, &geometry.threads);
                    closed.retain(|h| h.sure || !opened_before(s, st, setup, oi, frame, h.ends, 0.5 * tool.diameter.max(0.0), stop));
                    if stopped(stop) {
                        return Err(STOPPED.into());
                    }
                    raw.findings.extend(closed.into_iter().map(|h| Finding { at: h.at, kind: FindingKind::HoleNotOpen { stands: h.stands } }));
                    raw.findings.extend(fed_through_stock(strategy, tops, &through));
                }
                if trims && let Some(why) = unread.take() {
                    let at = raw.moves.first().map_or([0.0; 3], |m| m.to);
                    let text = format!("Roughing passes cut full laps: the stock left could not be read ({why})");
                    raw.findings.push(Finding { at, kind: FindingKind::note(text, &[]) });
                }
                raw.findings.extend(named_notes);
                (raw, used)
            }
        };
    match boxed {
        // The part's top standing in for the stock's: red, held at Post.
        Some((_, why, true)) => {
            let red = |why| Finding { at: [0.0; 3], kind: FindingKind::HeightUnresolved { height: "stock top".into(), why } };
            raw.findings.extend(why.into_iter().map(red));
        }
        Some((_, notes, false)) => raw.findings.extend(notes.iter().map(|n| Finding { at: [0.0; 3], kind: FindingKind::note(n, &[]) })),
        None => {}
    }
    let first = raw.moves.first().map_or([0.0; 3], |m| m.to);
    // One that only checks its heights over the stock rests on nothing, and more stock lifts it
    // more: an operation before that could not be read is named only when it did.
    let skipped = if lifts && !trims && !over_stock && !heights_said { Vec::new() } else { skipped };
    raw.findings.extend(skipped.into_iter().map(|(operation, why)| Finding { at: first, kind: FindingKind::RestSkipped { operation, why } }));
    // A rest toolpath also depends on the bodies the setups before it cut and start from.
    for k in chain.iter().flatten() {
        if let Some(su) = mfg.setups.get(*k) {
            used.extend(su.part_bodies.iter().cloned());
            used.extend(su.stock.bodies());
            // And on the bodies the toolpaths in them are made from in place of, or besides, the part.
            used.extend(su.operations.iter().filter_map(|o| o.model.as_ref()).flat_map(|m| m.bodies.iter().cloned()));
        }
    }
    // A finishing one's feeding asks at every plunge and is as quick to do again as to compare.
    if let (Some(left), false) = (&left, finishing) {
        let asked = left.asked().map_or("too many to keep".to_string(), |a| a.count().to_string());
        solidcraft_cam_surface::stage_times::print(&format!("questions asked of the stock: {asked}"), 0.0);
    }
    if let Some(u) = &unfed {
        let mb = (u.0.moves.len() * size_of::<solidcraft_doc::manufacture::model::Move>()) as f64 / 1e6;
        solidcraft_cam_surface::stage_times::print(&format!("kept before feeding: {} moves, {mb:.1} MB", u.0.moves.len()), 0.0);
    }
    let from = chain.is_some().then(|| Arc::new(StockFrom { inputs, asked: left.as_ref().filter(|_| !finishing).and_then(|l| l.asked()) }));
    Ok((Arc::new(raw), used, None, StockUse { stock, from, unfed }))
}

/// What a toolpath says of the box standing in for its stock. Only Face is told its area and first
/// pass come from it: the others cut their own picks, and a chamfer said to "cut some air" is a
/// warning about nothing. The raised bottom is said where a height is measured from it.
fn said_of_box(strategy: &Strategy, op: &Operation, stock: &super::manufacture::StockAsBox) -> Vec<String> {
    let mut said = Vec::new();
    if stock.part_box || matches!(strategy, Strategy::Face { .. }) {
        said.push(stock.note.clone());
    }
    if super::manufacture_heights::from_stock_bottom(op) {
        said.extend(stock.raised.clone());
    }
    said
}

/// What the strategy is given besides what [`own_key`] names, as one number: `op` with its
/// heights worked out, `setup` with its stock as a box where it had to be one (`note`: what is
/// said of it), the operations before it left out of its stock, which its findings name, and
/// whether anything was cut before it (`cut_before`), which [`standing_stock`] goes by where the
/// stock can't be read, with how far off the metal it may come down at rapid.
fn inputs_of(
    op: &Operation,
    setup: &Setup,
    note: Option<(&[String], bool)>,
    skipped: &[(String, String)],
    cut_before: (bool, Option<f64>),
) -> super::manufacture_surface::Digest {
    let mut op = op.clone();
    op.edits.clear();
    super::manufacture_surface::digest(&(op, &setup.stock, note, skipped, cut_before))
}

/// Everything an operation reads of the operations before it through their stock, as one number:
/// the material `ends` has at the end of `setup`, and those `skipped` (named in its findings).
fn stock_read(ends: &ProcessEnds, setup: &str, skipped: &[(String, String)]) -> Option<u64> {
    let mut h = DefaultHasher::new();
    ends.after_setup(setup)?.fingerprint().hash(&mut h);
    skipped.hash(&mut h);
    Some(h.finish())
}

/// Where a pocket's or a 2D adaptive's tool comes straight down into stock, the deepest such place:
/// told on what the operations before it (operation `oi` of `setup`) left, or on the raw stock while
/// none of them may have opened a way in. Nothing is said where one may have and it can't be read here.
fn straight_into_stock(
    strategy: &Strategy,
    tool: &Tool,
    left: Option<&super::manufacture_surface::StockLeft<'_>>,
    (setup, oi, work_plane): (&Setup, usize, Option<([f64; 3], [f64; 3], [f64; 3])>),
    moves: &[Move],
    stop: solidcraft_cam_toolpath::Stop,
) -> std::result::Result<Option<Finding>, String> {
    let (Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. }) = strategy else { return Ok(None) };
    let radius = 0.5 * tool.diameter.max(0.0);
    let hit = match left {
        Some(l) => {
            // A sliver already cut away may still show at a wall.
            let radius = (radius - 3.0 * l.wall_skin()).max(0.5 * radius);
            let between = |low, high| l.section(low, high, l.wall_skin().max(0.01)).ok();
            solidcraft_cam_toolpath::down_on_stock(moves, radius, l.floor_skin(), &|q| l.top_near(q[0], q[1], 0.0).ok().flatten(), &between, stop)
        }
        None if setup.operations.iter().take(oi).any(super::manufacture_over_stock::opens) => return Ok(None),
        None => {
            let stock = &setup.stock;
            let Ok((lo, hi)) = solidcraft_cam_toolpath::face::stock_extent(stock, work_plane.as_ref()) else { return Ok(None) };
            // What came before took the top down to this one's, at least.
            let top = if oi > 0 { hi[2].min(passes.top) } else { hi[2] };
            let round = match stock {
                Stock::Cylinder { center, radius, .. } if work_plane.is_none() => Some((*center, 0.0, *radius)),
                Stock::Tube { center, inner_radius, outer_radius, .. } if work_plane.is_none() => Some((*center, *inner_radius, *outer_radius)),
                _ => None,
            };
            let stands = |q: [f64; 2]| {
                let inside = match round {
                    Some((c, from, to)) => (from..=to).contains(&(q[0] - c[0]).hypot(q[1] - c[1])),
                    None => (0..2).all(|k| lo[k] <= q[k] && q[k] <= hi[k]),
                };
                inside.then_some(top)
            };
            solidcraft_cam_toolpath::down_on_stock(moves, radius, 0.0, &stands, &|_, _| None, stop)
        }
    };
    let hit = hit.map_err(|e| if matches!(e, solidcraft_cam_toolpath::ToolpathError::Cancelled) { STOPPED.to_string() } else { e.to_string() })?;
    Ok(hit.map(|(at, depth)| Finding { at, kind: FindingKind::StraightIntoStock { depth, no_ramp: passes.ramp_angle.is_none() } }))
}

/// The stock a 2D operation's heights must clear: what the operations before it left (`left`),
/// or, when that can't be read here, the raw stock everywhere (its top is `raw_top`).
fn standing_stock<'a>(
    left: Option<&'a super::manufacture_surface::StockLeft<'a>>,
    radius: f64,
    moves: &[Move],
    raw_top: f64,
    cut_before: bool,
) -> super::manufacture_over_stock::Standing<'a> {
    use super::manufacture_surface::StockTops;
    let at = moves.first().map_or([0.0; 3], |m| m.to);
    let (tops, skin, edge) = match left.filter(|l| l.top_near(at[0], at[1], radius).is_ok()) {
        Some(l) => (StockTops::Left(l), l.floor_skin(), 3.0 * l.wall_skin()),
        None => (StockTops::Raw(raw_top), 0.0, 0.0),
    };
    let blind = cut_before && matches!(tops, StockTops::Raw(_));
    super::manufacture_over_stock::Standing { tops, skin, edge, raw_top, radius, blind }
}

/// What [`start_over_stock`] found for an operation.
struct Lifted<'a> {
    /// The operation, an inside bore's heights raised over the material on it.
    op: Operation,
    tops: super::manufacture_surface::StockTops<'a>,
    notes: Vec<Finding>,
}

/// Where a drill, a thread mill or a bore may start: over the material really there when it runs
/// (`left`, the conservative in-process stock before it), read over the tool's whole diameter for
/// each hole drilled and over the whole hole for each bored. A counterbore cut before it leaves
/// the start down at the hole's own top; one cut after it does not. When the stock can't be read
/// (`unread` says why) the setup's raw stock top is used, which is never below the counterbore's,
/// and a note says so. `None` when there is no stock to speak of at all.
fn start_over_stock<'a>(
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>,
    left: Option<&'a super::manufacture_surface::StockLeft<'a>>,
    unread: Option<String>,
    g: &mut Geometry,
) -> Option<Lifted<'a>> {
    use super::manufacture_surface::StockTops;
    use solidcraft_cam_toolpath::drill::Standing;
    let first = g.holes.first().map(|h| h.at).or_else(|| g.bores.first().map(|b| b.at)).or_else(|| g.threads.first().map(|t| t.at)).unwrap_or(Vec2::new(0.0, 0.0));
    let radius = 0.5 * tool.diameter.max(0.0);
    let mut notes = Vec::new();
    // A start somebody set stands, over the stock or in it.
    let set = match strategy_of(op) {
        Some(Strategy::Drill { top: Some(t), feed_height, .. }) => Some((t.z, feed_height.unwrap_or(solidcraft_doc::manufacture::model::DEFAULT_DRILL_FEED_HEIGHT))),
        _ => None,
    };
    let (tops, skin) = match left.filter(|l| l.top_near(first.x, first.y, radius).is_ok()) {
        Some(l) => (StockTops::Left(l), l.floor_skin()),
        None => {
            let (_, hi) = solidcraft_cam_toolpath::face::stock_extent(&setup.stock, work_plane.as_ref()).ok()?;
            let why = unread.map(|w| format!(" ({w})")).unwrap_or_default();
            let text = format!("The stock left by the toolpaths before could not be read{why}: it starts from {}", if set.is_some() { "the Top as it is set" } else { "above the raw stock's top" });
            notes.push(Finding { at: [first.x, first.y, hi[2]], kind: FindingKind::note(&text, &[]) });
            (StockTops::Raw(hi[2]), 0.0)
        }
    };
    let mut worst: Option<([f64; 3], f64)> = None;
    for h in &mut g.holes {
        h.standing = tops.near_whole(h.at.x, h.at.y, radius).flatten().map(|top| Standing { top, skin });
        let Some((z, above)) = set else { continue };
        let stands = h.standing.map(|s| s.top).filter(|t| t.is_finite() && matches!(tops, StockTops::Left(_)));
        h.standing = Some(Standing { top: z, skin: 0.0 });
        let into = stands.map_or(0.0, |top| top - skin - h.r_plane(above));
        if into > RAPID_INTO && worst.is_none_or(|(_, w)| into > w) {
            worst = Some(([h.at.x, h.at.y, h.r_plane(above) + into], into));
        }
    }
    if let Some((at, into)) = worst {
        notes.push(Finding { at, kind: FindingKind::RapidsIntoStock { into } });
    }
    let mut op = op.clone();
    if matches!(strategy_of(&op), Some(Strategy::Bore { internal: true, .. })) {
        // Over the whole hole; on a cone the tool sticks out past the hole's edge.
        let across = |b: &BoreHole| b.cone.as_ref().map_or(0.5 * b.diameter, |c| solidcraft_cam_toolpath::bore_cone::swept_radius(c, tool));
        let standing = g.bores.iter().filter_map(|b| tops.near(b.at.x, b.at.y, across(b)).flatten()).reduce(f64::max);
        // Where its rapid down may end: over all that stands anywhere over the holes. Slots' and
        // pockets' walls are not read here, so with any of those the whole stock's top counts.
        if !g.bores.is_empty() && g.wall_loops.is_empty() && g.open_slots.is_empty() {
            let over: Option<Vec<Option<f64>>> = g.bores.iter().map(|b| tops.near_whole(b.at.x, b.at.y, across(b))).collect();
            g.bore_material_top = over.map(|o| o.into_iter().flatten().fold(f64::NEG_INFINITY, f64::max));
        }
        if let (Some(top), Some(p)) = (standing, super::manufacture_heights::passes_mut(&mut op.kind))
            && top > p.top + skin
        {
            p.top = top;
            p.retract_height = p.retract_height.max(top + super::manufacture_surface::PLUNGE_FROM);
            p.clearance_height = p.clearance_height.max(p.retract_height);
        }
    }
    Some(Lifted { op, tops, notes })
}

/// How deep in the stock a rapid may end before it is said (mm): less is the reading's own coarseness.
const RAPID_INTO: f64 = 0.05;

/// A hole a thread mill comes down into where stock may still stand.
struct Closed {
    /// Where it comes down, at the stock's top.
    at: [f64; 3],
    /// How deep it goes under that top.
    stands: f64,
    /// The hole's middle at its own top and as low as the tool goes in it.
    ends: [[f64; 3]; 2],
    /// Whether metal stands further in under the tool than the stock's reading can be out. Else it
    /// may only be an open hole's own wall, close beside the tool, or the ring a pilot leaves
    /// ([`opened_before`] tells them apart). Not told from the hole's modelled size: a tapped hole
    /// may be modelled at the thread's outside and drilled at its inside.
    sure: bool,
}

/// The holes of `threads` a thread mill cutting inside comes down into through stock that may
/// still stand there, at the feed as at a rapid: it can't cut its way down, so each is red.
/// Nothing for any other strategy, when the stock itself could not be read (its own note says so),
/// nor for less than the reader's skin.
fn holes_not_open(
    strategy: &Strategy,
    tops: &super::manufacture_surface::StockTops<'_>,
    moves: &[solidcraft_doc::manufacture::model::Move],
    tool: &Tool,
    threads: &[ThreadHole],
) -> Vec<Closed> {
    let (Strategy::ThreadMill { internal: true, .. }, super::manufacture_surface::StockTops::Left(left)) = (strategy, tops) else {
        return Vec::new();
    };
    let mut out: Vec<Option<Closed>> = threads.iter().map(|_| None).collect();
    let radius = 0.5 * tool.diameter.max(0.0);
    // `near` reads this much inside the tool's edge; a tool no wider than that is read at a point,
    // which a wall may cover.
    let inside = radius > left.wall_skin() + super::manufacture_surface::WALL_LEFT;
    for (at, stands) in super::manufacture_surface::comes_down_through(moves, tops, radius) {
        let off = |t: &ThreadHole| (t.at.x - at[0]).hypot(t.at.y - at[1]);
        let Some((k, t)) = threads.iter().enumerate().min_by(|a, b| off(a.1).total_cmp(&off(b.1))) else { continue };
        if stands <= left.floor_skin() || out[k].as_ref().is_some_and(|c| c.stands >= stands) {
            continue;
        }
        let low = at[2] - stands;
        let sure = inside && tops.near(at[0], at[1], radius).flatten().is_some_and(|top| top - low > left.floor_skin());
        out[k] = Some(Closed { at, stands, ends: [[t.at.x, t.at.y, t.top], [t.at.x, t.at.y, low]], sure });
    }
    out.into_iter().flatten().collect()
}

/// Whether the operations before operation `oi` of `setup`, in it and in those its stock comes
/// from, opened a hole (its `ends` in `frame`) wide enough for a tool of `radius`, or may have:
/// they cut all round at that radius at both ends, not only down the middle (a pilot the tool
/// won't go in). From one side the lower end is reached through the upper, two sides may each open
/// their half, and different operations may each cut some of the way round. A cutter counts by its
/// cutting diameter: a small drill's thicker shank opens nothing, and a drill only down to where
/// its point starts, for the cone it leaves is metal the thread mill can't come down through
/// (Verify Vera). `ends` are on the hole's middle, where a thread mill always comes down. Stock that comes with the hole
/// in it (a casting) has no operation that opened it, so a narrow one reads as not opened. `true`
/// too when `stop` stopped it.
#[allow(clippy::too_many_arguments)]
fn opened_before(s: &Session, st: &ModelState, setup: &Setup, oi: usize, frame: &Frame, ends: [[f64; 3]; 2], radius: f64, stop: Stop<'_>) -> bool {
    const ROUND: usize = 8;
    let program = &s.doc.manufacture;
    let before = setups_before(program, setup);
    let here = setup.operations.iter().take(oi).map(|o| (setup, o));
    let mut open = [[false; ROUND]; 2];
    for (from, earlier) in before.iter().flat_map(|x| x.operations.iter().map(|o| (*x, o))).chain(here).filter(|(_, o)| !o.suppressed) {
        let read = Frame::of_operation(&from.wcs, earlier).ok().zip(toolpath_with(s, st, &earlier.id, only_flag(stop)).ok());
        if stopped(stop) {
            return true;
        }
        let Some((f, (toolpath, _, _))) = read else { continue };
        let (cutter, point) = program.tool(&earlier.tool).map_or((0.0, 0.0), |t| (t.diameter / 2.0, drill_point(t)));
        for (end, open) in ends.iter().zip(&mut open) {
            for (k, open) in open.iter_mut().enumerate().filter(|(_, open)| !**open) {
                let (y, x) = (std::f64::consts::TAU * k as f64 / ROUND as f64).sin_cos();
                let p = f.point_in(frame.point_out([end[0] + radius * x, end[1] + radius * y, end[2]]));
                *open = solidcraft_cam_toolpath::bore::reaches(&toolpath.moves, cutter, [p[0], p[1], p[2] - point + UNDER_FLOOR], UNDER_FLOOR);
            }
        }
        if open == [[true; ROUND]; 2] {
            return true;
        }
    }
    false
}

/// The red line on each bore a probe measures with its tip past the wall's foot
/// ([`solidcraft_cam_toolpath::probe::past_the_foot`]) while the stock before this toolpath may
/// still stand there, or can't be read. The ball touches it before the wall. The stock is the
/// conservative copy: its own skin round the wall and off the foot is not counted, up to `RING`
/// round the wall; past that it can't be told. A bore whose wall reaches the tip reads no stock at
/// all. On the stock an earlier setup left, a bore or pocket still covered where the ball comes
/// down is said instead (the skin the first side stood on). Errs only when `stop` stopped it.
#[allow(clippy::too_many_arguments)]
fn under_short_walls(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>,
    probe: &solidcraft_doc::manufacture::model::Probe,
    tool: &Tool,
    targets: &[ProbeTarget],
    moves: &[solidcraft_doc::manufacture::model::Move],
    stop: Stop<'_>,
) -> std::result::Result<Vec<Finding>, String> {
    use solidcraft_cam_toolpath::probe::{WALL_MARGIN, past_the_foot, tool_bands};
    /// The squares (mm) the stock's section is read in.
    const SQUARE: f64 = 0.1;
    /// The widest ring (mm; .020 in) under the wall's edge that may go unread (Verify Vera).
    const RING: f64 = 0.508;
    let Ok(bands) = tool_bands(tool) else { return Ok(Vec::new()) };
    let past = past_the_foot(&Solidcore, probe, targets, &bands, moves);
    let into: Vec<([f64; 3], f64)> = match setup.stock {
        Stock::FromSetup { .. } => moves.iter().filter_map(goes_into).collect(),
        _ => Vec::new(),
    };
    if past.is_empty() && into.is_empty() {
        return Ok(Vec::new());
    }
    let ends = stock_before_operation(s, st, setup, oi, stop);
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let left = ends
        .as_ref()
        .ok()
        .and_then(|(ends, _)| ends.after_setup(&setup.id))
        .and_then(|stock| super::manufacture_surface::StockLeft::new(stock, setup, work_plane).ok());
    let stands = |p: &solidcraft_cam_toolpath::probe::PastFoot| -> Option<bool> {
        let left = left.as_ref()?;
        let (low, high) = (p.tip - WALL_MARGIN + left.floor_skin().min(WALL_MARGIN / 2.0), p.foot - left.floor_skin());
        let radius = p.radius - left.wall_skin() - left.section_spread(SQUARE);
        if !(high > low && radius > 0.0) {
            return None;
        }
        let there = Remaining::section(left, low, high, SQUARE).ok()?;
        let hole = Region2 { outer: Loop2::circle(p.center, radius), holes: Vec::new() };
        // One the kernel can't tell apart counts as there.
        let stands = there.iter().any(|r| Solidcore.regions_overlap(r, &hole, 1e-6) != Some(false))
            && !left.only_foil((p.center.x, p.center.y), radius, (low, high));
        // Clear inside, but the ring next to the wall is not looked at: too wide a one is no answer.
        (stands || p.radius - radius <= RING).then_some(stands)
    };
    // Any stock in the ball's way down: from its middle up as wide as the ball is, and under that on
    // the center line, where a floor left between the tip and the middle would stop it.
    let covered = |(at, ball): &([f64; 3], f64)| -> Option<bool> {
        let left = left.as_ref()?;
        let wide = left.wall_skin() + left.section_spread(SQUARE);
        let top = Remaining::top(left)?;
        let meets = |low: f64, radius: f64| -> Option<bool> {
            if top <= low {
                return Some(false);
            }
            let there = Remaining::section(left, low, top, SQUARE).ok()?;
            let way = Region2 { outer: Loop2::circle(Vec2::new(at[0], at[1]), radius), holes: Vec::new() };
            let meets = there.iter().any(|r| Solidcore.regions_overlap(r, &way, 1e-6) != Some(false));
            Some(meets && !left.only_foil((at[0], at[1]), radius, (low, top)))
        };
        if *ball <= wide {
            return None;
        }
        Some(meets(at[2] + ball, ball - wide)? || meets(at[2] + left.floor_skin(), SQUARE)?)
    };
    // Red, as the probe may come down on metal: Simulate and Post say only the red ones (Bill on
    // small-45, 2026-12-25: the program probed a covered bore with no word).
    let red = |at: [f64; 3], why: &str, lengths: Vec<f64>| Finding { at, kind: FindingKind::ProbeWarning { why: why.into(), lengths } };
    let mut said = Vec::new();
    let mut covering: Vec<[f64; 3]> = Vec::new();
    for i in &into {
        let text = match covered(i) {
            Some(false) => continue,
            Some(true) => "Stock may still stand over this one, where the probe comes down. Cut it before probing.",
            None => "Couldn't check for stock still standing over this one, where the probe comes down. Cut it before probing.",
        };
        covering.push(i.0);
        said.push(red(i.0, text, Vec::new()));
    }
    for p in past.iter().filter(|p| !covering.iter().any(|c| (c[0] - p.center.x).hypot(c[1] - p.center.y) < 1e-3)) {
        let text = match stands(p) {
            Some(false) => continue,
            Some(true) => "Stock may still stand under this hole's wall, where the probe goes ({} past it). Cut it before probing.",
            None => "Couldn't check for stock still standing under this hole's wall, where the probe goes ({} past it). Cut it before probing.",
        };
        said.push(red([p.center.x, p.center.y, p.tip], text, vec![p.foot - p.tip]));
    }
    if stopped(stop) { Err(STOPPED.into()) } else { Ok(said) }
}

/// Where a probe's cycle down inside a bore or pocket starts (the tip), with its ball's radius.
fn goes_into(m: &solidcraft_doc::manufacture::model::Move) -> Option<([f64; 3], f64)> {
    use solidcraft_doc::manufacture::model::ProbeCycle;
    match &m.kind {
        MoveKind::Probe { cycle: ProbeCycle::Bore { .. } | ProbeCycle::Pocket { .. }, stylus_radius, .. } => Some((m.to, *stylus_radius)),
        _ => None,
    }
}

/// What to say where an outside thread mill or bore comes down at a rapid `through` stock that may
/// still stand beside the boss (point, how much): an orange note at the first place, for it only
/// cuts more than it should. Nothing when the stock itself could not be read (its own note says
/// so), nor for less than the reader's skin. Inside a hole, [`holes_not_open`] speaks.
fn fed_through_stock(strategy: &Strategy, tops: &super::manufacture_surface::StockTops<'_>, through: &[([f64; 3], f64)]) -> Vec<Finding> {
    let super::manufacture_surface::StockTops::Left(left) = tops else { return Vec::new() };
    if !matches!(strategy, Strategy::ThreadMill { internal: false, .. } | Strategy::Bore { internal: false, .. }) {
        return Vec::new();
    }
    let deep = || through.iter().filter(|(_, d)| *d > left.floor_skin());
    let Some(&(at, _)) = deep().next() else { return Vec::new() };
    let most = deep().map(|(_, d)| *d).fold(0.0, f64::max);
    let text = "Feeds down through up to {} of material that may still stand beside the boss: rough round it first";
    vec![Finding { at, kind: FindingKind::note(text, &[most]) }]
}

/// A 3D finishing toolpath's plunges stopped just above the stock before it (`left`, the
/// conservative in-process stock), the rest fed ([`super::manufacture_surface::feed_into_stock`]).
/// With no stock left to read (`unread` says why, or the view can't be read), the setup's raw
/// stock top is used, and a note says so; with neither, every plunge is fed from the link height.
fn feed_finishing(
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>,
    left: Option<&super::manufacture_surface::StockLeft<'_>>,
    unread: Option<String>,
    toolpath: &mut Toolpath,
    stop: Stop<'_>,
) {
    use super::manufacture_surface::{FINISH_FROM, PLUNGE_FROM, StockTops, feed_into_stock, wider_parts};
    use solidcraft_doc::manufacture::model::ToolKind;
    if toolpath.moves.is_empty() {
        return;
    }
    let radius = 0.5 * tool.diameter.max(0.0);
    // A toolpath was made, so its feeds were read; failing that there is nothing to feed at.
    let Ok(feeds) = solidcraft_cam_toolpath::Feeds::of(op, tool) else { return };
    // The view must be one the stock's top can be read in: tried once at the first move.
    let first = toolpath.moves[0].to;
    let readable = left.filter(|l| l.top_near(first[0], first[1], radius).is_ok());
    let raw_top = || solidcraft_cam_toolpath::face::stock_extent(&setup.stock, work_plane.as_ref()).ok().map(|(_, hi)| hi[2]);
    let (tops, note) = match (readable, raw_top()) {
        (Some(left), _) if matches!(tool.kind, ToolKind::BallEndMill | ToolKind::BullNoseEndMill) && tool.taper_angle.is_none() => {
            let corner = if tool.kind == ToolKind::BallEndMill { radius } else { tool.corner_radius };
            (StockTops::Round { left, corner }, None)
        }
        (Some(l), _) => (StockTops::Left(l), None),
        (None, Some(top)) => (
            StockTops::Raw(top),
            Some(format!(
                "The stock left by the toolpaths before could not be read{}: plunges feed from above the raw stock's top. Check that the roughing has run",
                unread.map(|why| format!(" ({why})")).unwrap_or_default()
            )),
        ),
        (None, None) => (StockTops::Unknown, Some("No stock could be read: every plunge feeds from the link height".to_string())),
    };
    let clearance = if note.is_none() { FINISH_FROM } else { PLUNGE_FROM };
    // The shank and holder keep off the stock too, each at its own height.
    let highest = match &tops {
        StockTops::Raw(top) => Some(*top),
        _ => readable.and_then(solidcraft_cam_toolpath::remaining::Remaining::top),
    };
    let tops = StockTops::WholeTool { cutter: &tops, wider: wider_parts(tool), highest };
    let fed = feed_into_stock(&mut toolpath.moves, &tops, radius, clearance, feeds.cutting, feeds.plunge);
    if let Some(text) = note {
        toolpath.findings.push(Finding { at: first, kind: FindingKind::note(text, &[]) });
    }
    // Said at the top, and in place of the note below, which says less.
    if let Some(left) = readable {
        let t = std::time::Instant::now();
        let flag = stop.flag();
        let deep = left.unroughed(&toolpath.moves, radius, || flag.is_some_and(|f| f.load(Ordering::Relaxed)));
        solidcraft_cam_surface::stage_times::print("3D toolpath: stock no roughing took looked for", t.elapsed().as_secs_f64());
        match deep {
            Ok(Some(u)) => {
                toolpath.findings.insert(0, Finding { at: u.at, kind: FindingKind::StockNotRoughed { depth: u.depth, length: u.length } });
                return;
            }
            Ok(None) => {}
            // A stopped toolpath is thrown away.
            Err(_) if stopped(stop) => return,
            Err(why) => toolpath.findings.push(Finding {
                at: first,
                kind: FindingKind::note(format!("Not checked for stock no roughing took: the stock left could not be read all the way ({why})"), &[]),
            }),
        }
    }
    // Verify Vera (2026-12-10): a link planned through stock means the finishing tool cuts stock
    // no roughing took (roughing missing, or after it in the program). Said at the top.
    if let Some(at) = fed.through {
        toolpath.findings.insert(
            0,
            Finding {
                at,
                kind: FindingKind::note(
                    "This finishing toolpath cuts stock no roughing has taken: moves between passes that met it go up and over it. Check that the roughing runs before it",
                    &[],
                ),
            },
        );
    }
}

/// The setup's fixtures as `op`'s strategy keeps out of them, the notes for the fixtures it
/// ignores, and the design's fixture bodies read (so a change to one makes the toolpath out of
/// date). `None` when the setup models no fixture at all: nothing is kept out, and nothing is
/// claimed clear (the fixture findings say only what was checked). Stopped part way, the fixtures
/// are only partly read: the caller throws the toolpath away.
fn fixtures_of(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    stop: Stop<'_>,
) -> Option<(super::manufacture_fixture_keepout::FixtureKeepout, Vec<Finding>, Vec<String>)> {
    use super::manufacture_fixture_keepout::{Library, fixture_keepout_doubting, wcs_to_operation};
    if setup.workholding.is_empty() && setup.fixture_bodies.is_empty() {
        return None;
    }
    let to_frame = wcs_to_operation(op)?;
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let read = |names: &[String]| -> Vec<(String, Body)> { names.iter().filter_map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect() };
    let design = read(&setup.fixture_bodies);
    let stock = read(&setup.stock.bodies());
    let stock_box = fixture_stock_box(s, setup);
    let files = stamps_now(s);
    let library = Library::read(folder_of(s, files.as_deref()), files.as_deref());
    let keepout = fixture_keepout_doubting(setup, &design, &stock, (library, stock_box), &to_frame, &|| stopped(stop));
    let (keepout, notes) = keepout.for_operation(setup, op);
    Some((keepout, notes, design.into_iter().map(|(n, _)| n).collect()))
}

/// Where `t` (`op`'s toolpath, in its own frame) meets the setup's library fixtures, with no
/// avoid distance: real contact only. The design's fixture bodies are left out (the part check
/// measures them itself). With them, the library fixtures that could not be read, and those
/// checked as they are drawn whose numbers are not sure (`kept_off_as_drawn`). Nothing is looked
/// for where `reached` says no to the box they stand in, in the operation's frame. `copy` is the
/// motion, in the setup's coordinates, to the copy of the part it is cut in, if not the first.
///
/// # Errors
/// The operation's frame, a fixture section or the kernel refused, in words.
#[allow(clippy::too_many_arguments)]
pub(crate) fn library_fixture_hits(
    s: &Session,
    setup: &Setup,
    op: &Operation,
    copy: Option<&Frame>,
    tool: &Tool,
    t: &Toolpath,
    reached: &dyn Fn((Vec3, Vec3)) -> bool,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<(Vec<solidcraft_cam_toolpath::keep_clear::FixtureHit>, bool, Vec<(String, String)>), String> {
    let mut fixtures = LibraryFixtures::read(s, setup, op, copy, t, cancel)?;
    let (hits, more) = fixtures.hits(tool, reached)?;
    Ok((hits, more, fixtures.unread))
}

/// [`library_fixture_hits`] of `moves` written in the frame `to_frame` takes the setup's
/// coordinates to; `measures` is whether they probe a fixture.
///
/// # Errors
/// As [`library_fixture_hits`].
pub(crate) fn library_hits_from(
    s: &Session,
    setup: &Setup,
    to_frame: &[[f64; 4]; 4],
    tool: &Tool,
    (moves, measures): (&[Move], bool),
    reached: &dyn Fn((Vec3, Vec3)) -> bool,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<(Vec<solidcraft_cam_toolpath::keep_clear::FixtureHit>, bool, Vec<(String, String)>), String> {
    let mut fixtures = LibraryFixtures::read_from(s, setup, to_frame, (moves, measures), cancel);
    let (hits, more) = fixtures.hits(tool, reached)?;
    Ok((hits, more, fixtures.unread))
}

/// The library fixtures round one toolpath, read and placed, to be asked of one tool or of the same
/// one at several stick-outs.
pub(crate) struct LibraryFixtures {
    keepout: super::manufacture_fixture_keepout::FixtureKeepout,
    /// Each that was not read, or is only as drawn, and why.
    unread: Vec<(String, String)>,
    /// The toolpath's moves, a probing's down every side it measures, and the move each is of.
    moves: Vec<Move>,
    from: Vec<usize>,
}

impl LibraryFixtures {
    /// Round `t` as it is cut in `copy` ([`library_fixture_hits`]).
    ///
    /// # Errors
    /// The operation's work plane could not be read.
    pub(crate) fn read(
        s: &Session,
        setup: &Setup,
        op: &Operation,
        copy: Option<&Frame>,
        t: &Toolpath,
        cancel: &dyn Fn() -> bool,
    ) -> std::result::Result<Self, String> {
        use super::manufacture_fixture_keepout::{SAME_FRAME, then, wcs_to_operation, wcs_to_work_plane};
        let unread = || "the toolpath's work plane could not be read".to_string();
        let to_frame = wcs_to_operation(op).ok_or_else(unread)?;
        // Seen from the toolpath, the fixtures round a copy stand as far the other way.
        let back = copy.map_or(Some(SAME_FRAME), |m| wcs_to_work_plane(m.origin, m.x, m.z)).ok_or_else(unread)?;
        Ok(Self::read_from(s, setup, &then(&back, &to_frame), (&t.moves, measures_a_fixture(op)), cancel))
    }

    /// Round `moves`, as [`library_hits_from`] takes them.
    fn read_from(s: &Session, setup: &Setup, to_frame: &[[f64; 4]; 4], (moves, measures): (&[Move], bool), cancel: &dyn Fn() -> bool) -> Self {
        use super::manufacture_fixture_keepout::{Library, fixture_keepout_as_cut};
        use super::manufacture_soft_jaws as soft_jaws;
        let setup = &*super::manufacture_stock_joint::follow(s, setup);
        // Soft jaws as they are cut: the blank would stand in the pocket the part sits in.
        let held = if soft_jaws::wanted(&setup.workholding) { s.world_state().ok().map(|st| soft_jaws::held(setup, &st)) } else { None };
        // The design's fixture bodies are the part check's own, not asked about here: said as not read,
        // they would be said as not checked, which they are.
        let library = Setup { fixture_bodies: Vec::new(), ..setup.clone() };
        let files = stamps_now(s);
        let folder = folder_of(s, files.as_deref());
        let mut keepout =
            fixture_keepout_as_cut(&library, &[], Library::read(folder, files.as_deref()), fixture_stock_box(s, setup), to_frame, held.as_ref(), cancel);
        keepout.avoid = solidcraft_doc::manufacture::model::FixtureAvoid { radial: 0.0, axial: 0.0 };
        let as_drawn = keepout.doubted.iter().filter(|(_, why)| solidcraft_doc::manufacture::model::kept_off_as_drawn(why));
        let unread = keepout.unchecked.iter().chain(as_drawn).cloned().collect();
        // A probing goes down every side it measures: at each of those places, as Generate looked, so a
        // jaw moved in since is met here too (Verify Vera, 2026-12-26).
        let (moves, from) = solidcraft_cam_toolpath::probe::as_run(moves, measures);
        LibraryFixtures { keepout, unread, moves, from }
    }

    /// Whether every fixture was read; one that stands as drawn was.
    pub(crate) fn all_read(&self) -> bool {
        self.unread.iter().all(|(_, why)| solidcraft_doc::manufacture::model::kept_off_as_drawn(why))
    }

    /// Whether `tool`'s holder meets one of them: what [`Self::hits`] says of it, stopping at the first.
    /// Asked again, no wider tool than the first, as there.
    ///
    /// # Errors
    /// The kernel could not say.
    pub(crate) fn holder_meets(&mut self, tool: &Tool, reached: &dyn Fn((Vec3, Vec3)) -> bool) -> std::result::Result<bool, String> {
        if !self.keepout.extent().is_some_and(reached) {
            return Ok(false);
        }
        self.keepout.near(&self.moves, solidcraft_cam_toolpath::fixtures::reach_of(tool) + FIXTURE_BESIDE);
        solidcraft_cam_toolpath::keep_clear::holder_meets(&Solidcore, &self.keepout, tool, &self.moves).map_err(|e| e.to_string())
    }

    /// What `tool` meets of them, and whether there is more than is listed. Asked again, no wider
    /// tool than the first: the fixtures out of that one's reach are let go of.
    ///
    /// # Errors
    /// The kernel could not say.
    pub(crate) fn hits(
        &mut self,
        tool: &Tool,
        reached: &dyn Fn((Vec3, Vec3)) -> bool,
    ) -> std::result::Result<(Vec<solidcraft_cam_toolpath::keep_clear::FixtureHit>, bool), String> {
        if !self.keepout.extent().is_some_and(reached) {
            return Ok((Vec::new(), false));
        }
        let moves = &self.moves;
        let from = &self.from;
        self.keepout.near(moves, solidcraft_cam_toolpath::fixtures::reach_of(tool) + FIXTURE_BESIDE);
        let keepout = &self.keepout;
        let (mut hits, more) =
            solidcraft_cam_toolpath::keep_clear::fixture_hits(&Solidcore, keepout, tool, moves, LIBRARY_HITS).map_err(|e| e.to_string())?;
        for h in &mut hits {
            h.move_index = from.get(h.move_index).copied().unwrap_or(h.move_index);
        }
        // One cycle that meets a fixture on its way in and out is one hit, the deepest.
        let mut one: Vec<solidcraft_cam_toolpath::keep_clear::FixtureHit> = Vec::with_capacity(hits.len());
        for h in hits {
            match one.iter_mut().rev().take_while(|o| o.move_index == h.move_index).find(|o| o.fixture == h.fixture && o.body == h.body) {
                Some(o) if o.depth >= h.depth => {}
                Some(o) => *o = h,
                None => one.push(h),
            }
        }
        Ok((one, more))
    }
}

/// A key for everything [`library_fixture_hits`] reads of the library fixtures for `op`
/// (`fixture_keepout_key`: the setup's workholding, the library file and model files as they are
/// now, the stock box, the operation's frame); `None` when it cannot be told.
pub(crate) fn library_fixture_key(s: &Session, setup: &Setup, op: &Operation) -> Option<String> {
    use super::manufacture_fixture_keepout::{fixture_keepout_key, wcs_to_operation};
    let to_frame = wcs_to_operation(op)?;
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let files = stamps_now(s);
    Some(fixture_keepout_key(setup, folder_of(s, files.as_deref()), fixture_stock_box(s, setup), &to_frame))
}

/// How much further than its own widest a tool is taken to reach beside its moves, mm: more than
/// the fixtures are widened by when they are read.
const FIXTURE_BESIDE: f64 = 1.0;

/// The most fixture contacts [`library_fixture_hits`] names for one operation (each part of the
/// tool by itself, so up to three a move).
const LIBRARY_HITS: usize = 600;

/// The stock's box the library fixtures are placed round, for a body stock or an earlier setup's
/// result (a box, cylinder or tube stock is its own: `None`).
pub(crate) fn fixture_stock_box(s: &Session, setup: &Setup) -> Option<solidcraft_cam_fixture::StockBox> {
    match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::held_box("cam.operation.generate", s, setup).ok(),
        _ => None,
    }
}

/// The toolpath of an operation nothing could be made for: no moves, and one
/// [`FindingKind::NotMade`] at the zero of its frame saying `why`.
fn not_generated(op: &Operation, why: String) -> Toolpath {
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane,
        moves: Vec::new(),
        findings: vec![Finding { at: [0.0; 3], kind: FindingKind::NotMade { why, lengths: Vec::new() } }],
        control_profile: None,
    }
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
        generate_time_s: 0.0,
    }
}

/// The material a 2D chamfer operation is asked to take off the part, in its toolpath's frame,
/// read as the strategy reads it: each picked loop at its own height, from the sharp corner a
/// modelled chamfer replaced, the operation's width past the model's. A pointed tool's chamfer
/// is `whole` across the top and `whole / tan(half its tip angle)` down the wall; a stepped one
/// (any other tool) is 45°, and an edge round is a round of radius `whole`. The part check
/// measures the chamfer against the part less this, so the chamfer asked for is no gouge (the
/// coordinator, 2026-12-22). `None` for any other operation; `Some(Err)` says why a
/// chamfer's could not be read (the part is then checked as modelled, as before).
pub(crate) fn asked_chamfer(
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
) -> Option<std::result::Result<solidcraft_cam_sim::EdgeChamfer, String>> {
    use solidcraft_cam_sim::EdgeChamfer;
    let (strategy, plane) = match &op.kind {
        OperationKind::ThreeAxis(s) => (s, None),
        OperationKind::Positional { strategy, origin, x_axis, z_axis } => (strategy, Some((*origin, *x_axis, *z_axis))),
        OperationKind::MultiAxis(_) => return None,
    };
    let Strategy::Chamfer2d { width, profile, past_model, tip_offset, cusp, .. } = strategy else { return None };
    Some((|| {
        let frame = Frame::of_operation(&setup.wcs, op)?;
        let (g, _, _) = asked_geometry(st, setup, &frame, op, strategy, tool)?;
        let top = match g.top {
            Some(z) => z,
            None => solidcraft_cam_toolpath::face::stock_top(&setup.stock, plane.as_ref()).map_err(|e| e.to_string())?,
        };
        let pointed = tool.tip_angle.map(|a| a / 2.0).filter(|a| a.is_finite() && *a > 1e-3 && *a < std::f64::consts::FRAC_PI_2 - 1e-3);
        let one = |region: &Region2, opening: bool, z: f64, modelled: f64| -> std::result::Result<EdgeChamfer, String> {
            let z = if z.is_finite() { z } else { top };
            let whole = solidcraft_doc::manufacture::model::chamfer_whole_width(*width, if modelled.is_finite() { modelled } else { 0.0 }, *past_model);
            let (regions, openings) = if opening { (&[][..], std::slice::from_ref(region)) } else { (std::slice::from_ref(region), &[][..]) };
            match (profile.is_chamfer(), pointed) {
                (true, Some(half)) => EdgeChamfer::new(regions, openings, z, whole, whole / half.tan()),
                (true, None) => EdgeChamfer::new(regions, openings, z, whole, whole),
                (false, _) => EdgeChamfer::rounded(regions, openings, z, whole),
            }
            .map_err(|e| e.to_string())
        };
        let mut all: Option<EdgeChamfer> = None;
        let picks = g.regions.iter().enumerate().map(|(i, r)| (r, false, g.region_tops.get(i), g.region_chamfers.get(i)));
        let picks = picks.chain(g.openings.iter().enumerate().map(|(i, r)| (r, true, g.opening_tops.get(i), g.opening_chamfers.get(i))));
        for (r, opening, z, modelled) in picks {
            let c = one(r, opening, z.copied().unwrap_or(top), modelled.copied().unwrap_or(0.0))?;
            all = Some(match all {
                Some(a) => a.join(c).map_err(|e| e.to_string())?,
                None => c,
            });
        }
        // Edges chamfered on their own: only what is asked along them, so a cut into the rest of
        // the loop is still a gouge.
        for (i, oc) in g.open_chains.iter().enumerate() {
            let (z, modelled) = g.chain_levels.get(i).copied().unwrap_or((top, 0.0));
            let whole = solidcraft_doc::manufacture::model::chamfer_whole_width(*width, if modelled.is_finite() { modelled } else { 0.0 }, *past_model);
            let (down, round) = match (profile.is_chamfer(), pointed) {
                (true, Some(half)) => (whole / half.tan(), false),
                (true, None) => (whole, false),
                (false, _) => (whole, true),
            };
            // The tool as the strategy runs it, for its round where a run stops part way along a
            // smooth edge.
            use solidcraft_cam_toolpath::chamfer;
            let radius = tool.diameter / 2.0;
            let half_angle = tool.tip_angle.filter(|_| profile.is_chamfer()).map(|a| a / 2.0);
            let flat = chamfer::tip_flat(tool);
            let passes = match half_angle {
                Some(half) => chamfer::chamfer_geometry(whole, *tip_offset, half, radius, flat).map(|(depth, offset)| vec![(offset, depth)]),
                None => chamfer::edge_steps(*profile, whole, *cusp, radius, tool.corner_radius)
                    .map(|(steps, _)| steps.iter().map(|s| (s.offset, s.depth)).collect()),
            };
            let run_tool =
                passes.ok().map(|passes| solidcraft_cam_sim::RunTool { radius, corner: tool.corner_radius.min(radius), half_angle, flat, passes });
            let c = EdgeChamfer::along(&oc.area, &oc.chain, oc.outside_area, z, whole, down, round, run_tool.as_ref()).map_err(|e| e.to_string())?;
            all = Some(match all {
                Some(a) => a.join(c).map_err(|e| e.to_string())?,
                None => c,
            });
        }
        all.ok_or_else(|| "no edge was read".to_string())
    })())
}

/// The least share of a full 60° thread's height a tap drill may leave, as the hole's diameter
/// under the tap's in pitches: a full sharp thread is 1.299 pitches across, so a hole smaller
/// than that under the tap is no tap drill for it, and the tap in it is a gouge.
const DEEPEST_TAP_DRILL: f64 = 1.3;

/// How far above the hole's wall a thread goes on being the thread's own cut, in thread depths
/// (major less modelled radius): a hole's modelled countersink narrows onto its wall inside the
/// major diameter, for one depth up at 90° and under two down to a 60° one.
const THREAD_LEAD: f64 = 2.0;

/// The heights a tool of `radius` is asked to cut `h` between: past the hole's top by the lead a
/// countersink there needs ([`THREAD_LEAD`]), and past its end by as much where it is open below,
/// no further than the air goes; a blind hole's own floor. A cut ending level with the part's face
/// left a tool going on through it touching the part all round the hole's edge, which no place on
/// its way could be cleared of.
fn asked_heights(h: &Hole, radius: f64) -> (f64, f64) {
    let lead = h.diameter.map_or(0.0, |d| THREAD_LEAD * (radius - d / 2.0)).max(LEAST_REACH);
    (h.top - h.depth - lead.min(h.open_depth.max(0.0)), h.top + lead)
}

/// What [`asked_hole_cuts`] finds.
pub(crate) struct AskedCuts {
    pub cuts: solidcraft_cam_sim::HoleCuts,
    /// Why a hole was given nothing: it is checked as modelled, and that is said.
    pub why: Vec<String>,
    /// How much bigger than its hole the drill is, mm, at each hole where that is little enough to
    /// be a tap drill's but nothing says the hole is threaded.
    pub over: Vec<f64>,
}

/// The material a tapping, thread milling or hole chamfering operation is asked to take off the
/// part, in its toolpath's frame, at the holes it picked: the thread out to its major diameter
/// between the hole's top and floor (or the thread's own heights), and a hole chamfer's own cone
/// as [`drill::chamfer_holes`] sizes it. Holes are modelled at the tap drill size, so without
/// this the thread itself reads as a gouge all the way down (Iggy, 2026-12-22, comparison parts).
/// `None` for any other operation. Beside it, why a hole was given no thread: it is then checked
/// as modelled, and said.
/// A drill is asked to cut a hole out to its own size where another operation of the setup taps
/// or thread mills that hole, or it is as good as the hole's own size ([`tap_drilled`]). `part` is
/// the part in the toolpath's frame: a drill or a tap set to go deeper than its hole is asked to where
/// nothing but solid metal is in its way ([`deeper_in_solid`]).
pub(crate) fn asked_hole_cuts(
    st: &ModelState,
    m: &solidcraft_doc::manufacture::Manufacture,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    part: &dyn solidcraft_cam_sim::Obstacle,
) -> Option<AskedCuts> {
    use solidcraft_doc::manufacture::model::DrillCycle;
    // A thread's name gives the sizes left blank, as it does for the toolpath.
    let (named, _) = super::manufacture_thread_name::sized(op);
    let op = &*named;
    let strategy = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(_) => return None,
    };
    // Down to a picked face a drill goes on through the part under its hole: only as deep as the
    // hole itself is metal asked for, so the rest still reads as cutting into the part.
    let mut own_depth = strategy.clone();
    if let Strategy::Drill { bottom_face, .. } = &mut own_depth {
        *bottom_face = None;
    }
    let strategy = &own_depth;
    let (tap, chamfer) = match strategy {
        Strategy::Drill { cycle: DrillCycle::Tap { .. }, chamfer: None, .. } => (true, None),
        Strategy::Drill { chamfer: Some(c), .. } => (false, Some(*c)),
        Strategy::ThreadMill { .. } => (false, None),
        Strategy::Drill { .. } => return tap_drilled(st, m, setup, op, strategy, tool, part),
        _ => return None,
    };
    let mut cuts = solidcraft_cam_sim::HoleCuts::default();
    let mut why = Vec::new();
    let g = match Frame::of_operation(&setup.wcs, op).and_then(|frame| asked_geometry(st, setup, &frame, op, strategy, tool)) {
        Ok((g, _, _)) => g,
        Err(e) => {
            why.push(format!("its holes could not be read ({e})"));
            return Some(AskedCuts { cuts, why, over: Vec::new() });
        }
    };
    if tap {
        let Some(pitch) = tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0) else {
            why.push("the tap has no pitch, so its thread could not be told from a gouge".into());
            return Some(AskedCuts { cuts, why, over: Vec::new() });
        };
        let small = g.holes.iter().filter(|h| !h.diameter.is_some_and(|d| d >= tool.diameter - DEEPEST_TAP_DRILL * pitch)).count();
        if small > 0 {
            let are = if small == 1 { " is" } else { "s are" };
            why.push(format!("{small} hole{are} too small for this tap, so the tap counts as cutting into the part there"));
        }
        for h in g.holes.iter().filter(|h| h.diameter.is_some_and(|d| d >= tool.diameter - DEEPEST_TAP_DRILL * pitch)) {
            let (bottom, top) = asked_heights(h, tool.diameter / 2.0);
            if let Err(e) = cuts.thread(h.at, tool.diameter / 2.0, bottom, top) {
                why.push(e.to_string());
            }
            why.extend(deeper_in_solid(&mut cuts, h, strategy, tool, part));
        }
    }
    if let Some(chamfer) = chamfer {
        let slope = tool.tip_angle.map(|a| (a / 2.0).tan());
        let flat = tool.tip_diameter.filter(|t| t.is_finite() && *t > 0.0).unwrap_or(0.0);
        match (solidcraft_cam_toolpath::drill::chamfer_holes(&g.holes, tool, chamfer), slope) {
            (Ok((holes, _)), Some(slope)) => {
                for h in holes {
                    if let Err(e) = cuts.countersink(h.at, flat / 2.0 + h.depth * slope, slope, h.top - h.depth, h.top) {
                        why.push(e.to_string());
                    }
                }
            }
            (Err(e), _) => why.push(e.to_string()),
            // A tool with no point: every hole was left out of the toolpath.
            (Ok(_), None) => {}
        }
    }
    if let Strategy::ThreadMill { internal, pitch, major_diameter, thread_depth, top, bottom, .. } = strategy {
        use solidcraft_cam_toolpath::thread::{EXTERNAL_DEPTH_PER_PITCH, INTERNAL_DEPTH_PER_PITCH};
        // The same diameters and heights `thread::thread_mill` cuts to.
        let depth = thread_depth.unwrap_or(pitch * if *internal { INTERNAL_DEPTH_PER_PITCH } else { EXTERNAL_DEPTH_PER_PITCH });
        for h in &g.threads {
            let (high, low) = (top.unwrap_or(h.top), bottom.unwrap_or(h.top - h.depth));
            let modelled = h.diameter / 2.0;
            let made = if *internal {
                let major = major_diameter.map_or(modelled + depth, |d| d / 2.0);
                // Only a thread that starts at the hole's own top has a countersink over it.
                let lead = if high >= h.top { THREAD_LEAD * (major - modelled).max(0.0) } else { 0.0 };
                cuts.thread(h.at, major, low, high + lead)
            } else {
                cuts.boss_thread(h.at, major_diameter.map_or(modelled, |d| d / 2.0) - depth, modelled, low, high)
            };
            if let Err(e) = made {
                why.push(e.to_string());
            }
        }
    }
    Some(AskedCuts { cuts, why, over: Vec::new() })
}

/// The least a tap drill may leave under its thread's major diameter, in pitches: 0.7 of one is
/// about 54% of a full thread, less than a cutting tap's drill leaves. A form tap's drill leaves
/// about 0.45, so past the model it stays a gouge: the safe side.
const SHALLOWEST_TAP_DRILL: f64 = 0.7;

/// The material a drill takes past the modelled hole, out to its own size, at the holes that
/// another operation of `setup` threads: a hole modelled at its thread's minor diameter (6.647
/// for an M8) is drilled at the tap drill's (6.75), and that read as a gouge .0021 in into the
/// wall (comparison part 8, 2026-12-22). A drill over the hole by no more than such a tap drill usually
/// is ([`drill_fit`](solidcraft_cam_toolpath::drill::drill_fit)) is asked the same with no thread known:
/// the tap may be in another setup, or not made yet. And what it is set to go deeper than the hole.
/// `None` where nothing is asked: the drill fits the model, or it is bigger than that and no operation
/// threads the hole, or the drill leaves too little for the thread.
fn tap_drilled(
    st: &ModelState,
    m: &solidcraft_doc::manufacture::Manufacture,
    setup: &Setup,
    op: &Operation,
    strategy: &Strategy,
    tool: &Tool,
    part: &dyn solidcraft_cam_sim::Obstacle,
) -> Option<AskedCuts> {
    let frame = Frame::of_operation(&setup.wcs, op).ok()?;
    let (g, _, _) = asked_geometry(st, setup, &frame, op, strategy, tool).ok()?;
    let mut cuts = solidcraft_cam_sim::HoleCuts::default();
    let mut why = Vec::new();
    for h in &g.holes {
        why.extend(deeper_in_solid(&mut cuts, h, strategy, tool, part));
    }
    let wide: Vec<_> = g.holes.iter().filter(|h| h.diameter.is_some_and(|d| tool.diameter > d)).collect();
    let threads = if wide.is_empty() { Vec::new() } else { threaded_holes(st, m, setup) };
    // A tap of another setup, or a thread in the design: the hole is known to be a tap drill's.
    let mut others = None;
    let mut over = Vec::new();
    for h in wide {
        let top_at = [h.at.x, h.at.y, h.top];
        let threaded = threads.iter().any(|t| {
            let p = frame.point_in(t.at);
            let axis = frame.dir_in(t.axis);
            // The same hole: its axis stands on this one's and its top within the hole's depth.
            let across = (p[0] - top_at[0]).powi(2) + (p[1] - top_at[1]).powi(2);
            across < SAME_HOLE * SAME_HOLE
                && axis[2].abs() > 1.0 - 1e-6
                && (p[2] - top_at[2]).abs() <= h.depth.max(SAME_HOLE)
                && tool.diameter <= t.major - SHALLOWEST_TAP_DRILL * t.pitch
        });
        // A drill alone: a reamer or an end mill makes the size it is, so any more is too big.
        let fits = tool.kind == solidcraft_doc::manufacture::model::ToolKind::Drill
            && h.diameter.is_some_and(|d| {
                solidcraft_cam_toolpath::drill::drill_fit(tool.diameter, d) == solidcraft_cam_toolpath::drill::DrillFit::Fits
            });
        let (bottom, top) = asked_heights(h, tool.diameter / 2.0);
        if (threaded || fits) && let Err(e) = cuts.thread(h.at, tool.diameter / 2.0, bottom, top) {
            why.push(e.to_string());
        }
        if fits && !threaded {
            let others = others.get_or_insert_with(|| threads_elsewhere(st, m, setup));
            let known = others.iter().any(|(at, along)| {
                let (p, axis) = (frame.point_in(*at), frame.dir_in(*along));
                // Anywhere on the hole's own axis: a thread in the design is given from either end.
                axis[2].abs() > 1.0 - 1e-6 && (p[0] - top_at[0]).powi(2) + (p[1] - top_at[1]).powi(2) < SAME_HOLE * SAME_HOLE
            });
            if !known {
                over.extend(h.diameter.map(|d| tool.diameter - d));
            }
        }
    }
    (!cuts.is_empty() || !why.is_empty()).then_some(AskedCuts { cuts, why, over })
}

/// The least solid metal that has to stay under a drill that goes deeper than its hole, mm (.010 in):
/// with less it is about to come out the other side.
const SOLID_UNDER: f64 = 0.254;

/// Adds to `cuts` what `strategy`'s break through takes under the floor of the blind hole `h`, where
/// that is solid metal all the way and [`SOLID_UNDER`] past it: a hole is often drawn shallower than it
/// is drilled, above all one to be tapped, and the toolpath says by how much
/// ([`through_findings`](solidcraft_cam_toolpath::drill::through_findings)). Out through another face, or into
/// another hole or pocket, nothing is added, so it still reads as cutting into the part. Why it could
/// not be added, where it could not. Only a drill or a tap: a mill, a reamer or a counterbore cuts the
/// floor it is drawn to, so one that goes through it cuts into the part.
fn deeper_in_solid(
    cuts: &mut solidcraft_cam_sim::HoleCuts,
    h: &Hole,
    strategy: &Strategy,
    tool: &Tool,
    part: &dyn solidcraft_cam_sim::Obstacle,
) -> Option<String> {
    use solidcraft_doc::manufacture::model::ToolKind;
    let Strategy::Drill { cycle, chamfer: None, tip_through, break_through, .. } = strategy else { return None };
    if !matches!(tool.kind, ToolKind::Drill | ToolKind::Tap) {
        return None;
    }
    let extra = solidcraft_cam_toolpath::drill::extra_depth(*cycle, *tip_through, *break_through, tool).ok()?;
    let (radius, floor) = (tool.diameter / 2.0, h.top - h.depth);
    let own = h.diameter.map_or(radius, |d| d / 2.0);
    if extra <= 0.0 || h.open_depth > LEAST_REACH || !all_solid(part, h.at, radius, own, floor, extra) {
        return None;
    }
    cuts.thread(h.at, radius, floor - extra, floor + LEAST_REACH).err().map(|e| e.to_string())
}

/// Whether the part is solid all through the upright cylinder of `radius` round `at` from `deep` under
/// `floor` up to it, with at least [`SOLID_UNDER`] of metal round it everywhere, but for the hole's own
/// point (`own` is the hole's radius, `floor` where its wall ends). Asked of the exact part: the
/// cylinder is cut into cubes, halved until the metal round one's middle holds all of it. Not where the
/// part can't answer, or where that takes too many cubes.
fn all_solid(part: &dyn solidcraft_cam_sim::Obstacle, at: Vec2, radius: f64, own: f64, floor: f64, deep: f64) -> bool {
    const MOST_ASKED: usize = 40_000;
    // What a cube must have round it to be done: a little under what a point must have, or a place
    // with just enough would be halved for ever.
    const DONE: f64 = 0.8 * SOLID_UNDER;
    // The pointiest drill's point is as long as the hole's radius; looked for a little past that.
    const POINT_STEPS: u32 = 240;
    if !(radius > 0.0 && own > 0.0 && deep > 0.0 && deep <= 100.0 * radius) {
        return false;
    }
    let step = own / 200.0;
    let down: Vec<Vec3> = (1..=POINT_STEPS).map(|i| Vec3::new(at.x, at.y, floor - step * f64::from(i))).collect();
    let Ok(axis) = part.signed_distances(&down) else { return false };
    let Some(point) = (0..POINT_STEPS).zip(&axis).find(|(_, d)| **d < 0.0).map(|(i, _)| step * f64::from(i)) else { return false };
    // How far the hole itself is, from a point `across` from its axis and `under` its floor; less than
    // 0 inside its point.
    let to_hole = |across: f64, under: f64| {
        if point > 0.0 {
            (across / own + under / point - 1.0) / (1.0 / own).hypot(1.0 / point)
        } else {
            (across - own).max(0.0).hypot(under)
        }
    };
    let slack = 2.0 * step + 0.01;
    // The cubes still to look at, by their middles from the hole's axis at its floor, and half their size.
    let mut half = radius / 4.0;
    let mut cubes: Vec<[f64; 3]> = Vec::new();
    let mut z = -half;
    while z > -deep - half {
        for x in [-3.0, -1.0, 1.0, 3.0] {
            cubes.extend([-3.0, -1.0, 1.0, 3.0].map(|y| [x * half, y * half, z]));
        }
        z -= 2.0 * half;
    }
    let mut asked = 0;
    while !cubes.is_empty() {
        let reach = half * 3f64.sqrt();
        // Each asked at the cylinder's point nearest its middle: no point both have is farther from it.
        let near: Vec<([f64; 3], Vec3, f64)> = cubes
            .iter()
            .filter_map(|&[x, y, z]| {
                let across = x.hypot(y);
                let k = if across > radius { radius / across } else { 1.0 };
                let (px, py, pz) = (x * k, y * k, z.clamp(-deep, 0.0));
                let apart = (px - x).hypot(py - y).hypot(pz - z);
                (apart <= reach).then(|| ([x, y, z], Vec3::new(at.x + px, at.y + py, floor + pz), to_hole(px.hypot(py), -pz)))
            })
            .collect();
        asked += near.len();
        if asked > MOST_ASKED {
            return false;
        }
        let points: Vec<Vec3> = near.iter().map(|n| n.1).collect();
        let Ok(found) = part.signed_distances(&points) else { return false };
        if found.len() != near.len() {
            return false;
        }
        cubes.clear();
        for ((c, _, hole), d) in near.iter().zip(&found) {
            // Metal up to the hole itself is all there can be beside it.
            let (metal, beside) = (-d, hole - slack);
            if beside > 0.0 && metal < SOLID_UNDER.min(beside) {
                return false;
            }
            let whole = metal >= reach + DONE;
            // Along the hole's own floor and point, in cubes small beside the drill.
            let at_hole = reach <= 0.11 * radius && (beside <= 0.0 || (metal >= beside && beside <= reach + DONE));
            if !whole && !at_hole {
                let q = half / 2.0;
                for i in 0..8 {
                    let by = |bit: i32| if i & bit == 0 { -q } else { q };
                    cubes.push([c[0] + by(1), c[1] + by(2), c[2] + by(4)]);
                }
            }
        }
        half /= 2.0;
    }
    true
}

/// What a drill's part check depends on besides itself ([`tap_drilled`]): the setup's threading
/// operations and their tools, written out. Empty for any other operation, `None` when one can't
/// be written (then nothing is kept).
pub(crate) fn threads_key(m: &solidcraft_doc::manufacture::Manufacture, op: &Operation) -> Option<String> {
    let strategy = |op: &Operation| match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => Some(s.clone()),
        OperationKind::MultiAxis(_) => None,
    };
    if !matches!(strategy(op), Some(Strategy::Drill { chamfer: None, .. })) {
        return Some(String::new());
    }
    // Of every setup: one tapped in another is said nothing of either.
    let threads: Vec<_> = m
        .setups
        .iter()
        .flat_map(|su| &su.operations)
        .filter(|o| !o.suppressed)
        .filter(|o| match strategy(o) {
            Some(Strategy::Drill { cycle, .. }) => matches!(cycle, solidcraft_doc::manufacture::model::DrillCycle::Tap { .. }),
            Some(Strategy::ThreadMill { .. }) => true,
            _ => false,
        })
        .map(|o| (&o.kind, m.tool(&o.tool)))
        .collect();
    serde_json::to_string(&threads).ok()
}

/// How near two holes' axes stand to be the same hole, mm.
const SAME_HOLE: f64 = 0.01;

/// A hole an operation threads, in design coordinates.
struct ThreadedHole {
    at: [f64; 3],
    axis: [f64; 3],
    major: f64,
    pitch: f64,
}

/// Where a hole is threaded besides in `setup`: by a toolpath of another setup, or in the design. A
/// point on each one's axis and the axis, in design coordinates.
fn threads_elsewhere(st: &ModelState, m: &solidcraft_doc::manufacture::Manufacture, setup: &Setup) -> Vec<([f64; 3], [f64; 3])> {
    let made = m.setups.iter().filter(|o| o.id != setup.id).flat_map(|o| threaded_holes(st, m, o)).map(|t| (t.at, t.axis));
    let drawn = st.threads.iter().filter(|t| t.internal).map(|t| (arr(t.axis_point), arr(t.axis.vec())));
    made.chain(drawn).collect()
}

/// The holes the tapping and internal thread milling operations of `setup` picked, those switched
/// off left out: they thread nothing. An operation
/// that cannot be read gives none: its holes are then checked as modelled.
fn threaded_holes(st: &ModelState, m: &solidcraft_doc::manufacture::Manufacture, setup: &Setup) -> Vec<ThreadedHole> {
    use solidcraft_doc::manufacture::model::DrillCycle;
    let mut out = Vec::new();
    for op in setup.operations.iter().filter(|o| !o.suppressed) {
        // A thread's name gives the sizes left blank, as it does for the toolpath.
        let (named, _) = super::manufacture_thread_name::sized(op);
        let op = &*named;
        let strategy = match &op.kind {
            OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
            OperationKind::MultiAxis(_) => continue,
        };
        let tap = matches!(strategy, Strategy::Drill { cycle: DrillCycle::Tap { .. }, .. });
        let milled = match strategy {
            Strategy::ThreadMill { internal: true, pitch, major_diameter, .. } => Some((*pitch, *major_diameter)),
            _ => None,
        };
        if !tap && milled.is_none() {
            continue;
        }
        let Some(tool) = m.tool(&op.tool) else { continue };
        let Ok(frame) = Frame::of_operation(&setup.wcs, op) else { continue };
        let Ok((g, _, _)) = asked_geometry(st, setup, &frame, op, strategy, tool) else { continue };
        let axis = frame.dir_out([0.0, 0.0, 1.0]);
        if let Some((pitch, major)) = milled {
            let depth = 2.0 * pitch * solidcraft_cam_toolpath::thread::INTERNAL_DEPTH_PER_PITCH;
            out.extend(g.threads.iter().map(|h| ThreadedHole {
                at: frame.point_out([h.at.x, h.at.y, h.top]),
                axis,
                major: major.unwrap_or(h.diameter + depth),
                pitch,
            }));
        } else if let Some(pitch) = tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0) {
            out.extend(g.holes.iter().map(|h| ThreadedHole { at: frame.point_out([h.at.x, h.at.y, h.top]), axis, major: tool.diameter, pitch }));
        }
    }
    out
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
    let m = t.moves.iter().find(|m| !m.kind.is_marker() && !matches!(m.kind, MoveKind::Manual { .. }))?;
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
        .flat_map(|p| {
            let (rapid, feed) = (p.rapid, p.feed);
            split_by_role(t, p).into_iter().map(move |(role, points, moves)| (rapid, feed, role, points, moves))
        })
        .map(|(rapid, feed, role, points, moves)| DisplayPath {
            rapid,
            role,
            feed,
            moves,
            points: points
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

/// The name and WCS of the setup `operation` is in. `None` for an unknown operation or a WCS that
/// is not a frame.
pub(crate) fn operation_setup_frame(s: &Session, operation: &str) -> Option<(String, Frame)> {
    let (setup, _) = s.doc.manufacture.find_operation(operation)?;
    let su = s.doc.manufacture.setups.get(setup)?;
    Some((su.name.clone(), Frame::of_wcs(&su.wcs).ok()?))
}

/// The setup `operation` is in, by name, and a design point from its zero (its WCS), as X, Y and
/// Z. `None` as [`operation_setup_frame`] gives it.
pub fn design_to_operation_setup(s: &Session, operation: &str, p: Vec3) -> Option<(String, [f64; 3])> {
    let (name, frame) = operation_setup_frame(s, operation)?;
    Some((name, frame.seen_from_zero(p)))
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

/// The later operations that start from what operation `op_id` leaves, so are out of date once it
/// changes: rest roughing after it in its setup, or in a later setup whose stock comes (through
/// others) from its setup. Not suppressed, in program order. Comparing by place in the program
/// is enough: a setup's stock chain ([`rest_chain`]) only follows `from_setup` to setups earlier
/// in the program, so an operation that rests on this one always comes after it.
pub fn dependent_operations(s: &Session, op_id: &str) -> Vec<String> {
    let mfg = &s.doc.manufacture;
    let Some((si, oi)) = mfg.find_operation(op_id) else { return Vec::new() };
    let mut out = Vec::new();
    for (sj, su) in mfg.setups.iter().enumerate() {
        for (oj, o) in su.operations.iter().enumerate() {
            if o.suppressed || (sj, oj) <= (si, oi) {
                continue;
            }
            if rest_chain(mfg, sj, oj).is_some_and(|chain| chain.contains(&si)) {
                out.push(o.id.clone());
            }
        }
    }
    out
}

/// What one generate made, and the operations a stop left unmade.
struct Made {
    generated: Vec<Generated>,
    failed: Vec<GenerateFailure>,
    stopped: Vec<String>,
}

/// Whether operation `(si, oi)` reads the toolpath of `(sj, oj)`: the operations before it in the
/// setups of its rest chain, or, for one that asks what they left ([`reads_earlier`]), those before
/// it in its own setup and in every setup its stock comes from.
pub(super) fn reads_toolpath(mfg: &solidcraft_doc::manufacture::Manufacture, (si, oi): (usize, usize), (sj, oj): (usize, usize)) -> bool {
    if let Some(chain) = rest_chain(mfg, si, oi)
        && chain.contains(&sj)
        && (sj != si || oj < oi)
    {
        return true;
    }
    (if sj == si { oj < oi } else { stock_chain(mfg, si).contains(&sj) }) && mfg.setups.get(si).is_some_and(|su| reads_earlier(su, oi))
}

/// How one operation of a generate came out.
enum Outcome {
    Made(Generated),
    Failed(GenerateFailure),
    Stopped,
}

/// Makes `ops` (taking those still current from the session's toolpaths), operations that don't
/// read one another side by side on the machine's cores ([`Order`]), stopping when `flag` is
/// set, and telling `progress` how far each has got (its index in `ops`, 0 to 1; 1 once it is
/// done, made or not). Each toolpath is the one made alone, and the answer lists them in `ops`
/// order, so it is the same on any number of cores.
/// What stops the operations of a generate: nothing, one flag for them all, or one each.
#[derive(Clone, Copy)]
enum Flags<'a> {
    None,
    All(&'a AtomicBool),
    Each(&'a [AtomicBool]),
}

impl<'a> Flags<'a> {
    fn of(self, i: usize) -> Option<&'a AtomicBool> {
        match self {
            Flags::None => None,
            Flags::All(f) => Some(f),
            Flags::Each(fs) => fs.get(i),
        }
    }
}

fn make_all(s: &Session, st: &ModelState, ops: &[String], first: Option<&str>, flags: Flags<'_>, progress: &(dyn Fn(usize, f64) + Sync)) -> Made {
    super::manufacture_fixture_files::read_again(s);
    let one = |i: usize| -> Outcome {
        let Some(op) = ops.get(i) else { return Outcome::Stopped };
        let report = |f: f64| progress(i, f);
        let stop = flags.of(i).map_or(Stop::NEVER, Stop::on).with_progress(&report);
        if stopped(stop) {
            return Outcome::Stopped;
        }
        // Started, before the strategy has anything to report: a long first step (or another thread
        // already making this one) must not read as still waiting its turn (George, 2026-12-23).
        progress(i, 0.0);
        let out = match toolpath_with(s, st, op, stop) {
            Ok((t, stats, reused)) => Outcome::Made(Generated { operation: op.clone(), edits: edits_on(s, op), reused, stats, findings: t.findings.clone() }),
            Err(_) if stopped(stop) => return Outcome::Stopped,
            Err(error) => Outcome::Failed(GenerateFailure { operation: op.clone(), error }),
        };
        progress(i, 1.0);
        out
    };
    let outcomes: Vec<Mutex<Option<Outcome>>> = std::iter::repeat_with(|| Mutex::new(None)).take(ops.len()).collect();
    // Side by side, sharing the cores CAM work may take (one is the window's).
    Order::of(&s.doc.manufacture, ops, first).run(solidcraft_cam_par::threads(), &|i, cores| {
        let out = solidcraft_cam_par::with_threads(cores, || one(i));
        if let Some(mut slot) = outcomes.get(i).and_then(|o| o.lock().ok()) {
            *slot = Some(out);
        }
    });
    let mut made = Made { generated: Vec::new(), failed: Vec::new(), stopped: Vec::new() };
    for (op, out) in ops.iter().zip(outcomes) {
        match out.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner) {
            Some(Outcome::Made(g)) => made.generated.push(g),
            Some(Outcome::Failed(f)) => made.failed.push(f),
            Some(Outcome::Stopped) => made.stopped.push(op.clone()),
            None => made.failed.push(GenerateFailure { operation: op.clone(), error: "the toolpath could not be made".into() }),
        }
    }
    made
}

/// How many hand edits are turned on for an operation (0 for an unknown one).
fn edits_on(s: &Session, op_id: &str) -> usize {
    s.doc.manufacture.find_operation(op_id).map_or(0, |(si, oi)| s.doc.manufacture.setups[si].operations[oi].edits.iter().filter(|e| e.on).count())
}

/// The operations a generate asks for: one (and, with `dependents`, the rest roughing that
/// starts from it), or every operation of a setup that is not suppressed.
fn operations_asked(s: &Session, r: &GenerateParams) -> Result<Vec<String>> {
    const CMD: &str = "cam.operation.generate";
    super::manufacture::check_also(CMD, &r.also)?;
    match (&r.operation, &r.setup) {
        (None, Some(_)) if !r.also.is_empty() => Err(bad(CMD, "`also` goes with `operation`, not `setup`")),
        (Some(op), None) => {
            if s.doc.manufacture.find_operation(op).is_none() {
                return Err(bad(CMD, format!("no operation {op:?}")));
            }
            if let Some(gone) = r.also.iter().find(|o| s.doc.manufacture.find_operation(o).is_none()) {
                return Err(bad(CMD, format!("`also`: no operation {gone:?}")));
            }
            let mut ops = vec![op.clone()];
            ops.extend(r.also.iter().cloned());
            if r.dependents {
                for op in ops.clone() {
                    ops.extend(dependent_operations(s, &op));
                }
            }
            if !r.also.is_empty() {
                // In the program's order, each once: a rest pass starts from what is before it.
                ops.sort_by_key(|o| s.doc.manufacture.find_operation(o));
                ops.dedup();
            }
            Ok(ops)
        }
        (None, Some(setup)) => {
            let su = s.doc.manufacture.setup(setup).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
            Ok(su.operations.iter().filter(|o| !o.suppressed).map(|o| o.id.clone()).collect())
        }
        _ => Err(bad(CMD, "give exactly one of `operation` and `setup`")),
    }
}

/// The command's answer from what was made: an operation asked for alone that failed fails it (its
/// dependents' failures are listed).
fn answer(s: &Session, r: &GenerateParams, made: Made) -> Result<Value> {
    const CMD: &str = "cam.operation.generate";
    if let Some(op) = &r.operation
        && r.also.is_empty()
        && let Some(f) = made.failed.iter().find(|f| f.operation == *op)
    {
        let name = s.doc.manufacture.find_operation(op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone()).unwrap_or_default();
        return Err(bad(CMD, format!("operation {name:?}: {}", f.error)));
    }
    Ok(json!({ "generated": made.generated, "failed": made.failed }))
}

fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.generate";
    let r: GenerateParams = crate::schema::read(CMD, p)?;
    let ops = operations_asked(s, &r)?;
    let st = s.world_state()?;
    // Run for a control request off the window's thread, its Cancel (`control.cancel`, the chip's
    // Stop) stops the work between pieces, as the window's own Stop does (a 37 minute
    // generate could not be stopped).
    let watch = solidcraft_doc::progress::current();
    let flags = watch.as_deref().map_or(Flags::None, |p| Flags::All(p.cancelled_flag()));
    let made = make_all(s, &st, &ops, None, flags, &|_, _| {});
    // Stopped, it says so and names what it did not make: never a plain answer with some left out
    // (Verify Vera on that fix). What it made is kept all the same.
    if !made.stopped.is_empty() {
        return Err(bad(CMD, format!("stopped: {}", stopped_note(s, &made.stopped))));
    }
    answer(s, &r, made)
}

/// What a stopped `cam.operation.generate` says of the operations `stopped` it left: "the
/// toolpaths made before the stop are kept; not generated: Face, Pocket" (by their names).
pub fn stopped_note(s: &Session, stopped: &[String]) -> String {
    let names: Vec<String> = stopped
        .iter()
        .map(|op| s.doc.manufacture.find_operation(op).map_or_else(|| op.clone(), |(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone()))
        .collect();
    format!("{STOPPED_KEPT}{}", names.join(", "))
}

/// Where [`stopped_note`] names the operations left, for a reply that passes it on.
pub const STOPPED_KEPT: &str = "the toolpaths made before the stop are kept; not generated: ";

/// `cam.operation.generate` made off the window's thread, from a copy of the session: the
/// toolpaths it makes join the session's own (the copy shares its design and revision), so the
/// window shows them once [`GenerateJob::run`] returns.
pub struct GenerateJob {
    session: Session,
    state: Arc<ModelState>,
    params: GenerateParams,
    operations: Vec<String>,
    /// The operation made before the others ([`GenerateJob::first`]).
    first: Option<String>,
    /// Whether another generate is running at the same time ([`GenerateJob::beside`]).
    beside: bool,
}

/// What a [`GenerateJob`] made.
pub struct GenerateDone {
    /// The command's answer (or its refusal), as `cam.operation.generate` gives it.
    pub answer: Result<Value>,
    /// The operations a stop left unmade (none failed: they are simply not made yet).
    pub stopped: Vec<String>,
}

/// The operations `cam.operation.generate` with `params` makes, in the program's order: refused, like
/// the command, when it asks for none.
pub fn operations_to_generate(s: &Session, params: &Value) -> Result<Vec<String>> {
    operations_asked(s, &crate::schema::read("cam.operation.generate", params)?)
}

/// Starts `cam.operation.generate` with `params` for a worker thread: refused at once, like the
/// command, when it asks for no operation.
pub fn begin_generate(s: &Session, params: &Value) -> Result<GenerateJob> {
    const CMD: &str = "cam.operation.generate";
    let r: GenerateParams = crate::schema::read(CMD, params)?;
    let operations = operations_asked(s, &r)?;
    let state = s.world_state()?;
    Ok(GenerateJob { session: s.scratch(), state, params: r, operations, first: None, beside: false })
}

impl GenerateJob {
    /// Makes `operation` before the others, if it is one of them (after what it reads).
    pub fn first(mut self, operation: Option<&str>) -> Self {
        self.first = operation.map(str::to_string);
        self
    }

    /// Made while another generate runs: takes half the cores CAM work may take, so the two
    /// together don't starve the window.
    pub fn beside(mut self, another: bool) -> Self {
        self.beside = another;
        self
    }

    fn cores<R>(&self, make: impl FnOnce() -> R) -> R {
        let _easy = super::manufacture_memory::watch();
        if self.beside { solidcraft_cam_par::with_threads((solidcraft_cam_par::threads() / 2).max(1), make) } else { make() }
    }

    /// The operations it makes, in program order.
    pub fn operations(&self) -> &[String] {
        &self.operations
    }

    /// Makes them, on any thread, those that don't read one another side by side; stops (between
    /// pieces of work) once `stop` is set, and tells `progress` how far each operation has got
    /// (its index in [`Self::operations`], 0 to 1, 1 once it is done). `progress` is called from
    /// several threads at once.
    pub fn run(self, stop: &AtomicBool, progress: &(dyn Fn(usize, f64) + Sync)) -> GenerateDone {
        let made = self.cores(|| make_all(&self.session, &self.state, &self.operations, self.first.as_deref(), Flags::All(stop), progress));
        let stopped = made.stopped.clone();
        GenerateDone { answer: answer(&self.session, &self.params, made), stopped }
    }

    /// [`Self::run`] with a stop for each operation (index as in [`Self::operations`]): one
    /// deleted or changed while it is being made is stopped alone, the others go on. An index
    /// past `stops` is never stopped.
    pub fn run_each(self, stops: &[AtomicBool], progress: &(dyn Fn(usize, f64) + Sync)) -> GenerateDone {
        let made = self.cores(|| make_all(&self.session, &self.state, &self.operations, self.first.as_deref(), Flags::Each(stops), progress));
        let stopped = made.stopped.clone();
        GenerateDone { answer: answer(&self.session, &self.params, made), stopped }
    }
}

/// The last toolpath made for each operation that has one but none current now (something it
/// depends on changed), not suppressed, in program order: drawn faded, as out of date, while its
/// new one is made (George, 2026-12-08: the old path marked out of date). A draft made for an
/// open form's unsaved values is never one: it was not the saved operation's.
pub fn out_of_date_toolpaths(s: &Session) -> Vec<ShownToolpath> {
    statuses(s).faded().to_vec()
}

/// The operations live toolpath updates make: every live operation whose toolpath is not
/// current, those never generated in this session included. A design opened from a file keeps no
/// toolpaths, so they are generated as soon as it is open, as Fusion shows a saved job's
/// toolpaths (George, 2026-12-10: the big plate's job opened with none drawn and its Simulate waited
/// on making them).
/// One let go of only to make room is not among them ([`Has::LetGo`]).
pub fn operations_without_toolpath(s: &Session) -> Vec<String> {
    statuses(s).iter().filter(|o| o.has.due()).map(|o| o.operation.clone()).collect()
}

/// [`begin_generate`] for the operations `ops` (ids, in program order), as live toolpath updates
/// make them: an operation no longer in the program is left out. Refused when none is left.
pub fn begin_generate_operations(s: &Session, ops: &[String]) -> Result<GenerateJob> {
    const CMD: &str = "cam.operation.generate";
    let operations: Vec<String> = ops.iter().filter(|o| s.doc.manufacture.find_operation(o).is_some()).cloned().collect();
    if operations.is_empty() {
        return Err(bad(CMD, "no toolpath to generate"));
    }
    let state = s.world_state()?;
    let params = GenerateParams { operation: None, setup: None, dependents: false, also: Vec::new() };
    Ok(GenerateJob { session: s.scratch(), state, params, operations, first: None, beside: false })
}

/// The program with an open form's unsaved operation in it: in place of the saved operation of
/// that id in `setup`, or added at the end of `setup` when it is new. `None` when the setup is gone.
fn with_draft(mfg: &solidcraft_doc::manufacture::Manufacture, setup: &str, draft: &Operation) -> Option<solidcraft_doc::manufacture::Manufacture> {
    let mut mfg = mfg.clone();
    let su = mfg.setups.iter_mut().find(|su| su.id == setup)?;
    match su.operations.iter_mut().find(|o| o.id == draft.id) {
        Some(o) => *o = draft.clone(),
        None => su.operations.push(draft.clone()),
    }
    Some(mfg)
}

/// Generation numbers for drafts' session copies, counted down from the top so they never match
/// a design's revision: a draft's toolpath is never taken as current for the saved operation by
/// the revision alone, only by its key.
static DRAFT_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// Generate for an open operation form, before it is saved (George, 2026-12-09: "it should
/// generate while you have the operation open. Not when saved."): the toolpath of `draft` (the
/// form's operation as it stands, in `setup`) made off the window's thread like
/// [`begin_generate`]. The design is never touched; the toolpath joins the session's toolpaths
/// under the draft's key, so it shows through [`shown_draft`], and once OK saves the same values
/// it is the operation's current toolpath without being made again.
pub fn begin_generate_draft(s: &Session, setup: &str, draft: &Operation) -> Result<GenerateJob> {
    const CMD: &str = "cam.operation.generate";
    let mfg = with_draft(&s.doc.manufacture, setup, draft).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
    let state = s.world_state()?;
    let mut session = s.scratch();
    Arc::make_mut(&mut session.doc).manufacture = Arc::new(mfg);
    // Counted down from the top: [`is_draft`] tells a draft's session by it.
    session.doc_generation = DRAFT_REVISION.fetch_sub(1, Ordering::Relaxed);
    let params = GenerateParams { operation: Some(draft.id.clone()), setup: None, dependents: false, also: Vec::new() };
    Ok(GenerateJob { session, state, params, operations: vec![draft.id.clone()], first: None, beside: false })
}

/// The id an open form gives a new operation, which has none until it is saved.
pub const NEW_OPERATION: &str = "draft";

/// The saved operation whose toolpath is the one made (or being made) for an open form's `draft`
/// in `setup`: the same operation, or the one a new operation's form was saved as. `None` when
/// the form was closed without saving what it held.
pub fn saved_as(s: &Session, setup: &str, draft: &Operation) -> Option<String> {
    let mfg = &s.doc.manufacture;
    // The operations themselves first: a form cancelled over a long program would work out one key
    // after another on the window's thread (Verify Vera).
    let wanted = what_it_cuts(draft);
    // The fixture files as held, the same for both sides: the window's thread never waits for them.
    let files = Files::held(s);
    let key = |mfg: &solidcraft_doc::manufacture::Manufacture, id: &str| key_in(s, mfg, id, files.stamps.as_deref());
    if let Some((si, oi)) = mfg.find_operation(&draft.id) {
        if what_it_cuts(mfg.setups.get(si)?.operations.get(oi)?) != wanted {
            return None;
        }
        let is = key(mfg, &draft.id)?;
        return (key(&with_draft(mfg, setup, draft)?, &draft.id)? == is).then(|| draft.id.clone());
    }
    // The newest first: a copy of an earlier one is keyed the same.
    let saved = mfg.setup(setup)?.operations.iter().rev().filter(|o| what_it_cuts(o) == wanted);
    saved.map(|o| o.id.clone()).find(|id| {
        let mut before = solidcraft_doc::manufacture::Manufacture::clone(mfg);
        for su in &mut before.setups {
            su.operations.retain(|o| o.id != *id);
        }
        let made = with_draft(&before, setup, draft).and_then(|m| key(&m, &draft.id));
        made.is_some() && made == key(mfg, id)
    })
}

/// Takes the toolpath a new operation's form made ([`NEW_OPERATION`]) as `op_id`'s, the operation
/// it was saved as, when nothing it was made from is different (its place in the setup and what
/// comes before it too). Whether it did. By the fixture files as held, on the window's thread:
/// whether it is current is asked again once they are read.
pub fn adopt_draft(s: &Session, op_id: &str) -> bool {
    let own = key_in(s, &s.doc.manufacture, op_id, Files::held(s).stamps.as_deref());
    let (Some((key, setup)), Some(edits), Ok(st)) = (own, edits_of(s, op_id), s.world_state()) else { return false };
    let mut kept = store();
    let Some(k) = kept.iter().rposition(|e| {
        e.session == s.uid
            && e.draft
            && e.operation == NEW_OPERATION
            && e.key == key
            && e.edits == edits
            && e.setup == setup
            && bodies_unchanged(&st, &e.bodies, &e.picks)
    }) else {
        return false;
    };
    let mut e = kept.remove(k);
    let named = |t: &Arc<Toolpath>| Arc::new(Toolpath { operation: op_id.to_string(), ..(**t).clone() });
    let raw = named(&e.raw);
    e.toolpath = if Arc::ptr_eq(&e.raw, &e.toolpath) { raw.clone() } else { named(&e.toolpath) };
    e.raw = raw;
    e.operation = op_id.to_string();
    e.made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    e.cut = e.made;
    e.checked = None;
    e.draft = false;
    kept.retain(|o| !(o.session == s.uid && o.operation == op_id && o.key == key && o.edits == edits));
    STORE_CHANGES.fetch_add(1, Ordering::Release);
    kept.push(e);
    true
}

/// Lets go of what is kept only to be quicker next time: the in-process stocks but each design's
/// newest (`all`: that too), the finishing toolpaths before they were fed down to the stock, and
/// the toolpaths open forms tried and moved on from (each form's newest stays), the setups'
/// fixtures as read, and the part measured for the last pick. Any of it is made again when it is
/// wanted. For a computer nearly out of memory; `only`: that session's.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn let_go_of_kept(only: Option<u64>, all: bool) {
    let theirs = |session: u64| only.is_some_and(|o| o != session);
    {
        let mut kept = stocks();
        let newest: Vec<bool> = kept.iter().enumerate().map(|(i, e)| !kept.iter().skip(i + 1).any(|o| o.session == e.session)).collect();
        let mut at = newest.into_iter();
        kept.retain(|e| (at.next().unwrap_or(false) && !all) || theirs(e.session));
    }
    held(&SHOWN_STOCKS).retain(|e| theirs(e.session));
    let mut kept = store();
    let newest: Vec<bool> =
        kept.iter().enumerate().map(|(i, e)| !kept.iter().skip(i + 1).any(|o| o.session == e.session && o.operation == e.operation)).collect();
    let mut at = newest.into_iter();
    kept.retain(|e| at.next().unwrap_or(true) || !e.draft || theirs(e.session));
    kept.iter_mut().filter(|e| !theirs(e.session)).for_each(|e| e.unfed = None);
    STORE_CHANGES.fetch_add(1, Ordering::Release);
    drop(kept);
    status::forget();
    if only.is_none() {
        super::manufacture_fixture_keepout::let_go();
        let_go_sections();
        super::manufacture_toolpath_inspect::let_go_part();
    }
}

/// The design of session `uid` was closed: its toolpaths go, with all that is remembered of them.
pub fn design_closed(uid: u64) {
    let mut kept = store();
    kept.retain(|e| e.session != uid);
    STORE_CHANGES.fetch_add(1, Ordering::Release);
    drop(kept);
    KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|k| k.session != uid);
    held(&SHOWN_STOCKS).retain(|e| e.session != uid);
    status::design_closed(uid);
    super::manufacture_fixture_keepout::let_go();
    let_go_sections();
    super::manufacture_toolpath_inspect::let_go_part();
}

/// The toolpath made for an open form's `draft` in `setup`, while it still matches the form and
/// the design: what the view draws for that operation while its form is open. Each call works a
/// key out, so ask it when the form, the design, [`toolpaths_made`] or
/// [`super::manufacture_fixture_files::fixture_files_changed`] changes, not every frame.
pub fn shown_draft(s: &Session, setup: &str, draft: &Operation) -> Option<ShownToolpath> {
    let mfg = with_draft(&s.doc.manufacture, setup, draft)?;
    let (key, setup_id) = key_in(s, &mfg, &draft.id, Files::held(s).stamps.as_deref())?;
    let st = s.world_state().ok()?;
    let kept = store();
    let e = kept
        .iter()
        .rev()
        .find(|e| e.session == s.uid && e.operation == draft.id && e.key == key && e.setup == setup_id && bodies_unchanged(&st, &e.bodies, &e.picks))?;
    Some(shown_of(s, e))
}

/// What an open form's toolpath being made is made from ([`DraftFrom::of`]).
pub struct DraftFrom {
    key: (u64, String),
    model: Arc<ModelState>,
}

impl DraftFrom {
    /// For `draft` in `setup` as they and the design are now; `None` for a setup that is gone.
    pub fn of(s: &Session, setup: &str, draft: &Operation) -> Option<DraftFrom> {
        let mfg = with_draft(&s.doc.manufacture, setup, draft)?;
        let key = key_in(s, &mfg, &draft.id, Files::held(s).stamps.as_deref())?;
        Some(DraftFrom { key, model: s.world_state().ok()? })
    }

    /// Whether `now` would be the same toolpath: only what cuts nothing is different, as a name, a
    /// note or a sketch started in the design. The toolpath made is looked at once more before it is
    /// shown ([`shown_draft`]), so a yes too many only costs the time to make it again.
    pub fn same(&self, now: &DraftFrom) -> bool {
        let shape = |(name, body): (&String, &Body)| now.model.body(name).is_some_and(|b| same_part(&b.body, body));
        self.key == now.key && (Arc::ptr_eq(&self.model, &now.model) || self.model.bodies.iter().map(|b| (&b.name, &b.body)).all(shape))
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
        cached(s, &st, &r.operation).ok_or_else(|| bad(CMD, "this toolpath is not generated or is out of date: generate it first (cam.operation.generate)"))?;
    let t = super::manufacture_import_compare::with_stock_check_as_kept(s, &st, &r.operation, with_findings_now(s, &r.operation, t));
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

/// How low a tool's tip goes on each face measured, for the design at one revision ([`tips_kept`]).
struct TipsKept {
    session: u64,
    revision: u64,
    setup: String,
    /// The frame measured in and the tool's round end, bit for bit.
    at: [u64; 10],
    lows: HashMap<String, Option<f64>>,
}

static TIPS: Mutex<Option<TipsKept>> = Mutex::new(None);

/// [`super::manufacture_surface::tips_low`], each face worked out once per design revision, setup,
/// frame and round end: an open form measures all its picks again with every one added, on the
/// window's own thread, some 5 ms a face. A draft's session is asked afresh: its revision is its own.
fn tips_kept(s: &Session, st: &ModelState, setup: &Setup, frame: &Frame, refs: &[String], radius: f64) -> Vec<Option<f64>> {
    let work_out = |refs: &[String]| super::manufacture_surface::tips_low(st, setup, frame, refs, radius);
    if is_draft(s) {
        return work_out(refs);
    }
    let ([ox, oy, oz], [xx, xy, xz], [zx, zy, zz]) = (frame.origin, frame.x, frame.z);
    let at = [ox, oy, oz, xx, xy, xz, zx, zy, zz, radius].map(f64::to_bits);
    let kept = || TIPS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let same = |k: &TipsKept| k.session == s.uid && k.revision == s.doc_revision() && k.setup == setup.id && k.at == at;
    let mut lows = kept().take_if(|k| same(k)).map(|k| k.lows).unwrap_or_default();
    let new: Vec<String> = refs.iter().filter(|r| !lows.contains_key(*r)).cloned().collect();
    let found = work_out(&new);
    lows.extend(new.into_iter().zip(found));
    let out = refs.iter().map(|r| lows.get(r).copied().flatten()).collect();
    *kept() = Some(TipsKept { session: s.uid, revision: s.doc_revision(), setup: setup.id.clone(), at, lows });
    out
}

pub(crate) fn measure_one(st: &ModelState, setup: &Setup, frame: &Frame, reference: &str) -> std::result::Result<MeasuredItem, String> {
    let item =
        |kind, (z_min, z_max): (f64, f64), diameter| MeasuredItem { reference: reference.to_string(), kind, z_min, z_max, diameter, tip_low: None };
    match locate(st, &setup.part_bodies, reference, RefKind::Face) {
        Ok((b, face)) => {
            let zs = span(face_edge_points(b, face).into_iter().map(|p| frame.height(p)));
            match true_shape::face_surface(&b.body, face) {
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
            let all = b.edge_points();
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
    let items = match r.tip_radius {
        Some(radius) if !(radius.is_finite() && radius >= 0.0) => return Err(bad(CMD, "`tip_radius` is a length, zero or more")),
        Some(radius) => {
            let lows = tips_kept(s, &st, &setup, &frame, &r.refs, radius);
            items.into_iter().zip(lows).map(|(i, tip_low)| MeasuredItem { tip_low, ..i }).collect()
        }
        None => items,
    };
    let mut part_top: Option<f64> = None;
    let mut part_bottom: Option<f64> = None;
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
            part_bottom = Some(part_bottom.map_or(z, |t| t.min(z)));
        }
    }
    let (stock_top, stock_bottom) = if r.work_plane.is_some() { (None, None) } else { stock_heights(&super::manufacture::outline_of_stock(s, &setup)) };
    let clear = r.clear.then(|| {
        let plane = r.work_plane.map(|w| (w.origin, w.x_axis, w.z_axis));
        super::manufacture_clear_top::clear_heights(s, &r.setup, r.before.as_deref(), plane, &r.fixtures_ignored, &r.refs, None, None)
    });
    let clear = clear.transpose().map_err(|e| bad(CMD, e))?;
    Ok(json!(MeasureResult { items, part_top, part_bottom, stock_top, stock_bottom, clear }))
}

/// Runs `job(0..n)` on the kernel's own threads, one for each core CAM work may take (adaptive clearing's separate
/// pieces: `solidcraft_cam_toolpath::adaptive::use_spreader`). Each job writes its own answer, so
/// the toolpath is the same on any number of cores.
fn pieces_at_once(n: usize, job: &(dyn Fn(usize) + Sync)) {
    let items: Vec<usize> = (0..n).collect();
    // The cores CAM work may take here (one is left for the window, and an operation made beside
    // others has only its share).
    solidcraft_kernel::map_on_threads(&items, solidcraft_cam_par::threads().max(1), |&i| job(i));
}

#[cfg(test)]
#[path = "manufacture_toolpath_tests.rs"]
pub(crate) mod tests;
