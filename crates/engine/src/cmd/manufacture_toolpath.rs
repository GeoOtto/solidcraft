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

use cad_geom::det::DetMath;
pub use solidcraft_cam_toolpath::flute_passes;
use solidcraft_kernel::api::eval::CurveEval as _;
use std::collections::BTreeSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use solidcraft_cam_toolpath::bore::BoreHole;
use solidcraft_cam_toolpath::bore_cone::{self, Cone};
pub use solidcraft_cam_toolpath::fit::ToolFit;
use solidcraft_cam_toolpath::fit::{outline_length, tool_fit};
use solidcraft_cam_toolpath::fixtures::{OwnSection, corner_heights};
use solidcraft_cam_toolpath::probe::{self, Obstacle, ObstacleKind, ProbeFeature, ProbeTarget};
use solidcraft_cam_toolpath::remaining::Remaining;
use solidcraft_cam_toolpath::thread::ThreadHole;
/// What a thread mill cuts when no depth is typed, for the form that shows it.
pub use solidcraft_cam_toolpath::thread::{EXTERNAL_DEPTH_PER_PITCH, INTERNAL_DEPTH_PER_PITCH, PROFILE_ANGLE_TOLERANCE_DEG};
use solidcraft_cam_toolpath::{FloorSides, Geometry, Hole, Loop2, Region2, Seg2, Vec2, resolve};
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, HeightFrom, Move, MoveKind, Operation, OperationKind, Passes, Setup, Side, Stock, Strategy, Tabs, Tool, Toolpath, Wcs,
};
use solidcraft_doc::manufacture::model::{ProbeAxis, ProbeKind};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::{Body, FaceSurface, Solidcore};
use solidcraft_kernel_api::Vec3;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};

use super::CommandSpec;
use super::manufacture_fixture_files::{Stamps, stamps_now};
use super::manufacture_generate_order::Order;
use super::manufacture_same_part::{Picks, same_part};
use super::manufacture_true_shape as true_shape;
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
        .params("operation?: id; setup?: id (every operation not suppressed); exactly one; also?: [operation id] (more made with it, failures listed) → generated: [{operation, reused, stats}], failed: [{operation, error}] (a setup, or also)"),
    CommandSpec::new("cam.toolpath", "Toolpath", crate::checked!("cam.toolpath", toolpath))
        .icon("cam_generate")
        .contract(&TOOLPATH)
        .output(output_schema_for::<ToolpathResult>)
        .noundo()
        .read_only()
        .params("operation: id; moves?: bool (true) → operation, stats {moves, cutting_length, rapid_length, holes, feed_time_s, z_min, z_max}, toolpath (refused until generated, or once what it was made from changed)"),
    CommandSpec::new("cam.geometry.measure", "Measure Machining Geometry", crate::checked!("cam.geometry.measure", measure))
        .icon("measure")
        .contract(&MEASURE)
        .output(output_schema_for::<MeasureResult>)
        .noundo()
        .read_only()
        .params("setup: id; refs: [\"<body>::<face or edge name>\" or a bare name on the part bodies] → items [{ref, kind: plane|cylinder|edge|other, z_min, z_max, diameter?}], part_top, stock_top, stock_bottom (mm in the setup's WCS); clear?: bool (also what its clearance and retract must stand over; before?: operation id, fixtures_ignored?: [name]) → clear {clearance, retract: {top, by: part|stock|fixture, fixture?}, stock: left|raw|raw_for_now|unread, ignored?, unread: [{name, why}]}"),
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
        .and_then(|round| Solidcore.region_boolean(&round, &section, solidcraft_kernel_api::BoolOp::Intersect, 1e-6).ok())
        .is_some_and(|met| !met.is_empty())
}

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

/// Takes out each picked floor that opens in another picked one: it is cleared with it, where the
/// two go to one height. `heights` is `Geometry::floor_heights`.
fn drop_covered(regions: &mut Vec<Region2>, floors: &mut Vec<FloorSides>, heights: &mut Vec<Option<f64>>, bottom: f64) {
    let mut i = 0;
    while i < regions.len() {
        let cut = |j: usize| floors.get(j).is_some_and(|f| *f != FloorSides::Outline);
        let ends = |j: usize| heights.get(j).copied().flatten().map_or(bottom, |z| z.max(bottom));
        let within = |j: usize| {
            j != i
                && cut(j)
                && !solidcraft_cam_toolpath::floor_over(ends(j), ends(i))
                && lies_in(&regions[i], &regions[j])
                && !(j > i && lies_in(&regions[j], &regions[i]))
        };
        // The part's outline named by two of its edges is one outline.
        let again = |j: usize| !cut(j) && lies_in(&regions[i], &regions[j]) && lies_in(&regions[j], &regions[i]);
        if (cut(i) && (0..regions.len()).any(within)) || (!cut(i) && (0..i).any(again)) {
            regions.remove(i);
            floors.remove(i);
            heights.remove(i);
        } else {
            i += 1;
        }
    }
}

/// A note for each picked floor of `cut_into` (its body, height and outline) that the part spreads
/// out from below, past a side no wall stands on: a sloped open end, or a step under the floor. The
/// toolpath stops there as at a wall, which nothing else says (Verify Vera on #795). `part` is what
/// the tool is kept off at the depth `bottom`.
fn open_ends_kept(st: &ModelState, frame: &Frame, cut_into: &[(String, f64, Region2)], part: &[Obstacle], bottom: f64) -> Vec<Finding> {
    use solidcraft_cam_toolpath::offset::offset_regions;
    use solidcraft_kernel_api::BoolOp;
    // Past a side by this much (mm) is past the part's own reading, which is never cut as a wall.
    const PAST: f64 = 0.05;
    // Less of it than this (square mm) is a corner, not a side.
    const CORNER: f64 = 0.1;
    // The largest fillet (mm, 1 in) at a wall's foot that is still read as that wall.
    const FOOT: f64 = 25.4;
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
        // This far up, a fillet at a wall's foot has already drawn back from the floor.
        let drawn_back = (2.0 * FOOT * up).sqrt().max(4.0 * PAST);
        let walls = if walls.is_empty() { walls } else { offset_regions(&Solidcore, &walls, drawn_back).ok()? };
        let past = if walls.is_empty() { band } else { boolean(&band, &walls, BoolOp::Cut)? };
        let side = past.iter().find(|r| region_area(r) > CORNER)?;
        let at = side.outer.segs.first().map(solidcraft_math::Seg2Geom::start)?;
        let text = "Below the floor you picked, the part stands out past this open side (a sloped end or a step), so the side was cut as a wall: check the stock left along it";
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
}

/// What [`picks_fit`] reads, taken off the design so it can be worked out away from the window's
/// thread: the part's sections take long on a big plate (Verify Vera, 2026-12-23).
pub struct PicksFitJob {
    st: Arc<ModelState>,
    bodies: Vec<String>,
    frame: Frame,
    tool: Tool,
    strategy: Strategy,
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
    Some(PicksFitJob { st, bodies: setup.part_bodies.clone(), frame, tool: tool.clone(), strategy: strategy.clone() })
}

impl PicksFitJob {
    /// The answer; `None` as [`picks_fit`] says, or once `stop` is set.
    pub fn run(&self, stop: &AtomicBool) -> Option<PicksRead> {
        fit_of(&self.st, &self.bodies, &self.frame, &self.tool, &self.strategy, stop)
    }
}

fn fit_of(st: &ModelState, bodies: &[String], frame: &Frame, tool: &Tool, strategy: &Strategy, stop: &AtomicBool) -> Option<PicksRead> {
    let (Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. } | Strategy::Contour2d { passes, .. }) = strategy else {
        return None;
    };
    // Each area with the side its tool is on, and the heights its open sides are read at.
    let mut areas: Vec<(Region2, Side, Option<f64>)> = Vec::new();
    let mut tabs = None;
    match strategy {
        Strategy::Pocket2d { faces, .. } | Strategy::Adaptive2d { faces, .. } => {
            let from_outside = matches!(strategy, Strategy::Adaptive2d { from_outside: true, .. });
            let depth = passes.bottom + passes.axial_stock_to_leave;
            let (mut regions, mut floors, mut heights) = (Vec::new(), Vec::new(), Vec::new());
            for reference in faces {
                if stop.load(Ordering::Relaxed) {
                    return None;
                }
                let (read, z) = if names_edge(st, bodies, reference) {
                    let read = cleared_loop(st, bodies, frame, Some(tool), reference, from_outside, depth).ok()?;
                    (read.regions.into_iter().map(|r| (r, read.sides)).collect::<Vec<_>>(), None)
                } else {
                    let (b, i) = locate(st, bodies, reference, RefKind::Face).ok()?;
                    let z = height_of(frame, b, i);
                    // From outside, a floor the bottom goes below is the part that stays.
                    let stays =
                        from_outside && z.is_some_and(|z| solidcraft_cam_toolpath::floor_over(z, solidcraft_cam_toolpath::lowest_cut(passes)));
                    let sides = |r: &Region2| if stays { FloorSides::Outline } else { floor_sides(frame, b, i, r, from_outside, tool) };
                    (floor(frame, b, i, reference).ok()?.into_iter().map(|r| (r.clone(), sides(&r))).collect(), z)
                };
                heights.extend(read.iter().map(|_| z));
                let (r, f): (Vec<_>, Vec<_>) = read.into_iter().unzip();
                regions.extend(r);
                floors.extend(f);
            }
            drop_covered(&mut regions, &mut floors, &mut heights, passes.bottom);
            // Each floor's open sides are read just over that floor, or over the bottom.
            let at = |z: Option<f64>| z.map_or(passes.bottom, |z| z.max(passes.bottom));
            areas.extend(regions.into_iter().zip(floors).zip(heights).map(|((r, sides), z)| match sides {
                FloorSides::Outline if from_outside => (r, Side::Outside, None),
                FloorSides::Open => (r, Side::Inside, Some(at(z))),
                _ => (r, Side::Inside, None),
            }));
        }
        Strategy::Contour2d { edges, open_chain: false, .. } if !edges.is_empty() => {
            let (by_side, _) = contour_by_side(st, bodies, frame, strategy).ok()?;
            let mut used = Vec::new();
            for one in if by_side.is_empty() { std::slice::from_ref(strategy) } else { &by_side } {
                let Strategy::Contour2d { edges, side, .. } = one else { continue };
                let read = edge_loops(st, bodies, frame, edges, true).ok()?;
                areas.extend(read.loops.into_iter().map(|(r, _, _)| (r, *side, read.top.filter(|_| *side == Side::Inside))));
                used.extend(read.used);
            }
            let tall = |id: &String| st.body(id).and_then(|b| span(b.edge_points().iter().flat_map(|(_, pts)| pts.iter().map(|p| frame.height(*p)))));
            let plate = used.iter().filter_map(tall).map(|(lo, hi)| hi - lo).fold(0.0, f64::max);
            let outline = areas.iter().map(|(r, _, _)| outline_length(&r.outer)).fold(0.0, f64::max);
            tabs = Some(Tabs::starting(plate, outline));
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
    (fit.pockets > 0 || tabs.is_some()).then_some(PicksRead { fit, tabs })
}

/// How close beside a floor (mm) [`walls_beside`] looks for the part's walls.
const BESIDE: f64 = 0.01;

/// A red finding for every picked floor of a pocket or adaptive that `made` leaves uncut, whatever
/// the cause (George's SurfCAM bar, 2026-12-22: the floor was left whole, nothing said so, and the
/// drills after it came down through it at rapid). A face the operation goes below as an outline
/// from outside the stock (a top with no wall beside it) is meant to stay. A toolpath not made at
/// all already says so in red.
fn floors_not_cut(st: &ModelState, setup: &Setup, frame: &Frame, strategy: &Strategy, tool: &Tool, made: &Toolpath) -> Vec<Finding> {
    let (faces, passes, from_outside) = match strategy {
        Strategy::Pocket2d { faces, passes, .. } => (faces, passes, false),
        Strategy::Adaptive2d { faces, passes, from_outside, .. } => (faces, passes, *from_outside),
        _ => return Vec::new(),
    };
    if made.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        return Vec::new();
    }
    // A fixture or another part in the way is named where it stands: only a floor left whole is
    // said again here.
    let kept_off = made.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. } | FindingKind::PartBlocked { .. }));
    let depth = passes.bottom + passes.axial_stock_to_leave;
    // Read before the loop: with every pick a floor, From outside clears the picks themselves.
    // One the bottom is below is read as the part that stays.
    let over = |(b, face): (&ModelBody, usize)| {
        let z = height_of(frame, b, face).filter(|z| solidcraft_cam_toolpath::floor_over(*z, solidcraft_cam_toolpath::lowest_cut(passes)))?;
        (from_outside || cut_into(st, &setup.part_bodies, passes, b, face).is_none()).then_some(z)
    };
    let beside = |(b, face): (&ModelBody, usize), reference: &str| {
        over((b, face)).is_none() && floor(frame, b, face, reference).is_ok_and(|regions| regions.iter().all(|r| walls_beside(frame, b, face, r)))
    };
    let outside =
        from_outside && !faces.iter().filter_map(|f| Some((locate(st, &setup.part_bodies, f, RefKind::Face).ok()?, f))).all(|(at, f)| beside(at, f));
    let mut out = Vec::new();
    for reference in faces {
        if names_edge(st, &setup.part_bodies, reference) {
            let Ok(read) = cleared_loop(st, &setup.part_bodies, frame, Some(tool), reference, from_outside, depth) else { continue };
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
        let Ok((b, face)) = locate(st, &setup.part_bodies, reference, RefKind::Face) else { continue };
        let over = over((b, face));
        if outside && over.is_some() {
            continue;
        }
        // A floor over the bottom is cut to itself.
        let depth = over.map_or(depth, |z| z + passes.axial_stock_to_leave);
        let Ok(regions) = floor(frame, b, face, reference) else { continue };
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
    out
}

/// How far above a floor (mm) [`closed_in`] reads the walls round it.
const CLOSED_IN_ABOVE: f64 = 1e-3;

pub(super) fn seg_reversed(s: &Seg2) -> Option<Seg2> {
    match *s {
        Seg2::Line { a, b } => Some(Seg2::Line { a: b, b: a }),
        Seg2::Arc { center, radius, start, sweep } => Some(Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep }),
        _ => None,
    }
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
    tool: Option<&Tool>,
    reference: &str,
    from_outside: bool,
    depth: f64,
) -> std::result::Result<ClearedLoop, String> {
    let found = edge_loops(st, bodies, frame, &[reference.to_string()], true)?;
    let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
    let mut sides = FloorSides::Closed;
    let mut area: Vec<Region2> = found.loops.iter().map(|(r, _, _)| r.clone()).collect();
    let mut opening = found.loops.iter().any(|(_, hole, _)| *hole);
    if !opening {
        // The outline of a face turned up is a floor's or a top's, as if the face were picked;
        // any other is the part's own.
        let edges = b.edge_points();
        let up = edges.get(index).and_then(|(faces, _)| faces.iter().map(|f| *f as usize).find(|f| floor(frame, b, *f, reference).is_ok()));
        if let (Some(face), Some(region)) = (up, area.first()) {
            sides = tool.map_or(FloorSides::Outline, |t| floor_sides(frame, b, face, region, from_outside, t));
            opening = sides != FloorSides::Outline;
        }
        if from_outside && !opening {
            return Ok(ClearedLoop { regions: area, body: b.name.clone(), sides: FloorSides::Outline, narrower_above: false, unread: Vec::new() });
        }
    }
    let z = found.heights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let cut = |x: &[Region2], y: &[Region2], op| Solidcore.region_boolean(x, y, op, 1e-6).map_err(|e| format!("`{reference}`: {e}"));
    let mut narrower_above = false;
    let level = z.min(depth);
    let (standing, unread) = standing_over(frame, b, level, tool.map_or(0.0, |t| t.corner_radius))?;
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
    // Said as heights over the picked edge, as a contour's are.
    let unread = unread.into_iter().map(|(lo, hi)| (lo - level, hi - level)).collect();
    Ok(ClearedLoop { regions: area, body: b.name.clone(), sides, narrower_above, unread })
}

/// Whether `region` is wider somewhere than what two readings of one wall can leave between them.
fn wider_than_a_sliver(region: &Region2) -> bool {
    solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, std::slice::from_ref(region), -BESIDE).map_or(true, |r| !r.is_empty())
}

/// Whether a reference a pocket was given is an edge: a loop to clear inside, not a floor.
fn names_edge(st: &ModelState, bodies: &[String], reference: &str) -> bool {
    locate(st, bodies, reference, RefKind::Face).is_err() && locate(st, bodies, reference, RefKind::Edge).is_ok()
}

/// What [`edge_loops`] read.
#[derive(Default)]
pub(crate) struct EdgeLoops {
    /// The loops' regions, each with whether it is a hole's loop (turned round) and its height
    /// (the flat face's, or the top of the modelled chamfer the edge is under).
    pub(crate) loops: Vec<(Region2, bool, f64)>,
    /// How wide the modelled chamfer each of `loops` stands under is across the top (mm, from
    /// the wall), index for index; 0 for an edge of a flat face.
    pub(crate) modelled: Vec<f64>,
    /// The whole area of the flat face each of `loops` goes round, its holes left out of it, with
    /// the face's body. `None` for a hole's loop, or one read off a section.
    faces: Vec<Option<(String, Region2)>>,
    /// The bodies they came from.
    pub(crate) used: Vec<String>,
    /// The height of the first edge, or of the top of the first modelled chamfer.
    pub(crate) top: Option<f64>,
    /// The height of each edge read.
    heights: Vec<f64>,
    /// Points along the picked edges, each with which of `loops` it is on.
    picked_at: Vec<(usize, Vec2)>,
    /// Edges whose loop could not be closed, said as findings (where, in words).
    pub(crate) findings: Vec<Finding>,
    /// Modelled chamfers the picks stand on: where, and the face's angle from the tool axis
    /// (radians), to check against the tool.
    pub(crate) chamfers: Vec<([f64; 3], f64)>,
    /// How much of each of `loops` was picked (mm along its edges), index for index.
    picked_length: Vec<f64>,
    /// The picks on each of `loops`, index for index.
    pub(crate) picks: Vec<Vec<String>>,
}

/// The faces a picked outline stands inside, down to `bottom`: a pass round an island in a moat
/// is kept out of the moat's far wall, which is the face round it, picked too (Verify Vera,
/// 2026-12-23: nothing stands over the picks there, so nothing else kept it out).
fn round_the_picks(found: &EdgeLoops, bottom: f64) -> Vec<OwnSection> {
    let mut out = Vec::new();
    for (i, ((_, _, top), face)) in found.loops.iter().zip(&found.faces).enumerate() {
        let Some((name, face)) = face else { continue };
        let holds = |r: &Region2| solidcraft_cam_toolpath::contour::stands_inside(&Solidcore, r, face).unwrap_or(false);
        if top - bottom >= THIN_SLAB && found.loops.iter().enumerate().any(|(j, (r, _, _))| i != j && holds(r)) {
            out.push(OwnSection { name: name.clone(), regions: vec![face.clone()], bottom, top: *top, over: None });
        }
    }
    out
}

/// The note for an outside contour whose picked edge the tool never gets to, `reach` off it (the
/// tool's radius and the stock left), because another picked outline touches it or stands closer
/// than the tool: the two are cut round as one (Verify Vera, 2026-12-23: never silent). Once per
/// operation, at the first such place.
fn joined_outlines_note(found: &EdgeLoops, reach: f64) -> Option<Finding> {
    use solidcraft_math::prelude::*;
    let place = |region: &Region2, p: Vec2| Solidcore.region_place(region, p).ok();
    let off = |region: &Region2, p: Vec2| region.outer.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    found.picked_at.iter().find_map(|(i, p)| {
        let (region, _, z) = found.loops.get(*i)?;
        let seg = region.outer.segs.iter().min_by(|a, b| a.distance_to(*p).total_cmp(&b.distance_to(*p)))?;
        let t = seg.closest_param(*p);
        let at = seg.point_at(t);
        let along = seg.part(t, 1.0).start_tangent().normalized().or_else(|| seg.end_tangent().normalized())?;
        // The area is on the left of its outline.
        let centre = at + Vec2::new(along.y, -along.x) * reach;
        let beside = found.loops.iter().enumerate().filter(|(j, _)| j != i).map(|(_, (other, _, _))| other).find(|other| {
            // An outline round this one (a boss on a picked floor) is cut on its own.
            place(other, at) != Some(RegionPlace::Inside) && (place(other, centre) == Some(RegionPlace::Inside) || off(other, centre) < reach - 1e-3)
        })?;
        let text = if off(beside, at) < 1e-3 {
            "Two picked outlines touch, so they are cut round as one: the wall between them is not cut. Make one Contour for each"
        } else {
            "Two picked outlines stand closer together than the tool, so they are cut round as one: the wall between them is not cut"
        };
        Some(Finding { at: [at.x, at.y, *z], kind: FindingKind::note(text, &[]) })
    })
}

impl EdgeLoops {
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
                    chamfer = Some((f, c.clamp(-1.0, 1.0).det_asin()));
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
        let across = (top - z).max(0.0) * angle.det_tan();
        ChamferEdge::Under(Modelled { top, across: if across.is_finite() { across } else { 0.0 }, angle, at: [first[0], first[1], top] })
    }))
}

/// The areas enclosed by the loops the picked `edges` run along. Each edge lies on a flat face at
/// right angles to the tool axis (the floor, top or bottom it bounds); the loop of that face
/// holding the edge is kept, a hole's loop turned round so it encloses the hole. An edge along the
/// bottom of a chamfer already modelled on the part (a tilted flat face or a cone round the tool
/// axis, above a wall) stands for the sharp edge the chamfer replaced: its loop is the wall's
/// outline, read from a section of the part at the edge's height, and the height is the chamfer
/// face's top. With `any_level` (a contour) every other level edge is read the same way, at its
/// own height, whatever faces meet there.
pub(crate) fn edge_loops(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    edges: &[String],
    any_level: bool,
) -> std::result::Result<EdgeLoops, String> {
    use solidcraft_math::prelude::*;
    let mut found = EdgeLoops::default();
    let mut picked: Vec<(String, Option<usize>, u64, usize, usize)> = Vec::new();
    let mut measured: Vec<(String, usize)> = Vec::new();
    for reference in edges {
        let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
        let all = b.edge_points();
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
        let tol = if true_shape::is_free_form_edge(&b.body, index) { resolve::TRUE_SHAPE } else { resolve::ON_PLANE };
        let level = faces.iter().map(|f| *f as usize).find(|f| {
            matches!(true_shape::face_surface(&b.body, *f), Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9)
        });
        // The loops to look in: the flat face's own outline, or for an edge under a modelled
        // chamfer, the part's section at the edge's height (the wall's outline there), then a
        // hair below it should the section through the edge itself not be read.
        let (face, regions, loop_top, modelled): (Option<usize>, Vec<Region2>, f64, f64) = 'read: {
            match level {
                Some(face) => {
                    let plane = frame.plane_at(z)?;
                    let on = Solidcore.planar_faces_on(&b.body, &plane, resolve::ON_PLANE).map_err(|e| format!("`{reference}`: {e}"))?;
                    let regions = on.into_iter().filter(|f| f.face == face).flat_map(|f| f.regions).collect();
                    (Some(face), resolve::lines_and_arcs(regions, resolve::TRUE_SHAPE), z, 0.0)
                }
                None => {
                    if !any_level && modelled_chamfer(b, frame, faces).is_none() {
                        return Err(format!(
                            "`{reference}` is not on a flat face square to the tool axis or along the bottom of a modelled chamfer: pick an edge of a flat face"
                        ));
                    }
                    let mut regions = Vec::new();
                    let step = 1e-3_f64.max(section_clearance(b));
                    for at in [z, z - step, z + step] {
                        regions =
                            frame.plane_at(at).ok().and_then(|plane| resolve::section_regions(&Solidcore, &b.body, &plane).ok()).unwrap_or_default();
                        if regions.iter().any(|r| {
                            std::iter::once(&r.outer)
                                .chain(r.holes.iter())
                                .any(|lp| edge_on_loop(&Region2 { outer: lp.clone(), holes: Vec::new() }, &local, tol))
                        }) {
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
                if !edge_on_loop(&alone, &local, tol) {
                    continue;
                }
                hit = true;
                // One loop once, however many of its edges are picked.
                let key = (b.name.clone(), face, if face.is_some() { 0 } else { z.to_bits() }, ri, li);
                let along_it = local.windows(2).flat_map(|w| [0.25, 0.5, 0.75].map(|t| w[0] + (w[1] - w[0]) * t));
                if let Some(i) = picked.iter().position(|k| *k == key) {
                    found.picked_at.extend(along_it.map(|p| (i, p)));
                    if let Some(l) = found.picked_length.get_mut(i) {
                        *l += along;
                    }
                    if let Some(p) = found.picks.get_mut(i) {
                        p.push(reference.clone());
                    }
                    continue;
                }
                found.picked_at.extend(along_it.map(|p| (picked.len(), p)));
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
        found.heights.push(z);
    }
    // Every pick left out leaves nothing to cut: said once, in shop words.
    if found.loops.is_empty() && !edges.is_empty() {
        return Err("the edges don't join into a closed loop (spline edges can't be used here yet): pick the edges round a flat face".into());
    }
    Ok(found)
}

/// Whether every point of an edge (in the loop's plane) lies on `alone`'s outline: exactly, as the
/// kernel decides, or within the plane tolerance, since points read back from a body carry
/// rounding noise (about 1e-13 mm on George's plate) that can read as just inside or outside.
/// `tol` is [`resolve::ON_PLANE`], or [`resolve::TRUE_SHAPE`] for the points of a free-form edge,
/// which run that close to the arc or line the outline has for it.
fn edge_on_loop(alone: &Region2, points: &[Vec2], tol: f64) -> bool {
    points.iter().all(|p| matches!(Solidcore.region_place(alone, *p), Ok(RegionPlace::Boundary)) || resolve::near_loop(&alone.outer, *p, tol))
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
    /// The height of each edge read.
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
    };
    // Per loop: where it was read (its body, the face or which section, and its height), the area
    // it encloses (on the left of its segments), its height, and the edges picked on it.
    let mut loops: Vec<((String, usize, u64, usize, usize), Region2, f64, Vec<ChainPick>)> = Vec::new();
    let near = |a: Vec2, b: Vec2| a.dist(b) < 1e-6;
    for reference in edges {
        let found = (|| -> std::result::Result<(), String> {
            let (b, index) = locate(st, bodies, reference, RefKind::Edge)?;
            let all = b.edge_points();
            let (faces, pts) = all.get(index).ok_or_else(|| format!("`{reference}`: the edge could not be read"))?;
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
            let (Some(&first), Some(&last)) = (local.first(), local.last()) else {
                return Err(format!("`{reference}`: the edge has no points"));
            };
            let exact = level_edge(frame, b, index, reference).ok();
            // The outlines the edge may run along, each with how far off them it may lie: the
            // flat face's it borders, else the part's own section at the edge's height, or just
            // below or above it where the kernel can't read one through the edge itself. So any
            // level edge will do, whatever faces meet there (a circle
            // between a straight cylinder and a radius).
            let flat = faces.iter().map(|f| *f as usize).find(|f| {
                matches!(true_shape::face_surface(&b.body, *f), Some(FaceSurface::Plane { normal, .. }) if dot(arr(normal.vec()), frame.z).abs() > 1.0 - 1e-9)
            });
            let step = CHAIN_PROBE.max(section_clearance(b));
            for attempt in 0..4 {
                let (regions, tol) = match attempt {
                    0 => {
                        let Some(face) = flat else { continue };
                        let plane = frame.plane_at(z)?;
                        let on = Solidcore.planar_faces_on(&b.body, &plane, resolve::ON_PLANE).map_err(|e| format!("`{reference}`: {e}"))?;
                        (on.into_iter().filter(|f| f.face == face).flat_map(|f| f.regions).collect::<Vec<_>>(), 1e-6)
                    }
                    n => {
                        let (at, tol) = [(z, 1e-6), (z - step, 2.0 * step), (z + step, 2.0 * step)][n - 1];
                        let read = frame.plane_at(at).ok().and_then(|plane| resolve::section_regions(&Solidcore, &b.body, &plane).ok());
                        (read.unwrap_or_default(), tol)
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
                        let pick = ChainPick { exact, first, last, tol, reference: reference.clone() };
                        if !cut_at_picks(&segs, std::slice::from_ref(&pick)).iter().any(|g| pick.covers(g)) {
                            continue;
                        }
                        let read_at = if attempt == 0 { flat.unwrap_or(usize::MAX) } else { usize::MAX - attempt };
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
            Err(format!("`{reference}`: no closed outline of lines and arcs runs through the edge"))
        })();
        if let Err(why) = found {
            out.left_out.push((reference.clone(), why));
        }
    }
    if out.z.is_none() {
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
    for (area, segs, names, z, body, whole) in runs {
        let leave = |out: &mut EdgeChains, why: &str| {
            for n in &names {
                out.left_out.push((n.clone(), why.to_string()));
            }
        };
        if whole && groups.is_some() {
            out.closed_picks.extend(names);
            continue;
        }
        let (s, e) = (segs[0].start(), segs[segs.len() - 1].end());
        if !whole && (forked(s) || forked(e)) {
            leave(&mut out, "this pick meets two other picked edges at one corner, so the open contour cannot tell which way to run");
            continue;
        }
        // Metal is read from the part, so the metal side of a part edge is the part itself: an
        // offset there would cut into it (Verify Vera on #577: Inside is left out red).
        if side == Side::Inside && !whole {
            leave(&mut out, "Inside puts the tool in the part on an open chain: pick Outside or On");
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
            let Some((inner, outer)) = strips(&area, &segs, CHAIN_PROBE)? else {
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
                true => (hits(&inner, own_above, &[])?, hits(&outer, own_above, &[])?),
                false => (hits(&inner, above, below)?, hits(&outer, above, below)?),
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
            let smooth = left == right && !meets(&inner, above)? && !meets(&outer, above)? && meets(&inner, own_below)? && meets(&outer, own_below)?;
            if smooth {
                for width in CHAIN_LOOK {
                    let Ok(Some((inner, outer))) = strips(&area, &segs, width) else { continue };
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
                let (l, r) = (hits(&inner, own_above, own_below)?, hits(&outer, own_above, own_below)?);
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
                    let (over_l, over_r) = (hits(&inner, over, below)?, hits(&outer, over, below)?);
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
                        room |= meets(&inner, own)? != meets(&outer, own)? && metal(out, all)? < 0.99 * whole;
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
            outside_area = air_outside;
        }
        out.runs.push(([s.x, s.y, z], names.clone()));
        if whole {
            // Inside asks for the inside of the loop: right for a hole, in the part for an outline.
            if side == Side::Inside && outside_area {
                leave(&mut out, "Inside puts the tool in the part here, as the air is outside this loop: pick Outside or On");
                continue;
            }
            let text = if outside_area || on {
                "The picked edges close a whole loop, so it is cut all the way round as a closed contour"
            } else {
                "The picked edges close a whole loop, so it is cut all the way round, inside it where the air is"
            };
            out.notes.push(Finding { at: [s.x, s.y, z], kind: FindingKind::note(text, &[]) });
            out.closed_picks.extend(names);
            if outside_area {
                out.closed.push(area)
            } else {
                out.closed_openings.push(area)
            }
            continue;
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
fn open_sides(st: &ModelState, bodies: &[String], frame: &Frame, regions: &[Region2], z: f64) -> std::result::Result<Vec<Seg2>, String> {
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
        // Clear of the floor by the body's tolerance too (`section_clearance`).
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
        return Err(format!("`{reference}`: the edge could not be read"));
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

/// A cylindrical face along the tool axis as a hole: its axis, top and depth in `frame`.
fn hole(frame: &Frame, b: &ModelBody, face: usize, reference: &str) -> std::result::Result<(Hole, f64), String> {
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
fn open_below(frame: &Frame, b: &ModelBody, at: [f64; 2], floor: f64, radius: f64) -> f64 {
    let mut open = 0.0;
    for k in 1..=OPEN_STEPS {
        let d = f64::from(k) * OPEN_STEP;
        if !air_round(frame, b, at, floor - d, radius) {
            break;
        }
        open = d;
    }
    open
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
/// body can't be read.
fn open_to_the_bottom(st: &ModelState, bodies: &[String], frame: &Frame, h: &Hole) -> f64 {
    let Some(radius) = h.diameter.map(|d| d / 2.0).filter(|_| h.open_depth > 0.0) else { return h.open_depth };
    let r = OPEN_RADIUS * radius;
    let up = 0.5 * h.depth;
    let start = h.top - h.depth + up;
    let down = [-frame.z[0], -frame.z[1], -frame.z[2]];
    let mut open = f64::INFINITY;
    for b in bodies.iter().filter_map(|n| st.body(n)) {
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
fn drilled_to(st: &ModelState, bodies: &[String], frame: &Frame, h: &mut Hole, z: f64) -> Option<Finding> {
    use solidcraft_cam_toolpath::drill::{OPEN_ALL, THROUGH_TOL};
    if z >= h.top - THROUGH_TOL {
        let text = "The face picked for the bottom is not under this hole, so it is drilled to its own depth";
        return Some(Finding { at: [h.at.x, h.at.y, h.top], kind: FindingKind::note(text, &[]) });
    }
    let floor = h.top - h.depth;
    let open = open_to_the_bottom(st, bodies, frame, h);
    h.depth = h.top - z;
    if z >= floor - THROUGH_TOL {
        // Short of its own floor: the rest of the hole is open under it.
        h.open_depth = (z - floor).max(0.0) + open;
        return None;
    }
    h.open_depth = OPEN_ALL;
    h.open_depth = open_to_the_bottom(st, bodies, frame, h);
    let through = floor - open - z;
    let text = "Drills on through the part under this hole, down to the face picked for its bottom: up to {} of it";
    (through > THROUGH_TOL).then(|| Finding { at: [h.at.x, h.at.y, floor - open], kind: FindingKind::note(text, &[through]) })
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
/// gives no angle. `None` for anything else, which goes as deep as it says.
fn adds_its_point(strategy: &Strategy, tool: &Tool) -> Option<f64> {
    use solidcraft_cam_toolpath::drill::USUAL_POINT;
    use solidcraft_doc::manufacture::model::{DrillCycle, ToolKind};
    use solidcraft_math::prelude::*;
    let Strategy::Drill { cycle, chamfer: None, tip_through: false, break_through, bottom_face: None, .. } = strategy else { return None };
    if *break_through != 0.0 || matches!(cycle, DrillCycle::Tap { .. }) || tool.kind != ToolKind::Drill {
        return None;
    }
    let angle = tool.tip_angle.filter(|a| a.is_finite() && *a > 1e-3 && *a < std::f64::consts::PI).unwrap_or(USUAL_POINT.to_radians());
    Some(tool.diameter / 2.0 / (angle / 2.0).det_tan()).filter(|p| p.is_finite() && *p > 0.0)
}

/// The smallest drill, in pitches under the tap's own size, whose hole counts as the tap's: a full
/// 60 degree thread takes 1.08, and a smaller pilot is opened by a later drill.
const DEEPEST_TAP_DRILL: f64 = 1.3;

/// How far apart (mm) the middles of a drilled hole and of the tap after it may be and still be one.
const SAME_HOLE: f64 = 0.01;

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
pub(super) fn drill_hole(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    reference: &str,
    chamfer: bool,
) -> std::result::Result<(Hole, f64, String), String> {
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
    let exact = true_shape::edge_exact(&b.body, index)
        .ok_or_else(|| format!("`{reference}`: this edge couldn't be measured: pick another edge of the same face"))?;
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
fn section_clearance(b: &ModelBody) -> f64 {
    let t = b.body.tolerance();
    if t.is_finite() && t > 0.0 { 2.0 * t } else { 0.0 }
}

/// How far apart (mm) the ends of `b`'s section curves `z` up `frame` may be and still be joined,
/// tried in turn while the section doesn't close. An edge that climbs slowly over a floor, a
/// fillet's running out up a flat side wall, is only as true as it was made, and a plane crossing
/// it at a slant finds the two faces' ends further apart than that: such a part, modelled here,
/// was refused at 8 of 10 heights and read at 1e-4 (George's comparison part 8, 2026-12-23).
///
/// Past 1e-4, never over the body's own tolerance. Never over half the way to a flat face either:
/// the kernel takes a flat face that near the plane for the section, so a floor would be read as
/// part standing over it.
fn section_joins(frame: &Frame, b: &ModelBody, z: f64) -> impl Iterator<Item = f64> {
    let near = flat_heights(frame, b).map(|h| (h - z).abs()).fold(f64::INFINITY, f64::min);
    let most = (near / 2.0).min(b.body.tolerance().max(1e-4));
    [1e-4, 1e-3, 1e-2].into_iter().filter(move |join| *join <= most)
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

/// `b`'s section at the first of `heights` the kernel reads: a later height is a retry further
/// from the face below it. The first refusal is kept for when none reads.
fn section_clear(frame: &Frame, b: &ModelBody, heights: &[f64]) -> std::result::Result<Vec<Region2>, String> {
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
    Err(format!("the shape of {} could not be read at one height", b.name))
}

/// Two levels of a body's prisms closer than this (mm) are one level; see `prisms`.
const THIN_SLAB: f64 = 1e-4;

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
        if stop.is_some_and(|f| f.load(Ordering::Relaxed)) { Err(STOPPED.into()) } else { section_clear(frame, b, heights) }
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
        let (z0, z1) = (min[2].max(lo), max[2].min(hi));
        levels.extend([z0, z1]);
        sloped.push((z0, z1, rectangle(min, max)));
        looks.push((Looks::of(&b.body, face, surface.as_ref(), frame.z), min, max));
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

/// Which way a slanted face looks along the tool axis, all over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looks {
    Up,
    Down,
    /// Both ways (a round face), or it can't be told.
    Either,
}

impl Looks {
    /// How `face` of `body`, lying on `surface`, looks along `up`.
    fn of(body: &solidcraft_kernel::Body, face: usize, surface: Option<&FaceSurface>, up: [f64; 3]) -> Looks {
        let along = match surface {
            Some(FaceSurface::Plane { normal, .. }) => Some(dot(arr(normal.vec()), up)),
            // A cone's own normal leans back from the way it opens, all round by its half angle:
            // one way along `up` while its axis leans less than that. A free-form face that is only
            // nearly a cone has no side of its own to go by.
            Some(FaceSurface::Cone { axis, half_angle, .. }) if solidcraft_kernel::face_surface(body, face).is_some() => {
                let opens = dot(arr(axis.vec()), up);
                let steady = opens.abs() > half_angle.det_cos() + 1e-6;
                body.face_sense(face).filter(|_| steady).map(|out| if out { -opens } else { opens })
            }
            _ => None,
        };
        match along {
            Some(a) if a > 1e-9 => Looks::Up,
            Some(a) if a < -1e-9 => Looks::Down,
            _ => Looks::Either,
        }
    }
}

/// The lowest and highest corner in `frame` of a box in the world.
fn box_in(frame: &Frame, bx: &cad_geom::Aabb3) -> ([f64; 3], [f64; 3]) {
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

/// The setup's part bodies that `picked` (the bodies an operation's picks are on) leaves out, as
/// prisms in `frame`, for a 2.5D strategy to keep its tool out of (George's comparison part 3,
/// 2026-12-22: a contour round a plate ran through the corner bodies beside it). A body that
/// can't be read is a red finding, never a refusal. The stock's own body and a fixture's are not
/// parts. A face with nothing picked cuts no body of its own: in a setup of several it keeps out
/// of each one standing above its bottom. None for a strategy that cuts nothing itself or is made
/// elsewhere, or with nothing picked.
fn other_parts(st: &ModelState, setup: &Setup, frame: &Frame, strategy: &Strategy, picked: &[String]) -> (Vec<Obstacle>, Vec<Finding>) {
    let (mut parts, mut findings) = (Vec::new(), Vec::new());
    let reads = match strategy {
        Strategy::Face { .. } => setup.part_bodies.len() > 1,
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
    if !reads {
        return (parts, findings);
    }
    let mut seen: Vec<&String> = Vec::new();
    for name in &setup.part_bodies {
        let stock = matches!(&setup.stock, Stock::Body { body, also } if body == name || also.contains(name));
        if picked.contains(name) || stock || setup.fixture_bodies.contains(name) || seen.contains(&name) {
            continue;
        }
        seen.push(name);
        // One gone from the design is said for every strategy ([`bodies_gone`]).
        let Some(b) = st.body(name) else { continue };
        let read = if b.body.is_mesh() { Err("it is a mesh".to_string()) } else { prisms(frame, b, ObstacleKind::Part) };
        match read {
            Ok(p) => parts.extend(p),
            Err(e) => findings.push(Finding {
                at: [0.0; 3],
                kind: FindingKind::PartNotKept {
                    body: name.clone(),
                    why: format!("{name}, another part body in this setup, could not be read ({e}), so the tool was not kept out of it"),
                },
            }),
        }
    }
    (parts, findings)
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

/// The most the box of a sloped face may end from a flat one (mm) and be taken to end at it, however
/// loose the body: .004 in.
const FLAT_TOUCH_MOST: f64 = 0.1;

/// `b` where it stands over `level` (a contour's or chamfer's picked edges), as the sections the
/// operation keeps its cutter out of: an upright stretch once, exact over all its heights; a stretch with a sloped
/// or curved face at single heights, exact at each, close together over `level` where the
/// cutter's corner is (`corner`, its radius) and at a sideways cylinder's widest. Never more than
/// the body, so no good cut is lost.
fn standing_over(frame: &Frame, b: &ModelBody, level: f64, corner: f64) -> std::result::Result<Standing, String> {
    let all = b.edge_points();
    let boxes = b.body.face_boxes().ok_or_else(|| format!("body {:?}: the kernel could not box its faces", b.name))?;
    let edges = span(all.iter().flat_map(|(_, pts)| pts.iter().map(|p| frame.height(*p))));
    let mut levels: Vec<f64> = edges.map(|(lo, hi)| vec![lo, hi]).unwrap_or_default();
    let mut sloped: Vec<(f64, f64)> = Vec::new();
    for face in 0..b.body.face_count() {
        match true_shape::face_surface(&b.body, face) {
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
        let heights = (0..8).map(|c| {
            let corner = [
                if c & 1 == 0 { bx.min.x } else { bx.max.x },
                if c & 2 == 0 { bx.min.y } else { bx.max.y },
                if c & 4 == 0 { bx.min.z } else { bx.max.z },
            ];
            frame.point_in(corner)[2]
        });
        if let Some((lo, hi)) = span(heights) {
            sloped.push((lo, hi));
        }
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
        let near = flat.iter().copied().filter(|f| (f - z).abs() <= clear.min(FLAT_TOUCH_MOST));
        near.reduce(|a, b| if (b - z).abs() < (a - z).abs() { b } else { a }).unwrap_or(z)
    };
    for s in &mut sloped {
        *s = (settled(s.0), settled(s.1));
        levels.extend([s.0, s.1]);
    }
    let top = edges.map_or(level, |(_, hi)| hi);
    let top = sloped.iter().map(|(_, hi)| *hi).fold(top, f64::max);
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
fn read_close<T>(
    heights: &[f64],
    read: impl Fn(f64) -> std::result::Result<T, String>,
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
    for &z in heights {
        match read(z) {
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
    gaps.retain(|(lo, hi)| hi - lo > UNREAD_SAID);
    good.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok((good, gaps))
}

/// The lowest of the picked edges' `heights`, when they are not all at one height.
fn lowest_of_several(heights: &[f64]) -> Option<f64> {
    span(heights.iter().copied()).filter(|(lo, hi)| hi - lo >= THIN_SLAB).map(|(lo, _)| lo)
}

/// The most a section may stand over a chamfer's edges (mm) and be taken as the face they bound,
/// however loose the body: .004 in.
const CHAMFER_TOUCH_MOST: f64 = 0.1;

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
    frame: &Frame,
    parts: &[Strategy],
    tool: Option<&Tool>,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    let (mut g, mut used, mut findings) = (Geometry::default(), Vec::new(), Vec::new());
    let mut refused = None;
    for one in parts {
        let Strategy::Contour2d { edges, side, .. } = one else { continue };
        match geometry(st, setup, frame, one, tool) {
            Ok((of_side, bodies, found)) => {
                g.top = g.top.into_iter().chain(of_side.top).reduce(f64::max);
                let body = bodies.first().cloned().unwrap_or_default();
                g.by_side.push(solidcraft_cam_toolpath::SideGroup { side: *side, geometry: of_side, body });
                used.extend(bodies);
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

/// The geometry `strategy` cuts, in `frame`, the bodies it was read from, and a red finding for
/// each pick that could not be read (George's go-through rule, 2026-12-08: that pick is left
/// out and the rest is cut, never the whole operation refused; Verify Vera on #283). Nothing
/// picked gives no geometry, and the strategy names that. An error is left only for what is
/// read as one piece (a contour's joined edges) or can't be checked at all.
fn geometry(
    st: &ModelState,
    setup: &Setup,
    frame: &Frame,
    strategy: &Strategy,
    tool: Option<&Tool>,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    let bodies = &setup.part_bodies;
    let (by_side, found) = contour_by_side(st, bodies, frame, strategy)?;
    if !by_side.is_empty() {
        let (g, used, read) = geometry_by_side(st, setup, frame, &by_side, tool)?;
        return Ok((g, used, found.into_iter().chain(read).collect()));
    }
    let mut used = Vec::new();
    let mut left = Vec::new();
    // Findings about picks that were read (not left out), added after the readers.
    let mut read_notes: Vec<Finding> = Vec::new();
    // Notes with a place of their own, kept where they are.
    let mut placed: Vec<Finding> = Vec::new();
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
        Strategy::Face { .. } => {}
        Strategy::Pocket2d { faces, passes, .. } | Strategy::Adaptive2d { faces, passes, .. } => {
            let from_outside = matches!(strategy, Strategy::Adaptive2d { from_outside: true, .. });
            let depth = passes.bottom + passes.axial_stock_to_leave;
            let mut stays = false;
            let mut floors_cut_into = 0;
            let mut cut_floors: Vec<(String, f64, Region2)> = Vec::new();
            let mut edges_left: Vec<String> = Vec::new();
            for reference in faces {
                if names_edge(st, bodies, reference) {
                    match cleared_loop(st, bodies, frame, tool, reference, from_outside, depth) {
                        Ok(read) => {
                            if read.narrower_above {
                                let at = read
                                    .regions
                                    .first()
                                    .and_then(|r| r.outer.segs.first())
                                    .map_or([0.0; 3], |sg| [sg.start().x, sg.start().y, depth]);
                                let text = "The opening is wider below than the tool can reach from above: only what it reaches is cut";
                                read_notes.push(Finding { at, kind: FindingKind::note(text, &[]) });
                            }
                            read_notes.extend(not_read_over(&read.body, "the bottom of the cut", &read.unread));
                            g.floors.extend(read.regions.iter().map(|_| read.sides));
                            g.floor_heights.extend(read.regions.iter().map(|_| None));
                            g.regions.extend(read.regions);
                            used.push(read.body);
                        }
                        Err(why) => {
                            edges_left.push(said(reference, &why));
                            leave_out(reference, why);
                        }
                    }
                    continue;
                }
                match locate(st, bodies, reference, RefKind::Face).and_then(|(b, i)| Ok((floor(frame, b, i, reference)?, b, i))) {
                    Ok((regions, b, i)) => {
                        // A floor beside the part's walls is cut itself, never read as the part
                        // that stays (George's SurfCAM bar, 2026-12-22, and Bill's face 31), off
                        // the sides it is open on.
                        let z = height_of(frame, b, i);
                        let over = z.is_some_and(|z| solidcraft_cam_toolpath::floor_over(z, solidcraft_cam_toolpath::lowest_cut(passes)));
                        // One the bottom goes below is no floor to cut: from outside it is the part
                        // that stays (SurfCAM row 215, 2026-12-24: the middle opening was cleared
                        // and the outside left).
                        let sides = |r: &Region2| match tool {
                            Some(t) if !(over && from_outside) => floor_sides(frame, b, i, r, from_outside, t),
                            _ => FloorSides::Outline,
                        };
                        let into = cut_into(st, bodies, passes, b, i).filter(|_| over && !from_outside);
                        if let Some(under) = into {
                            let why = format!(
                                "The bottom is set {:.4} in below the floor you picked, so the cut goes into that floor",
                                under / MM_PER_INCH
                            );
                            read_notes.push(Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: b.name.clone(), why } });
                            floors_cut_into += 1;
                        }
                        let sides = |r: &Region2| match sides(r) {
                            FloorSides::Open if into.is_some() => FloorSides::CutInto,
                            sides => sides,
                        };
                        stays |= from_outside && over && regions.iter().any(|r| walls_beside(frame, b, i, r));
                        g.floor_heights.extend(regions.iter().map(|_| z.filter(|_| into.is_none())));
                        if let (Some(_), Some(z)) = (into, z) {
                            let open = regions.iter().filter(|r| sides(r).run_off());
                            cut_floors.extend(open.map(|r| (b.name.clone(), z, r.clone())));
                        }
                        g.floors.extend(regions.iter().map(sides));
                        g.regions.extend(regions);
                        used.push(b.name.clone());
                    }
                    Err(why) => leave_out(reference, why),
                }
            }
            // With nothing picked, From outside clears the stock round the part: not what a loop
            // that could not be cleared asked for.
            if from_outside && edges_left.len() == faces.len() && !edges_left.is_empty() {
                return Err(edges_left.swap_remove(0));
            }
            if stays {
                let text = "The bottom is below the floor you picked, so From outside clears the stock around the part and leaves that floor. To cut the floor, set the bottom to it";
                read_notes.push(Finding { at: [0.0; 3], kind: FindingKind::note(text, &[]) });
            }
            drop_covered(&mut g.regions, &mut g.floors, &mut g.floor_heights, passes.bottom);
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
        Strategy::Contour2d { edges, side, open_chain: true, .. } if !edges.is_empty() => {
            let read = edge_chains(st, bodies, frame, edges, *side, None)?;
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
                        read_notes.push(not_kept(format!("{name} is a mesh, so the open contour's run-outs were not checked against it")));
                        continue;
                    }
                    match prisms(frame, b, ObstacleKind::Part) {
                        Ok(p) => g.obstacles.extend(p),
                        Err(e) => read_notes.push(not_kept(format!(
                            "{name}'s shape could not be read ({e}), so the open contour's run-outs were not checked against it"
                        ))),
                    }
                }
            }
            // Kept out of the picked bodies where they stand over the chains, as a closed contour is.
            if let Some(tool) = tool.filter(|_| *side != Side::On) {
                let (own, not_kept) = own_part(st, frame, tool, &read.used, &read.heights, false);
                g.own_part = own;
                g.lowest_pick = lowest_of_several(&read.heights);
                read_notes.extend(not_kept);
            }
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
            let z = found.top;
            read_notes.extend(found.findings);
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
                        placed.push(Finding { at, kind: FindingKind::note(&text, &[]) });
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
                        let Some(b) = st.body(name) else { continue };
                        // A body that can't be read is named, and the contour still made.
                        match prisms(frame, b, ObstacleKind::Part) {
                            Ok(p) => g.obstacles.extend(p),
                            Err(e) => {
                                let why = format!("{name}'s shape could not be read ({e}), so the contour's open ends were not checked against it");
                                read_notes.push(Finding { at: [0.0; 3], kind: FindingKind::PartNotKept { body: name.to_string(), why } });
                            }
                        }
                    }
                }
            }
            if let Some(tool) = tool {
                let (own, not_kept) = own_part(st, frame, tool, &found.used, &found.heights, false);
                g.own_part = own;
                g.lowest_pick = lowest_of_several(&found.heights);
                read_notes.extend(not_kept);
            }
            g.regions = regions;
            g.top = z;
            used.extend(found.used);
        }
        Strategy::Contour2d { edges, .. } | Strategy::Chamfer2d { edges, .. } => {
            if !edges.is_empty() {
                let chamfer = matches!(strategy, Strategy::Chamfer2d { .. });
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
                            let (lo, hi) =
                                span(pts.iter().map(|p| frame.height(*p))).ok_or_else(|| format!("`{reference}`: the edge has no points"))?;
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
                            same(l.0, level.0)
                                && same(l.1, level.1)
                                && l.2.map(|m| m.1).zip(level.2.map(|m| m.1)).map_or(l.2.is_some() == level.2.is_some(), |(a, b)| same(a, b))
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
                let mut found = edge_loops(st, bodies, frame, &edges, !chamfer)?;
                if let Strategy::Contour2d { open_chain: false, .. } | Strategy::Chamfer2d { open_chain: false, .. } = strategy {
                    read_notes.extend(found.whole_loop_note());
                }
                found.used.extend(chained);
                found.chamfers.extend(chamfers_met);
                let mut round = Vec::new();
                if let (Strategy::Contour2d { side: Side::Outside, passes, .. }, Some(tool)) = (strategy, tool) {
                    placed.extend(joined_outlines_note(&found, tool.diameter / 2.0 + passes.radial_stock_to_leave));
                    round = round_the_picks(&found, passes.bottom);
                }
                // The picked bodies themselves, where they stand over the picked edges: over the
                // lowest of a contour's, over each height a chamfer cuts at.
                if let Some(tool) = tool.filter(|_| !matches!(strategy, Strategy::Contour2d { side: Side::On, .. })) {
                    let levels: Vec<f64> = match chamfer {
                        true => found.loops.iter().map(|(_, _, z)| *z).chain(g.chain_levels.iter().map(|l| l.0)).collect(),
                        false => found.heights.clone(),
                    };
                    let (own, not_kept) = own_part(st, frame, tool, &found.used, &levels, chamfer);
                    g.own_part = own;
                    g.own_part.extend(round);
                    g.lowest_pick = lowest_of_several(&levels);
                    read_notes.extend(not_kept);
                }
                // A chamfer cuts a picked hole's loop from inside (an opening: material outside
                // it); a contour follows every loop as an area, its side chosen by the operation.
                // Each loop keeps its own height: a chamfer cuts every pick at the height of the
                // face its edges are on (a modelled chamfer's top), so picks at several heights
                // are each cut at theirs (George, 2026-12-07). Each loop also carries the width of
                // the chamfer modelled on it, which the operation's width is cut past (George,
                // 2026-12-22, like Fusion).
                let modelled = found.modelled.iter().copied().chain(std::iter::repeat(0.0));
                for ((region, hole, z), width) in found.loops.into_iter().zip(modelled) {
                    if chamfer && hole {
                        g.openings.push(region);
                        g.opening_tops.push(z);
                        g.opening_chamfers.push(width);
                    } else {
                        g.regions.push(region);
                        if chamfer {
                            g.region_tops.push(z);
                            g.region_chamfers.push(width);
                        }
                    }
                }
                // A chamfer is cut at the height of the face its edges are on.
                g.top = found.top.or(g.top);
                used.extend(found.used);
                read_notes.extend(found.findings);
                // The modelled chamfers the picks stand on, which the strategy checks against
                // its tool's angle.
                if chamfer {
                    g.modelled_chamfers = found.chamfers;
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
            let point = tool.and_then(|t| adds_its_point(strategy, t));
            for reference in holes {
                match drill_hole(st, bodies, frame, reference, chamfer.is_some()) {
                    Ok((mut h, diameter, body)) => {
                        if let Some(z) = bottom {
                            read_notes.extend(drilled_to(st, bodies, frame, &mut h, z));
                            used.extend(bodies.iter().cloned());
                        } else if *to_stock_bottom {
                            h.open_depth = open_to_the_bottom(st, bodies, frame, &h);
                            used.extend(bodies.iter().cloned());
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
        Strategy::Bore { holes, internal, passes, .. } => {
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
            let typed = tool.filter(|_| !own);
            let mut past_each = typed.map_or_else(Vec::new, |tool| {
                let walls: Vec<_> = located.iter().map(|l| l.as_ref().ok().copied()).collect();
                bored_into_the_part(frame, &walls, passes.bottom + passes.axial_stock_to_leave, tool)
            });
            for (n, (reference, located)) in holes.iter().zip(located).enumerate() {
                let mut past = past_each.get_mut(n).and_then(Option::take);
                let found = located.and_then(|(b, i)| {
                    let ends = foot(b, i);
                    let bottom = ends.unwrap_or(passes.bottom) + passes.axial_stock_to_leave;
                    // A whole round hole is bored as before; inside, any other wall (a slot's
                    // side or round end, a pocket's) is bored round the loop of walls it is on.
                    match bore_hole(frame, b, i, reference, *internal, bottom) {
                        Ok(h) if h.full || !*internal => Ok((Some(BoreHole { bottom: ends, ..h }), None, ends, b.name.clone())),
                        Ok(h) if h.cone.is_some() => Err(format!("`{reference}`: the cone does not go all the way round, so it can't be bored")),
                        Ok(h) => {
                            let w = wall_loop(frame, b, i, reference)?;
                            // A hole whose wall is in free-form halves is one whole hole.
                            Ok(match round_loop(&w) {
                                Some((at, diameter)) => (Some(BoreHole { at, diameter, full: true, bottom: ends, ..h }), None, ends, b.name.clone()),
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
        Strategy::Trace { curves, .. } => {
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
                let bands = tool.and_then(|t| solidcraft_cam_toolpath::probe::tool_bands(t).ok());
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
    left.extend(placed);
    Ok((g, used, left))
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

/// Whether `region` lies in `other`: a lower floor picked beside the one it opens in, which already
/// clears it.
fn lies_in(region: &Region2, other: &Region2) -> bool {
    use solidcraft_math::prelude::*;
    !region.outer.segs.is_empty()
        && region.outer.segs.iter().all(|s| {
            [s.start(), s.mid()].iter().all(|p| matches!(Solidcore.region_place(other, *p), Ok(RegionPlace::Inside | RegionPlace::Boundary)))
        })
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
            let depth = cone.top - cone.bottom;
            let h = Hole { at, top: cone.top, depth, diameter: Some(cone.top_diameter), open_depth: 0.0, standing: None };
            (h, cone.top_diameter, Some(cone))
        }
        None => {
            let (h, diameter) = hole(frame, b, face, reference)?;
            (h, diameter, None)
        }
    };
    let (is_hole, full) = round_wall(frame, b, face, reference, h.at)?;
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
            || matches!(b.body.classify_point(Vec3 { x: under[0], y: under[1], z: under[2] }), Ok(solidcraft_kernel::PointClass::Inside)));
    Ok(BoreHole { at: h.at, diameter, start_diameter: None, start_bottom: None, start_top: None, floor, full, cone, bottom: None })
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
            let round = pieces.get(face).into_iter().flatten().copied().filter(|p| *p != face);
            let faces: Vec<usize> = std::iter::once(face).chain(round).collect();
            let of_wall = |fs: &[u32]| fs.iter().any(|f| faces.contains(&(*f as usize)));
            let points: Vec<[f64; 3]> = edges.iter().filter(|(fs, _)| of_wall(fs)).flat_map(|(_, pts)| pts.iter().map(|p| arr(*p))).collect();
            digs.extend(under_wall(frame, b, face, &points, bottom, lowest, tool).map(|u| (n, u)));
        }
        // One point a wall finds nearly every floor; the rest are asked only where it didn't.
        for (from, to) in [(0, 1), (1, usize::MAX)] {
            let asked: Vec<(usize, usize)> = digs
                .iter()
                .enumerate()
                .filter(|(_, (_, u))| !u.into)
                .flat_map(|(d, (_, u))| (from..to.min(u.starts.len())).map(move |k| (d, k)))
                .collect();
            let points: Vec<Vec3> = asked.iter().map(|(d, k)| Vec3::from(digs[*d].1.starts[*k].at)).collect();
            for ((d, k), class) in asked.into_iter().zip(classes_of(b, &points)) {
                let u = &mut digs[d].1;
                u.into |= class == Some(solidcraft_kernel::PointClass::Inside);
                u.starts[k].air = class == Some(solidcraft_kernel::PointClass::Outside);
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
            digs[d].1.into |= matches!(hit, Ok(Some(hit)) if hit.depth + OFF_THE_WALL < reach);
        }
        for (n, u) in digs.into_iter().filter(|(_, u)| u.into) {
            let text = "Goes {} deeper than this pick's own bottom, into the part: the Bottom typed is for every pick. Clear the Bottom box and each stops at its own.";
            all[n] = Some(Past { deeper: u.deeper, said: Finding { at: u.foot, kind: FindingKind::note(text, &[u.deeper]) } });
        }
    }
    all
}

/// A wall whose foot the typed bottom is under, and where to look for the part there.
struct UnderWall {
    deeper: f64,
    /// A point of its foot, in the operation's frame.
    foot: [f64; 3],
    starts: Vec<UnderFoot>,
    /// Whether the part was met.
    into: bool,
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
    let up = |x: f64| {
        let in_from_corner = (corner - x).max(0.0);
        corner - (corner * corner - in_from_corner * in_from_corner).max(0.0).sqrt()
    };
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
    Some(UnderWall { deeper, foot: [at[0], at[1], foot], starts: starts.collect(), into: false })
}

/// Where each of `points` lies against `b`, read together. One that can't be read fails the call,
/// so each is asked on its own then: `None` for that one.
fn classes_of(b: &ModelBody, points: &[Vec3]) -> Vec<Option<solidcraft_kernel::PointClass>> {
    match b.body.classify_points(points) {
        Ok(all) => all.into_iter().map(Some).collect(),
        Err(_) => points.iter().map(|p| b.body.classify_point(*p).ok()).collect(),
    }
}

/// Whether the round wall `face` about `at` is a hole's (its metal outside it), and whether it
/// goes all the way round.
fn round_wall(frame: &Frame, b: &ModelBody, face: usize, reference: &str, at: Vec2) -> std::result::Result<(bool, bool), String> {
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
    let normal = b
        .body
        .face_normal_at(face, Vec3 { x: on[0], y: on[1], z: on[2] })
        .ok()
        .flatten()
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
    let across = |z: f64| 2.0 * (z - point[2]).max(0.0) * half_angle.det_tan();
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
fn cone_reaches(
    st: &ModelState,
    bodies: &[String],
    frame: &Frame,
    tool: &Tool,
    passes: &solidcraft_doc::manufacture::model::Passes,
    g: &mut Geometry,
) {
    if g.bores.iter().all(|h| h.cone.is_none()) {
        return;
    }
    let part: Vec<_> = bodies.iter().filter_map(|n| st.body(n)).map(|b| b.body.clone()).collect();
    let Ok(part) = solidcraft_cam_part::PartSolid::new(part) else { return };
    let Ok(part) = solidcraft_cam_part::FacetSolid::from_part(part, CONE_FACETS, CLEAR_WITHIN) else { return };
    // What a touching wall may read over its true distance.
    let Some(over_by) = part.over() else { return };
    let over_by = over_by + CLEAR_WITHIN;
    let (r, Some(corner)) = (tool.diameter / 2.0, bore_cone::corner_of(tool)) else { return };
    let flat = (r - corner).max(0.0);
    let turn = 2.0 * std::f64::consts::PI;
    // The cone before and where it stopped, not yet backed off.
    let mut before: Option<(Cone, (f64, f64))> = None;
    for hole in &mut g.bores {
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
                let (ax, ay) = ((turn * f64::from(i) / 16.0).det_cos(), (turn * f64::from(i) / 16.0).det_sin());
                let middle = [hole.at.x + rc * ax, hole.at.y + rc * ay];
                // The corner's middles: straight out, and round the flat of a bull nose.
                let round = if flat > 1e-9 { 8 } else { 1 };
                for k in 0..round {
                    let (kx, ky) = ((turn * f64::from(k) / f64::from(round)).det_cos(), (turn * f64::from(k) / f64::from(round)).det_sin());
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
        let back = |ok: f64, bad: f64| {
            if ok == bad {
                ok
            } else if good > ok {
                (ok + over_by).min(good)
            } else {
                (ok - over_by).max(good)
            }
        };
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
    tool.diameter / 2.0 / half.det_tan()
}

/// The depth below a cycle's top where `tool` still cuts its whole diameter, from the cycle's
/// depth to its tip: a drill's or reamer's point (90° assumed when the tool gives none, which
/// over-states the point of any wider tip), an end mill's corner. `None` for a tool whose hole
/// is not trusted as a pilot (spot and centre drills, countersinks, taps and the rest).
fn full_diameter_depth(tool: &Tool, depth: f64) -> Option<f64> {
    full_diameter_from(tool).map(|short| depth - short).filter(|d| d.is_finite() && *d > 0.0)
}

/// How far (mm) above its tip `tool` first cuts its whole diameter; `None` for the tools
/// [`full_diameter_depth`] does not trust.
fn full_diameter_from(tool: &Tool) -> Option<f64> {
    use solidcraft_doc::manufacture::model::ToolKind;
    match tool.kind {
        ToolKind::Drill | ToolKind::Reamer => Some(drill_point(tool)),
        ToolKind::FlatEndMill | ToolKind::BullNoseEndMill => Some(tool.corner_radius.max(0.0)),
        // A ball is round to its whole radius, whatever corner radius it was saved with.
        ToolKind::BallEndMill => Some(tool.corner_radius.max(tool.diameter / 2.0)),
        _ => None,
    }
}

/// What `tool` is counted on to open: the radius it cuts, and how far (mm) above its tip it first
/// cuts that. A tool with a point or a taper is as wide as its diameter only at some height nobody
/// gives here, so only its middle counts. The rest (a boring bar, a face, slot or thread mill) cut
/// their diameter at the tip.
fn opens(tool: &Tool) -> (f64, f64) {
    use solidcraft_doc::manufacture::model::ToolKind;
    if let Some(from) = full_diameter_from(tool) {
        return (tool.diameter / 2.0, from);
    }
    match tool.kind {
        ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::ChamferMill | ToolKind::TaperedMill | ToolKind::Tap => {
            (0.0, 0.0)
        }
        _ => (tool.diameter / 2.0, 0.0),
    }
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

/// A hole a drilling cycle made, in the frame of the bore that reads it.
struct MadeHole {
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
/// missing): by drilling cycles, and with `bores` by bores too. With `usual` a drill that gives no tip
/// angle has the usual point, not the longest it could have. `None` when a toolpath it needs is not
/// made and `make` is off, or `stop` stopped it.
#[allow(clippy::too_many_arguments)]
fn holes_made(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    (bores, usual): (bool, bool),
    make: bool,
    stop: Option<&AtomicBool>,
) -> Option<Vec<MadeHole>> {
    let program = &s.doc.manufacture;
    let mut made: Vec<MadeHole> = Vec::new();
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
            let made = toolpath_with(s, st, &earlier.id, stop);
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
                MadeHole { at: Vec2::new(end[0], end[1]), diameter, bottom: Some(end[2]), top: None }
            } else {
                let end = frame.point_in(f.point_out(end));
                // Cut from the other side, the hole is open below and ends above.
                let (bottom, top) = if up > 0.0 { (Some(end[2]), None) } else { (None, Some(end[2])) };
                MadeHole { at: Vec2::new(end[0], end[1]), diameter: diameter - 2.0 * PICKED_UP_AGAIN, bottom, top }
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
/// is then said. Down on the drill's point or the floor the tap breaks.
/// `false` as [`bore_starts`]: what was drilled is not known.
#[allow(clippy::too_many_arguments)]
fn tap_stops(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    (strategy, tool): (&Strategy, Option<&Tool>),
    make: bool,
    (g, said): (&mut Geometry, &mut Vec<Finding>),
    stop: Option<&AtomicBool>,
) -> bool {
    let Some((tool, pitch)) = tool.and_then(|t| Some((t, t.thread_pitch.filter(|p| p.is_finite() && *p > 0.0)?))) else { return true };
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
fn bore_starts(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    strategy: &Strategy,
    make: bool,
    g: &mut Geometry,
    stop: Option<&AtomicBool>,
) -> bool {
    let op = &setup.operations[oi];
    let Strategy::Bore { internal, passes, radial_passes, .. } = strategy else { return true };
    let plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    // An open slot runs out past the stock's outline: how far the stock reaches beyond its mouth
    // (the stock's box; for stock given as a body, from the mouth itself).
    if !g.open_slots.is_empty()
        && let Ok((lo, hi)) = solidcraft_cam_toolpath::face::stock_extent(&setup.stock, plane.as_ref())
    {
        use solidcraft_math::prelude::*;
        for slot in &mut g.open_slots {
            let Some(e) = slot.walls.last().map(|s| s.end()) else { continue };
            let far = [lo[0], hi[0]].iter().flat_map(|x| [lo[1], hi[1]].map(|y| (Vec2::new(*x, y) - e).dot(slot.out))).fold(0.0_f64, f64::max);
            slot.beyond = far;
        }
    }
    if !*internal {
        let Ok((lo, hi)) = solidcraft_cam_toolpath::face::stock_extent(&setup.stock, plane.as_ref()) else { return true };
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
    let through = |m: &MadeHole, bottom: f64| m.top.is_none_or(|z| z >= top - 1e-9) && m.bottom.is_none_or(|z| z <= bottom + 1e-9);
    for b in &mut g.bores {
        let bottom = b.down_to(passes);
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
            b.start_bottom = m.bottom;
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
    stop: Option<&AtomicBool>,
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
        let read = Frame::of_operation(&from.wcs, earlier).ok().zip(toolpath_with(s, st, &earlier.id, stop).ok());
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
fn unsaved(editing: Option<&str>, tool: &Tool, kind: &OperationKind) -> Operation {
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
        kind: kind.clone(),
        suppressed: false,
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        edits: Vec::new(),
        feeds_source: Default::default(),
        feeds_filled: Vec::new(),
        imported: None,
        free_feed: None,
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
    // Said in the log: the form only shows no count.
    let unread = |why: &dyn std::fmt::Display| log::warn!("bore passes not counted: {why}");
    let frame = Frame::of_operation(&setup.wcs, &op).inspect_err(|e| unread(e)).ok()?;
    match setup.operations.get_mut(oi) {
        Some(o) => *o = op,
        None => setup.operations.push(op),
    }
    let st = s.world_state().inspect_err(|e| unread(e)).ok()?;
    let (mut g, _, _) = geometry(&st, &setup, &frame, strategy, Some(tool)).inspect_err(|e| unread(e)).ok()?;
    let known = bore_starts(s, &st, &setup, oi, &frame, strategy, false, &mut g, None);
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
    let Strategy::Drill { cycle, chamfer: None, tip_through, break_through, to_stock_bottom, bottom_face, .. } = strategy else { return None };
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
    match setup.operations.get_mut(oi) {
        Some(o) => *o = op,
        None => setup.operations.push(op),
    }
    let st = s.world_state().ok()?;
    let (mut g, _, _) = geometry(&st, &setup, &frame, strategy, Some(tool)).ok()?;
    if !tap_stops(s, &st, &setup, oi, &frame, (strategy, Some(tool)), false, (&mut g, &mut Vec::new()), None) {
        return None;
    }
    if *to_stock_bottom && bottom_face.is_none() {
        let plane = match kind {
            OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
            _ => None,
        };
        let (low, _) = solidcraft_cam_toolpath::face::stock_extent(&setup.stock, plane.as_ref()).ok()?;
        for h in &mut g.holes {
            *h = solidcraft_cam_toolpath::drill::to_stock_bottom(h, low[2]);
        }
    }
    let past = solidcraft_cam_toolpath::drill::extra_depth(*cycle, *tip_through, *break_through, tool).ok()?;
    span(g.holes.iter().map(|h| h.depth + past))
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
fn piece_role(m: &solidcraft_doc::manufacture::model::Move, rapid: bool, a: [f64; 3]) -> ShownRole {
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
            _ => {
                if p.rapid {
                    ShownRole::Rapid
                } else {
                    ShownRole::Cut
                }
            }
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
        findings: e.findings.clone(),
        cut_time: CutTime { feed_s: e.motion.feed_time * times, rapid_s: e.motion.rapid_time(rapid).map(|r| r * times), vises },
        probe_depth: e.toolpath.probe_depth(),
    }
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
    operation: String,
    setup: String,
    /// Hash of the operation (its hand edits left out), its tool and its setup (operations left
    /// out): what the strategy's toolpath depends on.
    key: u64,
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
    paths: Arc<Vec<DisplayPath>>,
    axis: Option<(Vec3, Vec3)>,
    findings: Arc<Vec<ShownFinding>>,
    /// Made for an open form's unsaved values (a draft), not for the saved operation.
    draft: bool,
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

/// `op` with only what its strategy's toolpath is made from: its hand edits left out, and what
/// cuts nothing: what it is called, and where its speeds came from (a preset, the shop's table). A new
/// operation's form makes its toolpath before it has a name ([`adopt_draft`]).
fn what_it_cuts(op: &Operation) -> Operation {
    let mut op = op.clone();
    op.edits.clear();
    op.id.clear();
    op.name.clear();
    op.preset = None;
    op.feeds_source = Default::default();
    op.feeds_filled.clear();
    op
}

/// What an operation's toolpath depends on, besides the bodies' shapes.
pub(crate) fn key_of(s: &Session, op_id: &str) -> Option<(u64, String)> {
    key_in(s, &s.doc.manufacture, op_id, stamps_now(s).as_deref())
}

/// [`key_of`] in the program `mfg` (the design's, or one with an open form's draft in it), with
/// the fixture library's `files` as read ([`Files`]).
fn key_in(s: &Session, mfg: &solidcraft_doc::manufacture::Manufacture, op_id: &str, files: Option<&Stamps>) -> Option<(u64, String)> {
    #[cfg(test)]
    KEYS_WORKED_OUT.with(|n| n.set(n.get() + 1));
    let mut h = DefaultHasher::new();
    let setup = feed_key(s, mfg, op_id, false, files, &mut h)?;
    Some((h.finish(), setup))
}

/// Gives `h` everything [`key_in`]'s key is made of, and answers the operation's setup. `lasting`:
/// for a number that has to be the same in another run of the app, so nothing that is only this
/// run's goes in it.
pub(super) fn feed_key<H: Hasher>(
    s: &Session,
    mfg: &solidcraft_doc::manufacture::Manufacture,
    op_id: &str,
    lasting: bool,
    files: Option<&Stamps>,
    h: &mut H,
) -> Option<String> {
    let (si, oi) = mfg.find_operation(op_id)?;
    let setup = mfg.setups.get(si)?;
    let op = setup.operations.get(oi)?;
    // The tool's library link (and its copy of the master) cuts nothing: linking, sending to the
    // library or relinking leaves the toolpath current; taking the master's settings does not.
    let tool = mfg.tool(&op.tool).map(|t| solidcraft_doc::manufacture::model::Tool { source: None, ..t.clone() });
    let mut bare = setup.clone();
    bare.operations.clear();
    let op = what_it_cuts(op);
    serde_json::to_string(&op).ok()?.hash(h);
    serde_json::to_string(&tool).ok()?.hash(h);
    serde_json::to_string(&bare).ok()?.hash(h);
    // A zero taken from an earlier setup's: that setup's zero as it stands (Verify Vera on #630).
    for named in super::manufacture_zero::setups_named(setup.zero_from.as_deref().unwrap_or_default()) {
        serde_json::to_string(&mfg.setup(named).map(|o| o.wcs.origin)).ok()?.hash(h);
    }
    // 3D finishing, rest roughing and hole work also depend on every operation before them in the setups their
    // stock comes from (those toolpaths make the stock they read or keep out of), and on those setups.
    for k in rest_chain(mfg, si, oi).iter().flatten() {
        let su = mfg.setups.get(*k)?;
        let ops = if *k == si { su.operations.get(..oi)? } else { &su.operations[..] };
        let mut bare = su.clone();
        bare.operations.clear();
        serde_json::to_string(&bare).ok()?.hash(h);
        for o in ops {
            serde_json::to_string(o).ok()?.hash(h);
            serde_json::to_string(&mfg.tool(&o.tool)).ok()?.hash(h);
        }
    }
    // The machine's fastest feed caps an adaptive's feed when not cutting.
    machine_feed(s, setup).map(f64::to_bits).hash(h);
    // What it reads of earlier operations (an inside bore, their drilling cycles): every earlier
    // operation and its tool, and the whole of each setup its stock comes from: more than it
    // reads, never less.
    if reads_earlier(setup, oi) {
        for before in setups_before(mfg, setup) {
            serde_json::to_string(before).ok()?.hash(h);
            for earlier in &before.operations {
                serde_json::to_string(&mfg.tool(&earlier.tool)).ok()?.hash(h);
            }
        }
        for earlier in setup.operations.iter().take(oi) {
            serde_json::to_string(earlier).ok()?.hash(h);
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
    // The heights links clear: the setup's part, fixture bodies and stock, and for stock left by
    // an earlier setup that setup's stock and zero, down its chain (Verify Vera on #365).
    super::manufacture_ceiling::hash_ceiling_inputs(&mfg.setups, setup, h);
    // A tool break check reads the tool of the operation before it.
    if is_break_check(&op) {
        let before = tool_before(mfg, setup, oi);
        before.hash(h);
        serde_json::to_string(&before.and_then(|t| mfg.tool(t))).ok()?.hash(h);
    }
    // The library fixtures it keeps out of: the folder, the library file and the model files as
    // they are now (the setup and the operation's frame are hashed above; the design's fixture
    // bodies are among the bodies read).
    if !setup.workholding.is_empty()
        && let Some(frame) = super::manufacture_fixture_keepout::wcs_to_operation(&op)
    {
        let files = s.cam_fixture_folder.as_deref().map(std::path::Path::new).zip(files);
        // A jaw a probe touches or passes stands where the stock's box puts it, also for stock from
        // an earlier setup or a body, which the setup's own text doesn't tell (Verify Vera).
        let probing = is_probing(&op);
        // So does a height measured from what holds the part.
        let placed = probing || super::manufacture_height_levels::from_fixtures(&op);
        let stock_box = if placed { fixture_stock_box(s, setup) } else { None };
        super::manufacture_fixture_keepout::fixture_keepout_key_from(setup, files, stock_box, &frame).hash(h);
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

/// Whether `op` is a probe operation: it measures and cuts nothing, so there is no cut of it for
/// the stock or the part check to look at.
pub(crate) fn is_probing(op: &Operation) -> bool {
    matches!(&op.kind, OperationKind::ThreeAxis(Strategy::Probe(_)) | OperationKind::Positional { strategy: Strategy::Probe(_), .. })
}

/// Adds `op`, which could not be made, to those a stock is cut without (`skipped`), with why. A
/// probe operation takes nothing off, so the stock lacks nothing by it and it isn't named.
fn leave_out(skipped: &mut Vec<(String, String)>, op: &Operation, why: String) {
    if !is_probing(op) {
        skipped.push((op.name.clone(), why));
    }
}

/// The fastest the setup's machine feeds, mm/min, when the program says which it is.
fn machine_feed(s: &Session, setup: &Setup) -> Option<f64> {
    let id = setup.machine.as_deref()?;
    let machine = s.doc.manufacture.machines.iter().find(|m| m.id == id)?;
    Some(machine.max_feed).filter(|f| f.is_finite() && *f > 0.0)
}

/// `op` with its feed when not cutting no faster than its machine goes, so the toolpath's time is
/// what the machine takes, and the note saying so when a typed one was cut down.
fn within_machine_feed(s: &Session, setup: &Setup, op: &Operation, tool: Option<&Tool>) -> Option<(Operation, Option<Finding>)> {
    if !matches!(
        &op.kind,
        OperationKind::ThreeAxis(Strategy::Adaptive2d { .. }) | OperationKind::Positional { strategy: Strategy::Adaptive2d { .. }, .. }
    ) {
        return None;
    }
    let most = machine_feed(s, setup)?;
    let asked = solidcraft_cam_toolpath::Feeds::of(op, tool?).ok()?.link;
    if asked <= most {
        return None;
    }
    let note = op
        .free_feed
        .map(|typed| Finding { at: [0.0; 3], kind: FindingKind::Note { text: FREE_FEED_CAPPED_NOTE.into(), lengths: vec![typed, most] } });
    Some((Operation { free_feed: Some(most), ..op.clone() }, note))
}

/// Said when a typed feed when not cutting is faster than the setup's machine.
pub(crate) const FREE_FEED_CAPPED_NOTE: &str = "The feed when not cutting is {} a minute, faster than this machine goes: {} a minute is used";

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

/// Whether `op` probes: a probe operation, or any operation whose tool is a probe.
fn is_probe_op(mfg: &solidcraft_doc::manufacture::Manufacture, op: &Operation) -> bool {
    is_probing(op) || mfg.tool(&op.tool).is_some_and(|t| t.kind == solidcraft_doc::manufacture::model::ToolKind::Probe)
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

/// The toolpath of `op_id` as made or kept, before the findings asked afresh at each hand-out. The
/// same one is given until it is made again, so work kept by toolpath is found again. Stops
/// ([`STOPPED`]) once `stop` is set.
pub(super) fn toolpath_as_made(s: &Session, st: &ModelState, op_id: &str, stop: Option<&AtomicBool>) -> std::result::Result<Arc<Toolpath>, String> {
    made_toolpath(s, st, op_id, stop).map(|(t, _, _)| t)
}

/// [`toolpath_as_made`] when there is a current one; none is made.
pub(super) fn kept_toolpath(s: &Session, st: &ModelState, op_id: &str) -> Option<Arc<Toolpath>> {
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

/// The number of `op_id`'s current toolpath ([`Entry::made`]), when it has one.
pub(crate) fn current_made(s: &Session, st: Option<&ModelState>, op_id: &str) -> Option<u64> {
    let files = Files::held(s);
    let mut kept = store();
    kept.iter_mut().filter(|e| e.session == s.uid && e.operation == op_id).find_map(|e| current(s, st, e, &files).then_some(e.made))
}

/// Whether the design has any operation: the view asks for its toolpaths in every frame, and one
/// without any must not have its bodies placed for that (a dragged joint moves them on the GPU).
fn has_toolpaths(s: &Session) -> bool {
    s.doc.manufacture.setups.iter().any(|su| !su.operations.is_empty())
}

/// Every generated toolpath of this session's design that is still current, in program order.
pub fn shown_toolpaths(s: &Session) -> Vec<ShownToolpath> {
    statuses(s).current().to_vec()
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

/// Whether `strategy` comes down over a hole or boss whose own top may still be under material (a
/// counterbore not cut yet): it reads the stock the operations before it left there
/// ([`start_over_stock`]).
fn starts_over_stock(strategy: &Strategy) -> bool {
    matches!(strategy, Strategy::Drill { .. } | Strategy::ThreadMill { .. } | Strategy::Bore { .. })
}

/// For an operation that reads the stock the operations before it leave (`oi` of setup `si`):
/// 3D finishing (Parallel, Flow, Blend, Steep and shallow; their rapids keep out of it, see
/// [`super::manufacture_surface::FinishFrom`]), 3D Adaptive with rest on (it cuts only where that
/// stock is), one that comes down over holes ([`starts_over_stock`]) and a 2D one whose heights raw
/// stock may stand over ([`super::manufacture_over_stock`]), the setups whose
/// operations make that stock, first to run first: its own, and before it each setup whose
/// leftover stock that one starts from. `None` for any other operation.
fn rest_chain(mfg: &solidcraft_doc::manufacture::Manufacture, si: usize, oi: usize) -> Option<Vec<usize>> {
    let op = mfg.setups.get(si)?.operations.get(oi)?;
    let reads = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Parallel3d { .. } | Strategy::Flow3d { .. } | Strategy::Blend3d { .. } | Strategy::SteepShallow3d { .. } => true,
            // Rest roughing first to cut in a setup that starts from its own stock clears that stock
            // as ordinary roughing: the raw stock read as a rest area only adds little circles
            // round its edge skin. One whose stock is a body reads it: a predrilled block or a cored
            // casting has holes in it already (a plain box is roughed as a box, see [`box_body`]).
            Strategy::Adaptive3d { rest, .. } => {
                *rest
                    && (!nothing_cut_before(mfg, si, oi)
                        || matches!(mfg.setups.get(si).map(|su| &su.stock), Some(Stock::FromSetup { .. } | Stock::Body { .. })))
            }
            _ => starts_over_stock(st) || super::manufacture_over_stock::reads_stock(mfg, si, oi),
        },
        OperationKind::MultiAxis(_) => false,
    };
    if !reads {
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

/// A setup of a chain by its place in the program, and the toolpaths made in it with their tools
/// and operations' ids.
type MadeOf<'a> = (usize, Vec<(Arc<Toolpath>, &'a Tool, &'a str)>);

/// One answer of [`stock_before`] kept: everything it was made from, and each setup's stock at
/// its end.
struct KeptStock {
    session: u64,
    /// The setup the stock is before an operation of.
    setup: String,
    /// Each setup of the chain whole, its operations left out, as text.
    setups: Vec<String>,
    /// The stock bodies read, with the shapes they had.
    bodies: Vec<(String, Body)>,
    /// Per setup of the chain, each operation simulated: its id, its tool as text, its toolpath.
    runs: Vec<Vec<(String, String, Arc<Toolpath>)>>,
    skipped: Vec<(String, String)>,
    options: solidcraft_cam_sim::ProcessOptions,
    ends: Arc<solidcraft_cam_sim::ProcessEnds>,
}

impl KeptStock {
    /// How many operations it simulated.
    fn ran(&self) -> usize {
        self.runs.iter().map(Vec::len).sum()
    }

    /// Whether it is the start of a job of `setups`, `shapes` and `runs`, exactly: its setups the
    /// first of them, each whole and the same; its stock bodies the first of them, the same
    /// shapes; every operation it simulated the same (id, tool, toolpath), all of each setup's
    /// but its last one's, where it may have stopped earlier. Then the stock it ends with is the
    /// stock a run of the whole job has at that point (`cam_sim::run_from`).
    fn starts(&self, setups: &[String], shapes: &[(String, Body)], runs: &[Vec<(String, String, Arc<Toolpath>)>]) -> bool {
        let same = |was: &[(String, String, Arc<Toolpath>)], is: &[(String, String, Arc<Toolpath>)]| {
            was.iter().zip(is).all(|((a, ta, pa), (b, tb, pb))| a == b && ta == tb && same_toolpath(pa, pb))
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

/// How many stocks are kept for each open design (each is one in-process stock for every setup
/// of its chain).
const MAX_KEPT_STOCKS: usize = 2;

/// The in-process stocks finishing last read, newest last: an operation generated again with
/// nothing before it changed reads the same stock without the earlier operations being
/// simulated again. In memory only, never in the design.
static STOCKS: Mutex<Vec<KeptStock>> = Mutex::new(Vec::new());

fn stocks() -> std::sync::MutexGuard<'static, Vec<KeptStock>> {
    STOCKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether two toolpaths are the same: the very same one, or equal move for move.
fn same_toolpath(a: &Arc<Toolpath>, b: &Arc<Toolpath>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

/// The conservative in-process stock after the operations before `oi` of setup `si` (those of
/// the setups in `chain` before it whole), made from their toolpaths (made or taken through
/// [`toolpath_with`]), the operations left out because they could not be made (name, why), and
/// the most stock any of those operations leaves on the part (mm, radial or axial).
///
/// The stock is kept ([`STOCKS`]) and handed out again only while everything it was made from is
/// the same: the chain's setups whole (their operations aside), the stock bodies' shapes, every
/// operation simulated with its tool and its toolpath move for move, those left out, and the
/// simulation's options. Failing that, a kept stock that is exactly the start of this job
/// ([`KeptStock::starts`], same options) is gone on from, so only the operations after it are
/// simulated. Anything else simulates again from the start.
#[allow(clippy::type_complexity)]
fn stock_before(
    s: &Session,
    st: &ModelState,
    chain: &[usize],
    si: usize,
    oi: usize,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Arc<solidcraft_cam_sim::ProcessEnds>, Vec<(String, String)>, f64), String> {
    let asked = s.doc.manufacture.setups.get(si).ok_or("the setup is not in the program")?.id.clone();
    let (made, skipped, leftover) = runs_before(s, st, chain, si, oi, stop)?;
    stock_of(s, st, chain, &asked, &made, &skipped, stop).map(|ends| (ends, skipped, leftover))
}

/// The toolpaths [`stock_before`] simulates, each made now when it has none, the operations left
/// out because they could not be made (name, why), and the most stock any of them leaves. Errs
/// only when `stop` stopped it.
#[allow(clippy::type_complexity)]
fn runs_before<'a>(
    s: &'a Session,
    st: &ModelState,
    chain: &[usize],
    si: usize,
    oi: usize,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Vec<MadeOf<'a>>, Vec<(String, String)>, f64), String> {
    let mfg = &s.doc.manufacture;
    let mut skipped = Vec::new();
    let mut leftover: f64 = 0.0;
    let mut made: Vec<MadeOf<'a>> = Vec::new();
    for &k in chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let ops = if k == si { su.operations.get(..oi).unwrap_or_default() } else { &su.operations[..] };
        let mut runs = Vec::new();
        for o in ops.iter().filter(|o| !o.suppressed) {
            // One that can't be made counts as cutting nothing: the stock is then more than is
            // there, still a superset, so the finishing's rapids stay safe, and it is said.
            let Some(tool) = mfg.tool(&o.tool) else {
                leave_out(&mut skipped, o, format!("its tool {:?} is not in the program", o.tool));
                continue;
            };
            match toolpath_with(s, st, &o.id, stop) {
                Ok((t, _, _)) => match t.findings.iter().find_map(|f| match &f.kind {
                    FindingKind::NotMade { why, .. } => Some(why.clone()),
                    _ => None,
                }) {
                    Some(why) => leave_out(&mut skipped, o, why),
                    None => {
                        if let Some(p) = super::manufacture_heights::passes_of(&o.kind) {
                            leftover = leftover.max(p.radial_stock_to_leave).max(p.axial_stock_to_leave);
                        }
                        runs.push((t, tool, o.id.as_str()));
                    }
                },
                Err(_) if stopped(stop) => return Err(STOPPED.into()),
                Err(e) => leave_out(&mut skipped, o, e),
            }
        }
        made.push((k, runs));
    }
    Ok((made, skipped, leftover))
}

/// [`stock_before`] operation `oi` of `setup`, for a toolpath that is made again whenever an
/// operation before it changes ([`reads_earlier`]).
#[allow(clippy::type_complexity)]
pub(super) fn stock_before_operation(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Arc<solidcraft_cam_sim::ProcessEnds>, Vec<(String, String)>), String> {
    let mfg = &s.doc.manufacture;
    let si = mfg.setups.iter().position(|x| x.id == setup.id).ok_or("the setup is not in the program")?;
    stock_before(s, st, &stock_chain(mfg, si), si, oi, stop).map(|(ends, skipped, _)| (ends, skipped))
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
    stop: Option<&AtomicBool>,
) -> std::result::Result<(solidcraft_cam_sim::ProcessEnds, f64), String> {
    use solidcraft_cam_sim::{OperationRun, ProcessOptions, SetupRun};
    let mfg = &s.doc.manufacture;
    let si = mfg.setups.iter().position(|x| x.id == setup.id).ok_or("the setup is not in the program")?;
    let chain = stock_chain(mfg, si);
    let (made, _, _) = runs_before(s, st, &chain, si, oi, stop)?;
    let mut first = chain.first().and_then(|k| mfg.setups.get(*k)).ok_or("the setup is not in the program")?.clone();
    let into = Frame::new(first.wcs.origin, first.wcs.x_axis, first.wcs.z_axis)?;
    let mut cell = cell;
    let (min, max) = loop {
        let (min, max) = box_of(corners(cell).into_iter().map(|c| into.point_in(c)));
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
fn box_of(points: impl IntoIterator<Item = [f64; 3]>) -> ([f64; 3], [f64; 3]) {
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
        let (low, high) = box_of(block.iter().map(|c| {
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
            MoveKind::Rapid | MoveKind::Linear => Some(box_of([from, m.to])),
            MoveKind::Arc { center, .. } => {
                let far = |p: [f64; 3]| (p[0] - center[0]).det_hypot(p[1] - center[1]).det_hypot(p[2] - center[2]);
                let r = far(from).max(far(m.to));
                Some(box_of([from, m.to, center.map(|c| c - r), center.map(|c| c + r)]))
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

/// The conservative stock at the end of what is `made` of `chain`'s setups, up to setup `asked`,
/// taken from the kept ones or gone on from one of them ([`STOCKS`]).
fn stock_of(
    s: &Session,
    st: &ModelState,
    chain: &[usize],
    asked: &str,
    made: &[MadeOf<'_>],
    skipped: &[(String, String)],
    stop: Option<&AtomicBool>,
) -> std::result::Result<Arc<solidcraft_cam_sim::ProcessEnds>, String> {
    use solidcraft_cam_sim::{OperationRun, ProcessOptions, SetupRun, StockModel};
    let mfg = &s.doc.manufacture;
    let mut solids = Vec::new();
    let mut shapes = Vec::new();
    for &k in chain {
        if let Some(su) = mfg.setups.get(k) {
            solids.extend(super::manufacture_stock_check::stock_solid(st, &su.stock)?);
            shapes.extend(super::manufacture_stock_check::stock_shapes(st, &su.stock));
        }
    }
    let options = ProcessOptions { model: StockModel::Conservative, ..ProcessOptions::default() };
    // What this stock is made from, whole, for keeping it. A part of it that cannot be written
    // out keeps nothing.
    let from = (|| {
        let mut setups = Vec::new();
        let mut runs = Vec::new();
        for (k, ops) in made {
            let mut bare = mfg.setups.get(*k)?.clone();
            bare.operations.clear();
            setups.push(serde_json::to_string(&bare).ok()?);
            runs.push(
                ops.iter()
                    .map(|(t, tool, id)| Some(((*id).to_string(), serde_json::to_string(tool).ok()?, t.clone())))
                    .collect::<Option<Vec<_>>>()?,
            );
        }
        Some((setups, runs))
    })();
    if let Some((setups, runs)) = &from {
        let mut kept = stocks();
        let found = kept.iter().position(|e| {
            e.session == s.uid
                && e.setup == asked
                && e.options == options
                && e.skipped == skipped
                && &e.setups == setups
                && e.bodies.len() == shapes.len()
                && e.bodies.iter().zip(&shapes).all(|((a, was), (b, is))| a == b && same_part(is, was))
                && e.runs.len() == runs.len()
                && e.runs.iter().zip(runs).all(|(was, is)| {
                    was.len() == is.len() && was.iter().zip(is).all(|((a, ta, pa), (b, tb, pb))| a == b && ta == tb && same_toolpath(pa, pb))
                })
        });
        if let Some(i) = found {
            // The newest last.
            let e = kept.remove(i);
            let ends = e.ends.clone();
            kept.push(e);
            return Ok(ends);
        }
    }
    // The kept stock that is the longest exact start of this job, to go on from.
    let prior = from.as_ref().and_then(|(setups, runs)| {
        stocks()
            .iter()
            .filter(|e| e.session == s.uid && e.options == options && e.starts(setups, &shapes, runs))
            .max_by_key(|e| e.ran())
            .map(|e| e.ends.clone())
    });
    let bodies: Vec<(&str, &(dyn solidcraft_cam_sim::Obstacle + Sync))> =
        solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn solidcraft_cam_sim::Obstacle + Sync))).collect();
    let setups: Vec<SetupRun<'_>> = made
        .iter()
        .filter_map(|(k, runs)| {
            let setup = mfg.setups.get(*k)?;
            Some(SetupRun { setup, operations: runs.iter().map(|(t, tool, _)| OperationRun { toolpath: t, tool }).collect() })
        })
        .collect();
    let cancel = || stopped(stop);
    let stock = match prior.map(|p| solidcraft_cam_sim::run_from(&p, &setups, &bodies, &options, &cancel)) {
        Some(Ok(ends)) => Ok(ends),
        // Not a start of this job after all (the simulation checks ids and order itself), or it
        // could not go on: from the start.
        _ if stopped(stop) => return Err(STOPPED.into()),
        _ => solidcraft_cam_sim::run_ends(&setups, &bodies, &options, &cancel),
    };
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let stock = stock.map_err(|e| e.to_string())?;
    // A run that did not finish, or did not reach the setup, is never kept.
    if stock.after_setup(asked).is_none() {
        return Err("the simulation did not reach this setup".into());
    }
    let stock = Arc::new(stock);
    if stock.complete
        && let Some((setups, runs)) = from
    {
        let mut kept = stocks();
        let mine = kept.iter().filter(|e| e.session == s.uid).count();
        if mine >= MAX_KEPT_STOCKS
            && let Some(oldest) = kept.iter().position(|e| e.session == s.uid)
        {
            kept.remove(oldest);
        }
        kept.push(KeptStock {
            session: s.uid,
            setup: asked.to_string(),
            setups,
            bodies: shapes,
            runs,
            skipped: skipped.to_vec(),
            options,
            ends: stock.clone(),
        });
    }
    Ok(stock)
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
    stop: Option<&AtomicBool>,
) -> std::result::Result<Option<Option<(f64, f64)>>, String> {
    let mfg = &s.doc.manufacture;
    let setup = mfg.setups.get(si).ok_or("the setup is not in the program")?;
    let chain = stock_chain(mfg, si);
    let mut skipped = Vec::new();
    let mut made: Vec<MadeOf<'_>> = Vec::new();
    for &k in &chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let ops = if k == si { su.operations.get(..oi).unwrap_or_default() } else { &su.operations[..] };
        let mut runs = Vec::new();
        for o in ops.iter().filter(|o| !o.suppressed && !matches!(&o.kind, OperationKind::ThreeAxis(Strategy::ManualNc(_)))) {
            let Some(tool) = mfg.tool(&o.tool) else {
                leave_out(&mut skipped, o, format!("its tool {:?} is not in the program", o.tool));
                continue;
            };
            let Some(t) = current_toolpath_in(s, st, &o.id) else { return Ok(None) };
            match t.findings.iter().find_map(|f| if let FindingKind::NotMade { why, .. } = &f.kind { Some(why.clone()) } else { None }) {
                Some(why) => leave_out(&mut skipped, o, why),
                None => runs.push((t, tool, o.id.as_str())),
            }
        }
        made.push((k, runs));
    }
    let ends = stock_of(s, st, &chain, &setup.id, &made, &skipped, stop)?;
    let stock = ends.after_setup(&setup.id).ok_or("the simulation did not reach this setup")?;
    let left = super::manufacture_surface::StockLeft::new(stock, setup, work_plane)?;
    Ok(Some(
        solidcraft_cam_toolpath::remaining::Remaining::top(&left).map(|top| (top, solidcraft_cam_toolpath::remaining::Remaining::floor_skin(&left))),
    ))
}

/// The toolpath of operation `op_id`, made now or taken from the session's toolpaths when nothing
/// it depends on changed (`true`). An error says why it could not be made, in the person's words.
pub(crate) fn toolpath_of(s: &Session, st: &ModelState, op_id: &str) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    toolpath_with(s, st, op_id, None)
}

/// A generate's error when its stop was set: the operation is simply not made yet (never kept,
/// never a finding).
pub(super) const STOPPED: &str = "stopped";

pub(super) fn stopped(stop: Option<&AtomicBool>) -> bool {
    stop.is_some_and(|f| f.load(Ordering::Relaxed))
}

/// How often the kernel is told of a stop ([`kernel_hears`]).
#[cfg(not(target_arch = "wasm32"))]
const KERNEL_LOOK: std::time::Duration = std::time::Duration::from_millis(50);

/// `f` with the kernel stopping on `stop` too: one offset or boolean over a whole plate can run
/// for many seconds and looks only at the kernel's own stop. What the kernel answers once
/// stopped may be cut short, so the caller asks [`stopped`] afterwards and keeps nothing (the
/// flag is always set before the kernel hears).
#[cfg(not(target_arch = "wasm32"))]
fn kernel_hears<R>(stop: Option<&AtomicBool>, f: impl FnOnce() -> R) -> R {
    let Some(flag) = stop else { return f() };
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
                if flag.load(Ordering::Relaxed) {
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
fn kernel_hears<R>(_: Option<&AtomicBool>, f: impl FnOnce() -> R) -> R {
    f()
}

/// [`toolpath_of`], stopping ([`STOPPED`]) once `stop` is set.
pub(super) fn toolpath_with(
    s: &Session,
    st: &ModelState,
    op_id: &str,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    let (toolpath, stats, reused) = made_toolpath(s, st, op_id, stop)?;
    let toolpath = with_original_finding(s, op_id, with_angle_order_finding(s, op_id, with_zero_finding(s, op_id, toolpath)));
    Ok((super::manufacture_import_compare::with_stock_check(s, st, op_id, toolpath, stop)?, stats, reused))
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
const WAITS_TILTED_NOTE: &str = "Off until you switch it on: a tilted toolpath can't be compared with its original yet, which cuts meanwhile. Look at both, then switch this one on";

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
/// next Generate doesn't wait for a worker that is minutes from hearing its stop (George,
/// 2026-12-24). Whatever that worker makes after its stop is never kept.
pub fn let_go_of(stops: &[AtomicBool]) {
    let theirs: Vec<usize> = stops.iter().map(address).collect();
    let (list, woken) = &MAKING;
    let mut making = list.lock().unwrap_or_else(|p| p.into_inner());
    making.retain(|m| m.stop.is_none_or(|s| !theirs.contains(&s)));
    woken.notify_all();
}

/// [`toolpath_of`] before the setup's zero is looked at. Every operation gives a toolpath
/// (George, 2026-12-08: "the programmer takes all responsibility"): one the strategy can't make
/// is an empty toolpath carrying a [`FindingKind::NotMade`] that says why, kept like any
/// other until what it depends on changes. Only an operation that isn't in the program, or a
/// stop, is an error.
fn made_toolpath(
    s: &Session,
    st: &ModelState,
    op_id: &str,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    // One thread makes an operation's toolpath at a time: another asking for it meanwhile (the
    // in-process stock view and Generate both start on opening a file, Bill 2026-12-19: every
    // toolpath of a big setup was made twice at once) waits and takes the toolpath it keeps.
    let _making = loop {
        if let Some((t, stats)) = cached(s, st, op_id) {
            return Ok((t, stats, true));
        }
        if stopped(stop) {
            return Err(STOPPED.into());
        }
        let key = key_kept(s, op_id, &Files::now(s)).map(|(key, _)| key);
        if let Some(making) = Making::start(s.uid, op_id, key, stop) {
            break making;
        }
    };
    kernel_hears(stop, || make_and_keep(s, st, op_id, stop))
}

/// Keeps the toolpath the job file has for `op_id`, if it still holds; makes nothing.
pub(super) fn take_saved(s: &Session, st: &ModelState, op_id: &str) {
    if super::manufacture_saved_toolpaths::saved(s, st, op_id).is_some() {
        // Made from the file's: nothing it reads has to be made first.
        let _ = made_toolpath(s, st, op_id, None);
    } else {
        status::file_one_changed(s, op_id);
    }
}

/// [`made_toolpath`] once this thread is the one making it: made, and kept unless `stop` was set before it
/// was done.
fn make_and_keep(
    s: &Session,
    st: &ModelState,
    op_id: &str,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Arc<Toolpath>, ToolpathStats, bool), String> {
    // The fixture files as read before any fixture's shape is: one changed while the toolpath is
    // made leaves it out of date, never current round the old shape (Verify Vera).
    let files = stamps_now(s);
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id).ok_or_else(|| format!("no operation {op_id:?}"))?;
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    // Heights given as references are worked out again now; one that can't be keeps its last
    // absolute height and becomes a finding.
    let (resolved, unresolved) = {
        let fixtures = |from: &_| super::manufacture_height_levels::fixture_level(s, st, setup, op, from, &|| stopped(stop));
        super::manufacture_heights::resolved_operation(st, &super::manufacture_heights::measurable(s, setup), op, &fixtures)
    };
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
        (_, Ok(frame)) => strategy_toolpath(s, st, setup, op, tool, frame, stop),
        (_, Err(why)) => Err(why.clone()),
    };
    // A stop is never kept, nor turned into a finding.
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let (raw, mut used, bodies_read) = match made {
        Ok(made) => made,
        Err(why) => (Arc::new(not_generated(op, why)), Vec::new(), None),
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
    import_findings(setup, op, tool, super::manufacture_import_compare::original_tool(mfg, setup, op), &mut toolpath);
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let paths = Arc::new(display_paths(&wcs, &toolpath));
    let axis = tool_axis(&wcs, &toolpath);
    let findings = Arc::new(placed_findings(&wcs, &toolpath));
    let stats = stats_of(&toolpath);
    let motion = solidcraft_cam_sheet::motion::of_toolpath(&toolpath);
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
    if let (Some((key, setup_id)), Some(edits)) = (key_in(s, &s.doc.manufacture, op_id, files.as_deref()), edits_of(s, op_id)) {
        let (setups, operations) = read_for(mfg, si, oi);
        let picks = Picks::named(st, &setups, &operations, bodies.iter().map(|(name, _)| name.as_str()));
        let mut kept = store();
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
        kept.push(Entry {
            session: s.uid,
            made: MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            operation: op_id.to_string(),
            setup: setup_id,
            key,
            edits,
            raw,
            bodies,
            picks,
            checked: Some(Checked::now(s, files)),
            toolpath: toolpath.clone(),
            stats: stats.clone(),
            motion,
            paths,
            axis,
            findings,
            draft,
        });
    }
    Ok((toolpath, stats, false))
}

/// What a strategy makes of `op` before the hand edits: the toolpath, the bodies it read, and
/// (when kept from before) those bodies' shapes. An error says why nothing could be made.
#[allow(clippy::type_complexity)]
fn strategy_toolpath(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: Option<&Tool>,
    frame: &Frame,
    stop: Option<&AtomicBool>,
) -> std::result::Result<(Arc<Toolpath>, Vec<String>, Option<Vec<(String, Body)>>), String> {
    // An adaptive level's separate pockets (2D adaptive, and each level of 3D adaptive) are
    // planned on the kernel's threads at once. Told once; later calls do nothing.
    solidcraft_cam_toolpath::adaptive::use_spreader(pieces_at_once);
    let op_id = op.id.as_str();
    // Only a Manual NC entry comes without its tool (`made_toolpath`).
    let need_tool = || tool.ok_or_else(|| format!("its tool {:?} is not in the program", op.tool));
    // An imported toolpath is read from the design, never made: its findings are red warnings
    // (not checked, model changed, moves missing, holder unproved) that post with it.
    if let Some(tool) = tool
        && let Some(t) = solidcraft_doc::manufacture_locked::toolpath(&s.doc.plugin_data, setup, op, tool, None)
    {
        return Ok((Arc::new(t), Vec::new(), None));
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
            .map(|e| (e.raw.clone(), e.bodies.clone()))
    };
    match kept_raw {
        Some((raw, bodies)) => Ok((raw, Vec::new(), Some(bodies))),
        None => {
            // Kept in the job file, made from the very same: taken as it is.
            if let Some((raw, bodies)) = super::manufacture_saved_toolpaths::saved(s, st, op_id) {
                return Ok((Arc::new(raw), Vec::new(), Some(bodies)));
            }
            if let Some(tool) = tool
                && let Some(made) = surface_toolpath(s, st, setup, op, tool, stop)?
            {
                return Ok(made);
            }
            let capped = within_machine_feed(s, setup, op, tool);
            let op = capped.as_ref().map_or(op, |(o, _)| o);
            // A pick that can't be read is left out and named; the rest is cut.
            let (mut geometry, mut used, mut left) = geometry(st, setup, frame, strategy, tool)?;
            // What a probe found on its picks and round it.
            let mut probed = Vec::new();
            let work_plane = match &op.kind {
                OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
                _ => None,
            };
            if let Some(oi) = setup.operations.iter().position(|o| o.id == op.id) {
                bore_starts(s, st, setup, oi, frame, strategy, true, &mut geometry, stop);
                let mut picks = Vec::new();
                tap_stops(s, st, setup, oi, frame, (strategy, tool), true, (&mut geometry, &mut picks), stop);
                left.extend(picks);
                if stopped(stop) {
                    return Err(STOPPED.into());
                }
                if let (Strategy::Bore { passes, .. }, Ok(tool)) = (strategy, need_tool()) {
                    cone_reaches(st, &setup.part_bodies, frame, tool, passes, &mut geometry);
                }
                if let Strategy::Probe(p) = strategy {
                    probed =
                        super::manufacture_probe_picks::read(s, st, setup, (oi, work_plane), frame, p, need_tool()?, &mut geometry, &mut used, stop)?;
                }
                // The bodies the earlier toolpaths it reads were made from: one of them changing
                // changes what is there before it (Verify Vera on #694).
                if reads_earlier(setup, oi) {
                    for from in setups_before(&s.doc.manufacture, setup).into_iter().chain([setup]) {
                        used.extend(from.part_bodies.iter().chain(&from.fixture_bodies).cloned());
                        used.extend(from.stock.bodies());
                    }
                }
            }
            let (others, mut not_kept) = other_parts(st, setup, frame, strategy, &used);
            // One red line a body: the picks' own reading may have named it already.
            let body = |f: &Finding| if let FindingKind::PartNotKept { body, .. } = &f.kind { Some(body.clone()) } else { None };
            not_kept.retain(|f| !left.iter().any(|p| body(p).is_some() && body(p) == body(f)));
            used.extend(others.iter().map(|o| o.name.clone()));
            geometry.other_parts = others;
            // A named thread gives the sizes the operation leaves blank.
            let (named, named_notes) = super::manufacture_thread_name::sized(op);
            let op: &Operation = &named;
            // Over the material really there: after `bore_starts`, which reads the holes' own tops.
            let over_holes = starts_over_stock(strategy);
            let lifts = super::manufacture_over_stock::links(strategy).is_some();
            let before = if over_holes || lifts { Some(holes_over_stock(s, st, op, stop)?) } else { None };
            let lifted = match (&before, tool) {
                (Some(before), Some(tool)) if over_holes => start_over_stock(s, before, setup, op, tool, &mut geometry),
                _ => None,
            };
            let op = lifted.as_ref().map_or(op, |l| &l.op);
            // Stock given as a body or as an earlier setup's in-process stock: these read their
            // heights and the area to face from the box around it (go-through rule). The others
            // need no size of it, and clearing from outside treats such stock as of no known size.
            let boxed = match strategy {
                Strategy::Face { .. } | Strategy::Drill { .. } | Strategy::ThreadMill { .. } | Strategy::Chamfer2d { .. } => {
                    super::manufacture::stock_as_box(s, setup).map(|b| (Setup { stock: b.stock, ..setup.clone() }, b.note, b.part_box))
                }
                _ => None,
            };
            let cut_setup = boxed.as_ref().map_or(setup, |(su, _, _)| su);
            let mut raw = match strategy {
                // Engraving has its own crate: the text's font and the control's engraving cycle.
                Strategy::Engrave(_) => solidcraft_cam_engrave::toolpath(op).map_err(|e| e.to_string())?,
                // A stop, dwell, comment or typed lines: nothing cut (plan "Manual NC").
                // A tool break check takes the tool of the operation before it (plan "Manual NC
                // finish").
                Strategy::ManualNc(_) => {
                    let mut tp = solidcraft_doc::manufacture::model::ManualNc::toolpath(op)?;
                    let before = setup.operations.iter().position(|o| o.id == op.id).and_then(|oi| tool_before(&s.doc.manufacture, setup, oi));
                    solidcraft_doc::manufacture::model::ManualNc::with_tool_before(&mut tp, before);
                    break_check_tool_known(&s.doc.manufacture, &mut tp);
                    tp
                }
                // Contract only so far (plan "Dovetail pre-op OP 40"): nothing cut yet, said so.
                Strategy::DovetailFlanks { .. } => not_generated(op, "dovetail flanks are not made yet".into()),
                // So has scribing: imported curves followed on the part's exact faces.
                // It never refuses: what it can't scribe is named in its findings.
                Strategy::Scribe { .. } => {
                    let stop = stop.map_or(solidcraft_cam_surface::Stop::NEVER, solidcraft_cam_surface::Stop::on);
                    match super::manufacture_scribe::toolpath(s, st, setup, op, need_tool()?, frame, stop) {
                        Some((toolpath, read)) => {
                            used.extend(read);
                            toolpath
                        }
                        None => super::manufacture_scribe::nothing_scribed(op, "this scribe toolpath does not have a fixed tool axis"),
                    }
                }
                // The 2.5D strategies keep the tool clear of the setup's fixtures, by the
                // operation's avoid distances; a fixture it ignores is a note instead.
                _ => {
                    let fixtures = fixtures_of(s, st, setup, op, stop);
                    let stop = stop.map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
                    match fixtures {
                        Some((fixtures, notes, bodies)) => {
                            used.extend(bodies);
                            let mut t = solidcraft_cam_toolpath::generate_with(
                                &Solidcore,
                                cut_setup,
                                op,
                                need_tool()?,
                                &geometry,
                                None,
                                Some(&fixtures),
                                stop,
                            )
                            .map_err(|e| e.to_string())?;
                            t.findings.extend(notes);
                            t
                        }
                        None => solidcraft_cam_toolpath::generate_until(&Solidcore, cut_setup, op, need_tool()?, &geometry, stop)
                            .map_err(|e| e.to_string())?,
                    }
                }
            };
            match boxed {
                // The part's top standing in for the stock's: red.
                Some((_, why, true)) => {
                    raw.findings.push(Finding { at: [0.0; 3], kind: FindingKind::HeightUnresolved { height: "stock top".into(), why } })
                }
                // Only facing cuts by the box; the others only go over it.
                Some((_, note, false)) if matches!(strategy, Strategy::Face { .. }) => {
                    raw.findings.push(Finding { at: [0.0; 3], kind: FindingKind::note(&note, &[]) });
                }
                _ => {}
            }
            if let Some(tool) = tool {
                raw.findings.extend(floors_not_cut(st, setup, frame, strategy, tool, &raw));
            }
            raw.findings.extend(left);
            raw.findings.extend(probed);
            if let (Strategy::Probe(p), Some(tool)) = (strategy, tool)
                && let Some(oi) = setup.operations.iter().position(|o| o.id == op.id)
            {
                raw.findings.extend(under_short_walls(s, st, setup, oi, work_plane, p, tool, &geometry.probe_targets, &raw.moves, stop)?);
            }
            // Before the ways down are fed: a lifted move down starts from the new height.
            let heights_said = match (&before, tool) {
                (Some(before), Some(tool)) => {
                    let said = clear_the_stock(s, before, setup, op, tool, &geometry, &mut raw);
                    let any = !said.is_empty();
                    raw.findings.extend(said);
                    any
                }
                _ => false,
            };
            if let (Some(l), Some(tool)) = (&lifted, tool) {
                raw.findings.extend(l.notes.iter().cloned());
                if !matches!(strategy, Strategy::Drill { .. })
                    && let Ok(feeds) = solidcraft_cam_toolpath::Feeds::of(op, tool)
                {
                    let radius = 0.5 * tool.diameter.max(0.0);
                    let clearance = super::manufacture_surface::PLUNGE_FROM;
                    solidcraft_cam_toolpath::finish_feed::feed_down(&mut raw.moves, l.over.tops(), radius, l.over.inside(), clearance, feeds.plunge);
                    let mut closed = holes_not_open(strategy, &l.over, &raw.moves, tool, &geometry.threads);
                    if let Some(oi) = setup.operations.iter().position(|o| o.id == op.id) {
                        still_closed(s, st, setup, oi, frame, radius, stop, &mut closed);
                    }
                    if stopped(stop) {
                        return Err(STOPPED.into());
                    }
                    raw.findings.extend(closed.into_iter().map(|h| Finding { at: h.at, kind: FindingKind::HoleNotOpen { stands: h.stands } }));
                    raw.findings.extend(fed_through_stock(strategy, &l.over, &raw.moves, radius));
                }
            }
            if let Some(before) = before {
                let at = raw.moves.first().map_or([0.0; 3], |m| m.to);
                // One that only checks its heights over the stock rests on nothing, and more stock
                // lifts it more: an operation before that could not be read is named only when it did.
                let skipped = if over_holes || heights_said { before.skipped } else { Vec::new() };
                raw.findings.extend(cut_nothing(skipped, at));
                used.extend(before.used);
                used.sort();
                used.dedup();
            }
            raw.findings.extend(capped.as_ref().and_then(|(_, note)| note.clone()));
            raw.findings.extend(not_kept);
            raw.findings.extend(named_notes);
            Ok((Arc::new(raw), used, None))
        }
    }
}

/// Lifts a 2D operation's moves between cuts over the stock standing where it runs
/// ([`super::manufacture_over_stock`]): what the operations before it left (`before`), or, when
/// that can't be read here, the raw stock everywhere. What it has to say of it, if anything.
fn clear_the_stock(s: &Session, before: &HolesOver, setup: &Setup, op: &Operation, tool: &Tool, g: &Geometry, raw: &mut Toolpath) -> Vec<Finding> {
    use super::manufacture_over_stock::{Standing, deep_first_cut, lift, links};
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let (Some(links), Ok(feeds), Ok(raw_top)) =
        (strategy_of(op).and_then(links), solidcraft_cam_toolpath::Feeds::of(op, tool), raw_stock_top(s, setup, work_plane.as_ref()))
    else {
        return Vec::new();
    };
    let radius = 0.5 * tool.diameter.max(0.0);
    let first = raw.moves.first().map_or([0.0; 3], |m| m.to);
    let left = before
        .ends
        .as_ref()
        .ok()
        .and_then(|ends| super::manufacture_surface::StockLeft::new(ends.after_setup(&setup.id)?, setup, work_plane).ok())
        .map(Over::Left)
        .filter(|l| l.tops().top_near(first[0], first[1], radius).is_some());
    let cut_before = matches!(setup.stock, Stock::FromSetup { .. }) || setup.operations.first().is_some_and(|o| o.id != op.id);
    let blind = cut_before && left.is_none();
    let over = left.unwrap_or(Over::Raw(solidcraft_cam_toolpath::finish_feed::RawTop(raw_top)));
    let edge = match &over {
        Over::Left(l) => 3.0 * l.wall_skin(),
        _ => 0.0,
    };
    let over = Standing { tops: over.tops(), skin: over.floor_skin(), edge, raw_top, radius, blind };
    let floor = g.threads.iter().map(|t| t.top).reduce(f64::min).map_or(links.floor, |t| links.floor.max(t));
    let deep = super::manufacture_heights::passes_of(&op.kind).and_then(|p| deep_first_cut(p, &raw.moves, &over));
    let lifted = lift(&mut raw.moves, &over, floor, feeds.plunge);
    deep.into_iter().chain(lifted).collect()
}

/// Notes at `at` for the operations before one that could not be made (name, why): the stock it
/// reads counts them as cutting nothing.
fn cut_nothing(skipped: Vec<(String, String)>, at: [f64; 3]) -> impl Iterator<Item = Finding> {
    skipped.into_iter().map(move |(name, why)| Finding {
        at,
        kind: FindingKind::note(format!("The stock left before it was read as if {name} cut nothing: it could not be made ({why})"), &[]),
    })
}

/// The bodies the setups of `chain` cut and start from: a toolpath that reads the stock they leave
/// depends on them too.
fn chain_bodies(mfg: &solidcraft_doc::manufacture::Manufacture, chain: &[usize]) -> Vec<String> {
    let mut used = Vec::new();
    for su in chain.iter().filter_map(|k| mfg.setups.get(*k)) {
        used.extend(su.part_bodies.iter().cloned());
        used.extend(su.stock.bodies());
        // And on the bodies the toolpaths in them are made from in place of, or besides, the part.
        used.extend(su.operations.iter().filter_map(|o| o.model.as_ref()).flat_map(|m| m.bodies.iter().cloned()));
    }
    used
}

/// The stock the operations before one that works on holes leave ([`stock_before`]).
struct HolesOver {
    /// The conservative stock at the end of the operation before it, or why it can't be read.
    ends: std::result::Result<Arc<solidcraft_cam_sim::ProcessEnds>, String>,
    /// The operations before it that could not be made (name, why).
    skipped: Vec<(String, String)>,
    /// The bodies that stock was made from.
    used: Vec<String>,
}

/// The stock `op` starts from, where it comes down over holes. One whose stock can't be
/// made still goes ahead (from the raw stock's top, said in a note); an error only when stopped.
fn holes_over_stock(s: &Session, st: &ModelState, op: &Operation, stop: Option<&AtomicBool>) -> std::result::Result<HolesOver, String> {
    let mfg = &s.doc.manufacture;
    let Some((si, oi, chain)) = mfg.find_operation(&op.id).and_then(|(si, oi)| Some((si, oi, rest_chain(mfg, si, oi)?))) else {
        return Ok(HolesOver { ends: Err("the operation is not in the program".into()), skipped: Vec::new(), used: Vec::new() });
    };
    let made = stock_before(s, st, &chain, si, oi, stop);
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let used = chain_bodies(mfg, &chain);
    Ok(match made {
        Ok((ends, skipped, _)) => HolesOver { ends: Ok(ends), skipped, used },
        Err(why) => HolesOver { ends: Err(why), skipped: Vec::new(), used },
    })
}

/// How the material over an operation's holes is read.
enum Over<'a> {
    Left(super::manufacture_surface::StockLeft<'a>),
    /// The setup's raw stock top, everywhere: never under what is there.
    Raw(solidcraft_cam_toolpath::finish_feed::RawTop),
    /// Not even that is known: every rapid down is fed.
    Unread(solidcraft_cam_toolpath::finish_feed::Unknown),
}

impl Over<'_> {
    fn tops(&self) -> &dyn solidcraft_cam_toolpath::finish_feed::StockTops {
        match self {
            Over::Left(l) => l,
            Over::Raw(top) => top,
            Over::Unread(unknown) => unknown,
        }
    }

    /// How far (mm) a wall already cut may show past where it is: read this much inside a tool that
    /// comes down beside one.
    fn inside(&self) -> f64 {
        match self {
            Over::Left(l) => l.wall_skin() + super::manufacture_surface::WALL_LEFT,
            Over::Raw(_) | Over::Unread(_) => 0.0,
        }
    }

    /// How far (mm) above a floor already cut it may show material.
    fn floor_skin(&self) -> f64 {
        match self {
            Over::Left(l) => solidcraft_cam_toolpath::remaining::Remaining::floor_skin(l),
            Over::Raw(_) | Over::Unread(_) => 0.0,
        }
    }
}

/// What [`start_over_stock`] found for an operation.
struct Lifted<'a> {
    /// The operation, an inside bore's heights raised over the material on it.
    op: Operation,
    over: Over<'a>,
    notes: Vec<Finding>,
}

/// The top of the setup's raw stock in the operation's frame: a body's, or an earlier setup's
/// result's, is its box's (Verify Vera, 2026-12-23), never under what is there.
fn raw_stock_top(s: &Session, setup: &Setup, work_plane: Option<&solidcraft_cam_toolpath::face::WorkPlane>) -> std::result::Result<f64, String> {
    let stock = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => {
            let (min, max) = super::manufacture::stock_box("cam.operation.generate", s, &setup.wcs, &setup.stock, 0).map_err(|e| e.to_string())?;
            &Stock::Box { min, max, tenon: None }
        }
        stock => stock,
    };
    solidcraft_cam_toolpath::face::stock_top(stock, work_plane).map_err(|e| e.to_string())
}

/// Where a drill, a thread mill or a bore may start: over the material really there when it runs
/// (`before`, the conservative in-process stock), read over the tool's whole diameter for each hole
/// drilled and over the whole hole for each bored. A counterbore cut before it leaves the start
/// down at the hole's own top; one cut after it does not. When the stock can't be read the setup's
/// raw stock top is used ([`raw_stock_top`]), which is never below the counterbore's, and a note says
/// so; when even that can't be had, every rapid down is fed and the operation is red. `None` only
/// for an operation with no holes.
fn start_over_stock<'a>(s: &Session, before: &'a HolesOver, setup: &Setup, op: &Operation, tool: &Tool, g: &mut Geometry) -> Option<Lifted<'a>> {
    use solidcraft_cam_toolpath::{
        drill::Standing,
        finish_feed::{RawTop, StockTops, Unknown},
    };
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let first = g.holes.first().map(|h| h.at).or_else(|| g.bores.first().map(|b| b.at)).or_else(|| g.threads.first().map(|t| t.at))?;
    let radius = 0.5 * tool.diameter.max(0.0);
    let left = before.ends.as_ref().map_err(Clone::clone).and_then(|ends| {
        let stock = ends.after_setup(&setup.id).ok_or("the simulation did not reach this setup")?;
        let left = super::manufacture_surface::StockLeft::new(stock, setup, work_plane)?;
        // A view the stock's top can't be read in (a tilted one).
        left.top_near(first.x, first.y, radius).ok_or("not in this tool direction")?;
        Ok(left)
    });
    let mut notes = Vec::new();
    let over = match left {
        Ok(l) => Over::Left(l),
        Err(why) => match raw_stock_top(s, setup, work_plane.as_ref()) {
            Ok(top) => {
                let text = format!("The stock left by the toolpaths before could not be read ({why}): it starts from above the raw stock's top");
                notes.push(Finding { at: [first.x, first.y, top], kind: FindingKind::note(text, &[]) });
                Over::Raw(RawTop(top))
            }
            Err(raw) => {
                let why =
                    format!("neither the stock left before it ({why}) nor the raw stock ({raw}) could be read, so material may stand over the hole");
                notes.push(Finding { at: [first.x, first.y, 0.0], kind: FindingKind::HeightUnresolved { height: "retract".into(), why } });
                Over::Unread(Unknown)
            }
        },
    };
    let (skin, inside) = (over.floor_skin(), over.inside());
    for h in &mut g.holes {
        h.standing = over.tops().top_near(h.at.x, h.at.y, radius).flatten().map(|top| Standing { top, skin });
    }
    let mut op = op.clone();
    if matches!(strategy_of(&op), Some(Strategy::Bore { internal: true, .. })) {
        // Over the whole hole; on a cone the tool sticks out past the hole's edge.
        let across = |b: &BoreHole| b.cone.as_ref().map_or(0.5 * b.diameter, |c| bore_cone::swept_radius(c, tool));
        let standing = g
            .bores
            .iter()
            .filter_map(|b| over.tops().top_near(b.at.x, b.at.y, (across(b) - inside).max(0.0)).flatten().map(|top| (b.at, top)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        // Where its rapid down may end: over all that stands anywhere over the holes, a ring of
        // metal at the edge too. Slots' and pockets' walls are not read here, so with any of those
        // the whole stock's top counts.
        if !g.bores.is_empty() && g.wall_loops.is_empty() && g.open_slots.is_empty() {
            let tops: Option<Vec<Option<f64>>> = g.bores.iter().map(|b| over.tops().top_near(b.at.x, b.at.y, across(b))).collect();
            g.bore_material_top = tops.map(|t| t.into_iter().flatten().fold(f64::NEG_INFINITY, f64::max));
        }
        if let (Some((at, top)), Some(p)) = (standing, super::manufacture_heights::passes_mut(&mut op.kind))
            && top > p.top + skin
        {
            let up = top - p.top;
            notes.push(Finding {
                at: [at.x, at.y, p.top],
                kind: FindingKind::note(
                    "Starts {} above its top: that much material may still stand over the hole (a counterbore or face not cut yet)",
                    &[up],
                ),
            });
            p.top = top;
            p.retract_height = p.retract_height.max(top + super::manufacture_surface::PLUNGE_FROM);
            p.clearance_height = p.clearance_height.max(p.retract_height);
        }
    }
    Some(Lifted { op, over, notes })
}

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
/// Nothing for any other strategy, nor for less than the reader's skin. When the stock could not be
/// read, every hole it comes down in from the raw stock's top is listed and none is sure, so the
/// toolpaths before it decide ([`still_closed`]); with no raw stock either, the operation is red
/// already.
fn holes_not_open(
    strategy: &Strategy,
    over: &Over<'_>,
    moves: &[solidcraft_doc::manufacture::model::Move],
    tool: &Tool,
    threads: &[ThreadHole],
) -> Vec<Closed> {
    let (Strategy::ThreadMill { internal: true, .. }, Over::Left(_) | Over::Raw(_)) = (strategy, over) else {
        return Vec::new();
    };
    // The raw stock's top is the same everywhere: it shows no hole, open or not.
    let read = matches!(over, Over::Left(_));
    let mut out: Vec<Option<Closed>> = threads.iter().map(|_| None).collect();
    let radius = 0.5 * tool.diameter.max(0.0);
    // Metal read `inside` the tool's edge is under the tool, not a wall beside it; a tool no wider
    // than that is read at a point, which a wall may cover.
    let (skin, inside) = (over.floor_skin(), over.inside());
    for (at, stands) in solidcraft_cam_toolpath::finish_feed::comes_down_through(moves, over.tops(), radius) {
        let off = |t: &ThreadHole| (t.at.x - at[0]).det_hypot(t.at.y - at[1]);
        let Some((k, t)) = threads.iter().enumerate().min_by(|a, b| off(a.1).total_cmp(&off(b.1))) else { continue };
        if stands <= skin || out[k].as_ref().is_some_and(|c| c.stands >= stands) {
            continue;
        }
        let low = at[2] - stands;
        let sure = read && radius > inside && over.tops().top_near(at[0], at[1], radius - inside).flatten().is_some_and(|top| top - low > skin);
        out[k] = Some(Closed { at, stands, ends: [[t.at.x, t.at.y, t.top], [t.at.x, t.at.y, low]], sure });
    }
    out.into_iter().flatten().collect()
}

/// Keeps the holes of `closed` that are not open when operation `oi` of `setup` starts: the sure
/// ones, and those no operation before it opened ([`opened_before`]) for a tool of `radius`.
#[allow(clippy::too_many_arguments)]
fn still_closed(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    radius: f64,
    stop: Option<&AtomicBool>,
    closed: &mut Vec<Closed>,
) {
    closed.retain(|h| h.sure || !opened_before(s, st, setup, oi, frame, h.ends, radius, stop));
}

/// Whether the operations before operation `oi` of `setup`, in it and in those its stock comes
/// from, opened a hole (its `ends` in `frame`) wide enough for a tool of `radius`, or may have:
/// they cut all round at that radius at both ends, not only down the middle (a pilot the tool
/// won't go in). From one side the lower end is reached through the upper, two sides may each open
/// their half, and different operations may each cut some of the way round. A cutter counts by its
/// cutting diameter: a small drill's thicker shank opens nothing, and a drill or a ball mill only
/// down to where its point or its round starts, for the cone it leaves is metal the thread mill
/// can't come down through (Verify Vera). A spot drill, countersink or chamfer tool opens only its
/// middle ([`opens`]).
///
/// It leans to "yes", and a "yes" takes the red away: [`solidcraft_cam_toolpath::bore::reaches`]
/// was made for a loose core, where "yes" is the safe answer, so it says yes to a near miss and to
/// what it can't tell. That is why it is asked only where the stock is not sure: a ring too thin
/// for its reading, or stock that could not be read at all. `ends` are on the hole's middle, where a thread mill always comes down. Stock
/// that comes with the hole in it (a casting) has no operation that opened it, so a narrow one
/// reads as not opened. `true` too when `stop` stopped it.
#[allow(clippy::too_many_arguments)]
fn opened_before(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    oi: usize,
    frame: &Frame,
    ends: [[f64; 3]; 2],
    radius: f64,
    stop: Option<&AtomicBool>,
) -> bool {
    const ROUND: usize = 8;
    let program = &s.doc.manufacture;
    let before = setups_before(program, setup);
    let here = setup.operations.iter().take(oi).map(|o| (setup, o));
    let mut open = [[false; ROUND]; 2];
    for (from, earlier) in before.iter().flat_map(|x| x.operations.iter().map(|o| (*x, o))).chain(here).filter(|(_, o)| !o.suppressed) {
        let read = Frame::of_operation(&from.wcs, earlier).ok().zip(toolpath_with(s, st, &earlier.id, stop).ok());
        if stopped(stop) {
            return true;
        }
        let Some((f, (toolpath, _, _))) = read else { continue };
        let (cutter, point) = program.tool(&earlier.tool).map_or((0.0, 0.0), opens);
        for (end, open) in ends.iter().zip(&mut open) {
            for (k, open) in open.iter_mut().enumerate().filter(|(_, open)| !**open) {
                let (y, x) = (std::f64::consts::TAU * k as f64 / ROUND as f64).det_sin_cos();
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
    stop: Option<&AtomicBool>,
) -> std::result::Result<Vec<Finding>, String> {
    use solidcraft_cam_toolpath::probe::{WALL_MARGIN, past_the_foot, tool_bands};
    use solidcraft_math::prelude::*;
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
            && !left.only_foil((p.center.x, p.center.y), radius, (low, high), stop);
        // Clear inside, but the ring next to the wall is not looked at: too wide a one is no answer.
        (stands || p.radius - radius <= RING).then_some(stands)
    };
    // The same asked of a small block round the hole, in squares an eighth of the ball: on a stock
    // over some 40 in across every probed bore was "couldn't check" (Verify Vera, 2026-12-25). The
    // block is solid at first, so only what the whole stock has there too counts.
    let close = |left: &super::manufacture_surface::StockLeft<'_>, (x, y): (f64, f64), ball: f64, (low, high): (f64, f64)| -> Option<bool> {
        /// The most columns of the block.
        const COLUMNS: f64 = 250_000.0;
        let frame = solidcraft_cam_sim::process::plane_frame(&setup.wcs, work_plane).ok()?;
        let corners = |cell: f64| -> Vec<[f64; 3]> {
            let wide = ball + 2.0 * cell;
            box_corners([x - wide, y - wide, low - 2.0 * cell], [x + wide, y + wide, high + 2.0 * cell])
                .map(|c| {
                    let q = frame.point(solidcraft_math::Vec3::new(c[0], c[1], c[2]));
                    [q.x, q.y, q.z]
                })
                .collect()
        };
        let (ends, cell) = block_before_operation(s, st, setup, oi, &corners, (ball / 8.0, COLUMNS), stop).ok()?;
        let near = super::manufacture_surface::StockLeft::new(ends.after_setup(&setup.id)?, setup, work_plane).ok()?;
        // Each column is cut where its middle is, so a wall reads up to half a square's diagonal in.
        near.stands_in((x, y), ball - cell, (low, high), Some(left), stop)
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
            Some(meets && !left.only_foil((at[0], at[1]), radius, (low, top), stop))
        };
        if *ball <= wide {
            // The whole stock's squares are too big to see a hole this size.
            return if top <= at[2] { Some(false) } else { close(left, (at[0], at[1]), *ball, (at[2], top)) };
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
    for p in past.iter().filter(|p| !covering.iter().any(|c| (c[0] - p.center.x).det_hypot(c[1] - p.center.y) < 1e-3)) {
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

/// What to say where an outside thread mill or bore comes down through stock that may still stand
/// beside the boss: an orange note at the first place, for it only cuts more than it should.
/// Nothing when the stock itself could not be read (its own note says so), nor for less than the
/// reader's skin. Inside a hole, [`holes_not_open`] speaks.
fn fed_through_stock(strategy: &Strategy, over: &Over<'_>, moves: &[solidcraft_doc::manufacture::model::Move], radius: f64) -> Option<Finding> {
    let (Strategy::ThreadMill { internal: false, .. } | Strategy::Bore { internal: false, .. }, Over::Left(_)) = (strategy, over) else {
        return None;
    };
    let mut through = solidcraft_cam_toolpath::finish_feed::comes_down_through(moves, over.tops(), (radius - over.inside()).max(0.0));
    through.retain(|(_, d)| *d > over.floor_skin());
    let (at, _) = *through.first()?;
    let most = through.iter().map(|(_, d)| *d).fold(0.0, f64::max);
    Some(Finding {
        at,
        kind: FindingKind::note("Feeds down through up to {} of material that may still stand beside the boss: rough round it first", &[most]),
    })
}

/// A 3D strategy's toolpath (`manufacture_surface`), made from `op` as it is given: the toolpath
/// command passes the operation with its heights resolved (Verify Vera, 2026-12-09: a top or
/// bottom typed as a reference is the one cut). `None` for every other strategy. A finishing
/// operation's rapids keep out of the conservative in-process stock the operations before it
/// leave ([`stock_before`]); one whose stock can't be made still goes ahead from the raw stock's
/// top, said in a note. 3D Adaptive with its rest switch on cuts only what that stock still has.
#[allow(clippy::type_complexity)]
fn surface_toolpath(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    stop: Option<&AtomicBool>,
) -> std::result::Result<Option<(Arc<Toolpath>, Vec<String>, Option<Vec<(String, Body)>>)>, String> {
    let never = AtomicBool::new(false);
    let surface_stop = solidcraft_cam_surface::Stop::on(stop.unwrap_or(&never));
    // The 3D strategies keep clear of the setup's fixtures as 2.5D does (George, 2026-12-16);
    // a fixture they ignore is a note.
    let strategy = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => Some(st),
        OperationKind::MultiAxis(_) => None,
    };
    let fixtures = match strategy {
        Some(
            Strategy::Adaptive3d { .. }
            | Strategy::Parallel3d { .. }
            | Strategy::Flow3d { .. }
            | Strategy::Blend3d { .. }
            | Strategy::SteepShallow3d { .. }
            | Strategy::Contour3d { .. },
        ) => fixtures_of(s, st, setup, op, stop),
        _ => None,
    };
    let keep = fixtures.as_ref().map(|(f, _, _)| f as &(dyn solidcraft_cam_toolpath::fixtures::Fixtures + Sync));
    // The stock the operations before leave, for rest roughing and a finishing operation's rapids.
    let mfg = &s.doc.manufacture;
    // Hole work and the 2D operations read it for themselves ([`holes_over_stock`]).
    let itself = |st: &Strategy| starts_over_stock(st) || super::manufacture_over_stock::links(st).is_some();
    let chain = mfg.find_operation(&op.id).filter(|_| !strategy.is_some_and(itself)).and_then(|(si, oi)| Some((si, oi, rest_chain(mfg, si, oi)?)));
    // The first roughing in a setup whose stock is a body reads that body's own shape; a body that is
    // a plain box is roughed as any box stock is.
    let first_from_body = |si: usize, oi: usize| {
        nothing_cut_before(mfg, si, oi) && matches!(strategy, Some(Strategy::Adaptive3d { .. })) && matches!(setup.stock, Stock::Body { .. })
    };
    let chain = chain.filter(|(si, oi, _)| !(first_from_body(*si, *oi) && box_body(st, setup)));
    let before = match &chain {
        Some((si, oi, chain)) => match stock_before(s, st, chain, *si, *oi, stop) {
            Ok(made) => Ok(made),
            Err(_) if stopped(stop) => return Err(STOPPED.into()),
            Err(why) => Err(why),
        },
        None => Err(String::new()),
    };
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let left = before.as_ref().map(|(ends, _, leftover)| {
        let stock = ends.after_setup(&setup.id).ok_or_else(|| "the simulation did not reach this setup".to_string())?;
        super::manufacture_surface::StockLeft::new(stock, setup, work_plane).map(|l| (l, *leftover))
    });
    // 3D Adaptive with rest on cuts only where that stock is; the finishing strategies keep
    // their rapids out of it.
    let rough = matches!(strategy, Some(Strategy::Adaptive3d { .. }));
    let mut unread = None;
    let rest: Option<&dyn solidcraft_cam_toolpath::remaining::Remaining> = match (&chain, &left) {
        (Some(_), Ok(Ok((stock, _)))) if rough => Some(stock),
        (Some(_), Ok(Err(why))) if rough => {
            unread = Some(why.clone());
            None
        }
        (Some(_), Err(why)) if rough => {
            unread = Some((*why).clone());
            None
        }
        _ => None,
    };
    // Rest off: the whole block is roughed, but going straight down into it is judged on the stock
    // body's own shape, as it is with rest on. As the body stands before any toolpath, never less
    // than is there.
    let as_it_came = if rough && chain.is_none() && matches!(setup.stock, Stock::Body { .. }) && !box_body(st, setup) {
        match mfg.setups.iter().position(|su| su.id == setup.id).map(|si| stock_before(s, st, &[si], si, 0, stop)) {
            Some(Ok((ends, ..))) => Some(ends),
            Some(Err(_)) if stopped(stop) => return Err(STOPPED.into()),
            _ => None,
        }
    } else {
        None
    };
    let body_stock = as_it_came
        .as_ref()
        .and_then(|p| p.after_setup(&setup.id))
        .and_then(|stock| super::manufacture_surface::StockLeft::new(stock, setup, work_plane).ok());
    let finish = match (&chain, &left) {
        (None, _) => None,
        _ if rough => None,
        (Some(_), Ok(Ok((stock, leftover)))) => Some(super::manufacture_surface::FinishFrom::Left { stock, leftover: *leftover }),
        (Some(_), Ok(Err(why))) => Some(super::manufacture_surface::FinishFrom::Unread(why.clone())),
        (Some(_), Err(why)) => Some(super::manufacture_surface::FinishFrom::Unread((*why).clone())),
    };
    // The strategies read a stock body, or what an earlier setup leaves, as the box around it: the
    // edge of the stock to cut within, and the air beside it to come in from. One that can't be
    // measured stays as it is, so the reason is still said.
    let mut boxed_from = Vec::new();
    let boxed = super::manufacture::stock_as_box(s, setup).filter(|b| !b.part_box).map(|b| {
        boxed_from.extend(setups_before(mfg, setup).iter().flat_map(|su| su.stock.bodies()));
        Setup { stock: b.stock, ..setup.clone() }
    });
    let cut_setup = boxed.as_ref().unwrap_or(setup);
    // Holes the stock before the operation still fills. A stock that can't be read says no, and the
    // holes are cut as they stand in the part. A roughing that reads no stock (rest off, or first on a
    // plain block) takes the block as whole, or the stock body as it came; a tube is open down its
    // middle.
    let kept = left.as_ref().ok().and_then(|l| l.as_ref().ok()).map(|(l, _)| l);
    let filled = |at: [f64; 2], z: f64| match kept.or(body_stock.as_ref()) {
        Some(l) => matches!(l.top_over_point(at), Some(Some(top)) if top > z),
        None => unread.is_none() && !matches!(setup.stock, Stock::Tube { .. }),
    };
    let tells = kept.is_some() || rough;
    let made = super::manufacture_surface::generate_3d_with(
        st,
        &mfg.setups,
        cut_setup,
        op,
        tool,
        rest,
        body_stock.as_ref().map(|l| l as &dyn solidcraft_cam_toolpath::remaining::Remaining),
        keep,
        finish,
        tells.then_some(&filled as super::manufacture_surface::Filled<'_>),
        surface_stop,
    )?;
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let skipped = before.map(|(_, k, _)| k).unwrap_or_default();
    Ok(made.map(|(mut toolpath, mut used)| {
        if let Some((_, notes, bodies)) = fixtures {
            toolpath.findings.extend(notes);
            used.extend(bodies);
        }
        // An operation before that could not be made counts as cutting nothing: said.
        let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
        if let Some(why) = unread {
            toolpath.findings.push(Finding {
                at,
                kind: FindingKind::note(
                    match &chain {
                        Some((si, oi, _)) if first_from_body(*si, *oi) => {
                            format!("The box around the stock body was roughed: its own shape could not be read ({why})")
                        }
                        _ => format!("Rest roughing could not read the stock left before it, so it clears everything inside the boundary ({why})"),
                    },
                    &[],
                ),
            });
        }
        toolpath.findings.extend(cut_nothing(skipped, at));
        used.extend(chain.iter().flat_map(|(_, _, c)| chain_bodies(mfg, c)));
        used.extend(boxed_from);
        used.sort();
        used.dedup();
        (Arc::new(toolpath), used, None)
    }))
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
    stop: Option<&AtomicBool>,
) -> Option<(super::manufacture_fixture_keepout::FixtureKeepout, Vec<Finding>, Vec<String>)> {
    use super::manufacture_fixture_keepout::{fixture_keepout, wcs_to_operation};
    if setup.workholding.is_empty() && setup.fixture_bodies.is_empty() {
        return None;
    }
    let to_frame = wcs_to_operation(op)?;
    let design: Vec<(String, Body)> = setup.fixture_bodies.iter().filter_map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect();
    let stock_box = fixture_stock_box(s, setup);
    let folder = s.cam_fixture_folder.as_deref().map(std::path::Path::new);
    let keepout = fixture_keepout(setup, &design, folder, stock_box, &to_frame, &|| stopped(stop));
    let (keepout, notes) = keepout.for_operation(setup, op);
    Some((keepout, notes, design.into_iter().map(|(n, _)| n).collect()))
}

/// The stock's box the library fixtures are placed round, for a body stock or an earlier setup's
/// result (a box, cylinder or tube stock is its own: `None`).
pub(crate) fn fixture_stock_box(s: &Session, setup: &Setup) -> Option<solidcraft_cam_fixture::StockBox> {
    match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::stock_box("cam.operation.generate", s, &setup.wcs, &setup.stock, 0).ok(),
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
    }
}

/// The material a 2D chamfer operation is asked to take off the part, in its toolpath's frame,
/// read as the strategy reads it (the same regions, openings and top): each picked loop at its
/// own height (`region_tops`/`opening_tops`), `width` across the top face and, down the wall,
/// `width / tan(half the tool's tip angle)` for a pointed tool (45°, `width` down, for a 90°
/// one) or `width` for a chamfer cut in steps; an edge round is the corner outside a `width`
/// radius (Theo, 2026-12-22). The part check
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
        // Down the wall per unit across: a pointed tool's chamfer runs at its own angle, one cut in
        // steps at 45°.
        let down = match tool.tip_angle {
            Some(tip) => {
                let half = tip / 2.0;
                if !(half.is_finite() && half > 1e-3 && half < std::f64::consts::FRAC_PI_2 - 1e-3) {
                    return Err(format!("its tool's tip angle {:.1}° is not one a chamfer can be cut with", tip.to_degrees()));
                }
                1.0 / half.det_tan()
            }
            None => 1.0,
        };
        let frame = Frame::of_operation(&setup.wcs, op)?;
        let (g, _, _) = geometry(st, setup, &frame, strategy, Some(tool))?;
        let top = match g.top {
            Some(z) => z,
            None => solidcraft_cam_toolpath::face::stock_top(&setup.stock, plane.as_ref()).map_err(|e| e.to_string())?,
        };
        // The whole chamfer from the sharp edge a modelled one replaced, by the strategy's own
        // rule (an operation saved before Width meant past the model is its Width alone).
        let picks = g.regions.iter().enumerate().map(|(i, r)| (r, false, g.region_tops.get(i), g.region_chamfers.get(i)));
        let picks = picks.chain(g.openings.iter().enumerate().map(|(i, r)| (r, true, g.opening_tops.get(i), g.opening_chamfers.get(i))));
        let mut all: Option<EdgeChamfer> = None;
        for (r, opening, z, modelled) in picks {
            let z = z.copied().filter(|z| z.is_finite()).unwrap_or(top);
            let modelled = modelled.copied().filter(|m| m.is_finite()).unwrap_or(0.0);
            let whole = solidcraft_doc::manufacture::model::chamfer_whole_width(*width, modelled, *past_model);
            let (regions, openings) = if opening { (&[][..], std::slice::from_ref(r)) } else { (std::slice::from_ref(r), &[][..]) };
            let c = if profile.is_chamfer() {
                EdgeChamfer::new(regions, openings, z, whole, whole * down)
            } else {
                EdgeChamfer::rounded(regions, openings, z, whole)
            };
            let c = c.map_err(|e| e.to_string())?;
            all = Some(match all {
                Some(a) => a.join(c).map_err(|e| e.to_string())?,
                None => c,
            });
        }
        // Edges chamfered on their own: only what is asked along them, so a cut into the rest of
        // the loop is still a gouge.
        for (i, oc) in g.open_chains.iter().enumerate() {
            let (z, modelled) = g.chain_levels.get(i).copied().unwrap_or((top, 0.0));
            let modelled = if modelled.is_finite() { modelled } else { 0.0 };
            let whole = solidcraft_doc::manufacture::model::chamfer_whole_width(*width, modelled, *past_model);
            let (down, round) = if profile.is_chamfer() { (whole * down, false) } else { (whole, true) };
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

/// How far above the hole's wall a thread goes on being the thread's own cut, in thread depths
/// (major less modelled radius): a hole's modelled countersink narrows onto its wall inside the
/// major diameter, for one depth up at 90° and under two down to a 60° one.
const THREAD_LEAD: f64 = 2.0;

/// The least (mm) a cut asked for goes past an open end of its hole, for a tool hardly wider than
/// the hole.
const LEAST_REACH: f64 = 0.2;

/// The heights a tool of `radius` is asked to cut `h` between: past the hole's top by the lead a
/// countersink there needs ([`THREAD_LEAD`]), and past its end by as much where it is open below,
/// no further than the air goes; a blind hole's own floor. A cut ending level with the part's face
/// left a tool going on through it touching the part all round the hole's edge, which no place on
/// its way could be cleared of.
fn asked_heights(h: &Hole, radius: f64) -> (f64, f64) {
    let lead = h.diameter.map_or(0.0, |d| THREAD_LEAD * (radius - d / 2.0)).max(LEAST_REACH);
    (h.top - h.depth - lead.min(h.open_depth.max(0.0)), h.top + lead)
}

/// The material a tapping, thread milling or hole chamfering operation is asked to take off the
/// part, in its toolpath's frame, at the holes it picked: the thread out to its major diameter
/// between the hole's top and floor (or the thread's own heights), and a hole chamfer's own cone
/// as [`drill::chamfer_holes`] sizes it. Holes are modelled at the tap drill size, so without
/// this the thread itself reads as a gouge all the way down.
/// `None` for any other operation. Beside it, why a hole was given no thread: it is then checked
/// as modelled, and said.
/// A drill is asked to cut a hole out to its own size where another operation of the setup taps
/// or thread mills that hole ([`tap_drilled`]).
pub(crate) fn asked_hole_cuts(
    st: &ModelState,
    m: &solidcraft_doc::manufacture::Manufacture,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
) -> Option<(solidcraft_cam_sim::HoleCuts, Vec<String>)> {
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
        Strategy::Drill { .. } => return tap_drilled(st, m, setup, op, strategy, tool),
        _ => return None,
    };
    let mut cuts = solidcraft_cam_sim::HoleCuts::default();
    let mut why = Vec::new();
    let g = match Frame::of_operation(&setup.wcs, op).and_then(|frame| geometry(st, setup, &frame, strategy, Some(tool))) {
        Ok((g, _, _)) => g,
        Err(e) => {
            why.push(format!("its holes could not be read ({e})"));
            return Some((cuts, why));
        }
    };
    if tap {
        let Some(pitch) = tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0) else {
            why.push("the tap has no pitch, so its thread could not be told from a gouge".into());
            return Some((cuts, why));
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
        }
    }
    if let Some(chamfer) = chamfer {
        let slope = tool.tip_angle.map(|a| (a / 2.0).det_tan());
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
    Some((cuts, why))
}

/// The least a tap drill may leave under its thread's major diameter, in pitches: 0.7 of one is
/// about 54% of a full thread, less than a cutting tap's drill leaves. A form tap's drill leaves
/// about 0.45, so past the model it stays a gouge: the safe side.
const SHALLOWEST_TAP_DRILL: f64 = 0.7;

/// The material a drill takes past the modelled hole, out to its own size, at the holes that
/// another operation of `setup` threads: a hole modelled at its thread's minor diameter (6.647
/// for an M8) is drilled at the tap drill's (6.75), and that read as a gouge .0021 in into the
/// wall. `None` where nothing is asked: the drill fits the model,
/// or no operation threads the hole, or the drill leaves too little for the thread.
fn tap_drilled(
    st: &ModelState,
    m: &solidcraft_doc::manufacture::Manufacture,
    setup: &Setup,
    op: &Operation,
    strategy: &Strategy,
    tool: &Tool,
) -> Option<(solidcraft_cam_sim::HoleCuts, Vec<String>)> {
    let frame = Frame::of_operation(&setup.wcs, op).ok()?;
    let (g, _, _) = geometry(st, setup, &frame, strategy, Some(tool)).ok()?;
    let wide: Vec<_> = g.holes.iter().filter(|h| h.diameter.is_some_and(|d| tool.diameter > d)).collect();
    if wide.is_empty() {
        return None;
    }
    let threads = threaded_holes(st, m, setup);
    let mut cuts = solidcraft_cam_sim::HoleCuts::default();
    let mut why = Vec::new();
    for h in wide {
        let top = [h.at.x, h.at.y, h.top];
        let threaded = threads.iter().any(|t| {
            let p = frame.point_in(t.at);
            let axis = frame.dir_in(t.axis);
            // The same hole: its axis stands on this one's and its top within the hole's depth.
            let across = (p[0] - top[0]).det_powi(2) + (p[1] - top[1]).det_powi(2);
            across < SAME_HOLE * SAME_HOLE
                && axis[2].abs() > 1.0 - 1e-6
                && (p[2] - top[2]).abs() <= h.depth.max(SAME_HOLE)
                && tool.diameter <= t.major - SHALLOWEST_TAP_DRILL * t.pitch
        });
        let (bottom, top) = asked_heights(h, tool.diameter / 2.0);
        if threaded && let Err(e) = cuts.thread(h.at, tool.diameter / 2.0, bottom, top) {
            why.push(e.to_string());
        }
    }
    (!cuts.is_empty() || !why.is_empty()).then_some((cuts, why))
}

/// A hole an operation threads, in design coordinates.
struct ThreadedHole {
    at: [f64; 3],
    axis: [f64; 3],
    major: f64,
    pitch: f64,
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
        let Ok((g, _, _)) = geometry(st, setup, &frame, strategy, Some(tool)) else { continue };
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
    let m = t.moves.iter().find(|m| !m.kind.is_marker() && !matches!(m.kind, solidcraft_doc::manufacture::model::MoveKind::Manual { .. }))?;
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

/// How many hand edits are turned on for an operation (0 for an unknown one).
fn edits_on(s: &Session, op_id: &str) -> usize {
    s.doc.manufacture.find_operation(op_id).map_or(0, |(si, oi)| s.doc.manufacture.setups[si].operations[oi].edits.iter().filter(|e| e.on).count())
}

/// What one generate made, and the operations a stop left unmade.
struct Made {
    generated: Vec<Generated>,
    failed: Vec<GenerateFailure>,
    stopped: Vec<String>,
}

/// Whether operation `(si, oi)` reads the toolpath of `(sj, oj)`: the operations before it in the
/// setups of its rest chain, or, for an inside bore, the operations before it in its own setup.
pub(super) fn reads_toolpath(mfg: &solidcraft_doc::manufacture::Manufacture, (si, oi): (usize, usize), (sj, oj): (usize, usize)) -> bool {
    if let Some(chain) = rest_chain(mfg, si, oi)
        && chain.contains(&sj)
        && (sj != si || oj < oi)
    {
        return true;
    }
    sj == si && oj < oi && mfg.setups.get(si).is_some_and(|su| reads_earlier(su, oi))
}

/// How one operation of a generate came out.
enum Outcome {
    Made(Generated),
    Failed(GenerateFailure),
    Stopped,
}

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

/// Makes `ops` (taking those still current from the session's toolpaths), operations that don't
/// read one another side by side on the machine's cores ([`Order`]), `first` before the others,
/// each stopping once its flag in `flags` is set, and tells `progress` when each starts (its index
/// in `ops`, and 0.0) and is done (1.0), made or not. Each toolpath is the one made alone, and the
/// answer lists them in `ops` order, so it is the same on any number of cores.
fn make_all(s: &Session, st: &ModelState, ops: &[String], first: Option<&str>, flags: Flags<'_>, progress: &(dyn Fn(usize, f64) + Sync)) -> Made {
    super::manufacture_fixture_files::read_again(s);
    let one = |i: usize| -> Outcome {
        let Some(op) = ops.get(i) else { return Outcome::Stopped };
        let stop = flags.of(i);
        if stopped(stop) {
            return Outcome::Stopped;
        }
        // Started, so a long one (or one another thread is already making) must not read as still waiting its turn (George, 2026-12-23).
        progress(i, 0.0);
        let out = match toolpath_with(s, st, op, stop) {
            Ok((t, stats, reused)) => {
                Outcome::Made(Generated { operation: op.clone(), edits: edits_on(s, op), reused, stats, findings: t.findings.clone() })
            }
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

/// The operations a generate asks for: one, or every operation of a setup that is not suppressed.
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
            // In the program's order, each once.
            ops.sort_by_key(|o| s.doc.manufacture.find_operation(o));
            ops.dedup();
            Ok(ops)
        }
        (None, Some(setup)) => {
            let su = s.doc.manufacture.setup(setup).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
            Ok(su.operations.iter().filter(|o| !o.suppressed).map(|o| o.id.clone()).collect())
        }
        _ => Err(bad(CMD, "give exactly one of `operation` and `setup`")),
    }
}

/// The command's answer from what was made: an operation asked for alone that failed fails it.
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
        .map(|op| {
            s.doc.manufacture.find_operation(op).map_or_else(|| op.clone(), |(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone())
        })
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
    #[must_use]
    pub fn first(mut self, operation: Option<&str>) -> Self {
        self.first = operation.map(str::to_string);
        self
    }

    /// Made while another generate runs: takes half the cores CAM work may take, so the two
    /// together don't starve the window.
    #[must_use]
    pub fn beside(mut self, another: bool) -> Self {
        self.beside = another;
        self
    }

    fn cores<R>(&self, make: impl FnOnce() -> R) -> R {
        let _easy = super::manufacture_memory::watch();
        if self.beside { solidcraft_cam_par::with_threads((solidcraft_cam_par::threads() / 2).max(1), make) } else { make() }
    }

    /// The operations it makes, in the order it lists them.
    pub fn operations(&self) -> &[String] {
        &self.operations
    }

    /// Makes them, on any thread, those that don't read one another side by side; stops (between
    /// pieces of work) once `stop` is set, and tells `progress` when each operation starts and is
    /// done (its index in [`Self::operations`], and 0.0, then 1.0). `progress` is called from several threads at once.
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
    let params = GenerateParams { operation: None, setup: None, also: Vec::new() };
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
    let params = GenerateParams { operation: Some(draft.id.clone()), setup: None, also: Vec::new() };
    Ok(GenerateJob { session, state, params, operations: vec![draft.id.clone()], first: None, beside: false })
}

/// The id an open form gives a new operation, which has none until it is saved.
pub const NEW_OPERATION: &str = "draft";

/// The saved operation whose toolpath is the one made (or being made) for an open form's `draft`
/// in `setup`: the same operation, or the one a new operation's form was saved as. `None` when
/// the form was closed without saving what it held.
pub fn saved_as(s: &Session, setup: &str, draft: &Operation) -> Option<String> {
    let mfg = &s.doc.manufacture;
    // The operations themselves first: a key reads the vises' model files, and a form cancelled
    // over a long program would work out one after another on the window's thread (Verify Vera).
    let wanted = what_it_cuts(draft);
    // The fixture files as held: the window asks, and never waits for the shop's drive.
    let files = Files::held(s).stamps;
    let saved_key = |id: &str| key_in(s, mfg, id, files.as_deref());
    if let Some((si, oi)) = mfg.find_operation(&draft.id) {
        if what_it_cuts(mfg.setups.get(si)?.operations.get(oi)?) != wanted {
            return None;
        }
        let is = saved_key(&draft.id)?;
        return (key_in(s, &with_draft(mfg, setup, draft)?, &draft.id, files.as_deref())? == is).then(|| draft.id.clone());
    }
    // The newest first: a copy of an earlier one is keyed the same.
    let saved = mfg.setup(setup)?.operations.iter().rev().filter(|o| what_it_cuts(o) == wanted);
    saved.map(|o| o.id.clone()).find(|id| {
        let mut before = solidcraft_doc::manufacture::Manufacture::clone(mfg);
        for su in &mut before.setups {
            su.operations.retain(|o| o.id != *id);
        }
        let made = with_draft(&before, setup, draft).and_then(|m| key_in(s, &m, &draft.id, files.as_deref()));
        made.is_some() && made == saved_key(id)
    })
}

/// Takes the toolpath a new operation's form made ([`NEW_OPERATION`]) as `op_id`'s, the operation
/// it was saved as, when nothing it was made from is different (its place in the setup and what
/// comes before it too). Whether it did.
pub fn adopt_draft(s: &Session, op_id: &str) -> bool {
    let files = Files::held(s).stamps;
    let (Some((key, setup)), Some(edits), Ok(st)) = (key_in(s, &s.doc.manufacture, op_id, files.as_deref()), edits_of(s, op_id), s.world_state())
    else {
        return false;
    };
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
    e.checked = None;
    e.draft = false;
    kept.retain(|o| !(o.session == s.uid && o.operation == op_id && o.key == key && o.edits == edits));
    STORE_CHANGES.fetch_add(1, Ordering::Release);
    kept.push(e);
    true
}

/// Lets go of what is kept only to be quicker next time: the toolpaths open forms tried and moved
/// on from (each form's newest stays). Any of it is made again when it is wanted. For a computer
/// nearly out of memory; `only`: that session's.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn let_go_of_kept(only: Option<u64>) {
    let theirs = |session: u64| only.is_some_and(|o| o != session);
    let mut kept = store();
    let newest: Vec<bool> =
        kept.iter().enumerate().map(|(i, e)| !kept.iter().skip(i + 1).any(|o| o.session == e.session && o.operation == e.operation)).collect();
    let mut at = newest.into_iter();
    kept.retain(|e| at.next().unwrap_or(true) || !e.draft || theirs(e.session));
    STORE_CHANGES.fetch_add(1, Ordering::Release);
    drop(kept);
    status::forget();
}

/// The design of session `uid` was closed: its toolpaths go, with all that is remembered of them.
pub fn design_closed(uid: u64) {
    let mut kept = store();
    kept.retain(|e| e.session != uid);
    STORE_CHANGES.fetch_add(1, Ordering::Release);
    drop(kept);
    KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|k| k.session != uid);
    status::design_closed(uid);
}

/// The toolpath made for an open form's `draft` in `setup`, while it still matches the form and
/// the design: what the view draws for that operation while its form is open. Each call reads the
/// fixture library and the vises' model files (the key), so ask it when the form, the design or
/// [`toolpaths_made`] changes, not every frame.
pub fn shown_draft(s: &Session, setup: &str, draft: &Operation) -> Option<ShownToolpath> {
    let mfg = with_draft(&s.doc.manufacture, setup, draft)?;
    let (key, setup_id) = key_in(s, &mfg, &draft.id, Files::held(s).stamps.as_deref())?;
    let st = s.world_state().ok()?;
    let kept = store();
    let e = kept.iter().rev().find(|e| {
        e.session == s.uid && e.operation == draft.id && e.key == key && e.setup == setup_id && bodies_unchanged(&st, &e.bodies, &e.picks)
    })?;
    Some(shown_of(s, e))
}

fn toolpath(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath";
    let r: ToolpathParams = crate::schema::read(CMD, p)?;
    if s.doc.manufacture.find_operation(&r.operation).is_none() {
        return Err(bad(CMD, format!("no operation {:?}", r.operation)));
    }
    let st = s.world_state()?;
    let (t, stats) = cached(s, &st, &r.operation)
        .ok_or_else(|| bad(CMD, "this toolpath is not generated or is out of date: generate it first (cam.operation.generate)"))?;
    // The findings asked afresh at every hand-out (a moved zero, an original that is also on) are
    // never kept with the toolpath, so they are added here as in `toolpath_of`.
    let t = with_original_finding(s, &r.operation, with_angle_order_finding(s, &r.operation, with_zero_finding(s, &r.operation, t)));
    let t = super::manufacture_import_compare::with_stock_check_as_kept(s, &st, &r.operation, t);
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

pub(crate) fn measure_one(st: &ModelState, setup: &Setup, frame: &Frame, reference: &str) -> std::result::Result<MeasuredItem, String> {
    let item = |kind, (z_min, z_max): (f64, f64), diameter| MeasuredItem { reference: reference.to_string(), kind, z_min, z_max, diameter };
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
    let (stock_top, stock_bottom) = if r.work_plane.is_some() { (None, None) } else { stock_heights(&setup.stock) };
    let clear = r.clear.then(|| {
        let plane = r.work_plane.map(|w| (w.origin, w.x_axis, w.z_axis));
        super::manufacture_clear_top::clear_heights(s, &r.setup, r.before.as_deref(), plane, &r.fixtures_ignored, None)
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
    let cores = solidcraft_cam_par::threads().max(1);
    // A piece that spreads work of its own takes its share of them, not the whole machine.
    let crew = solidcraft_cam_par::Crew::new(n, cores);
    solidcraft_kernel::map_on_threads(&items, cores, |&i| crew.run(|| job(i)));
}

#[cfg(test)]
#[path = "manufacture_toolpath_tests.rs"]
pub(crate) mod tests;
