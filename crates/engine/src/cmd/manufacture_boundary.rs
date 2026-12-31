//! The boundaries of a 3D toolpath worked out from the design each time it is made, so they follow it: the
//! box round the machined bodies, or faces or bodies that are picked, each side moved by its own distance
//! (`Boundary3d::Box`), the smallest circle round the same (`Circle`), closed chains of edges (`Chain`) or
//! of sketch lines (`Sketch`) moved out or in, and the outline of picked faces (`Boundary3d::Faces`).
//! A form draws what [`BoundaryRead::as_cut`] gives: the loops the toolpath is held in.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use solidcraft_cam_surface::circle::smallest_circle;
use solidcraft_cam_surface::region::{MAX_REGION_LINES, area2, check_region};
use solidcraft_cam_surface::{Frame as SurfaceFrame, Stop};
use solidcraft_cam_toolpath::offset;
use solidcraft_doc::manufacture::model::{Boundary3d, BoundaryAround, Operation, SketchCurves, Strategy};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_geom::Vec2Geom;
use solidcraft_kernel::query::Query as BodyQuery;
use solidcraft_kernel::{Body, Solidcore};
use solidcraft_kernel_api::{Loop2, Seg2, Vec2};
use solidcraft_math::{Seg2Geom, Vec3};

use crate::Session;

use super::manufacture_clear_top::WorkPlane;
use super::manufacture_height_levels::frame_in;
use super::manufacture_rebuild::{as_lines, drawn, nested};
use super::manufacture_toolpath::{Frame, RefKind, level_edge, locate, parse_geometry_ref, seg_reversed};

/// How far the lines a curved boundary is made of may stand off it, mm.
const FINE: f64 = 0.0025;
/// How far off a face the points a circle is worked out from may lie, mm: they are on it, and the
/// curve between two of them stands out by this at most.
const FINE_ROUND: f64 = 0.01;
/// Ends of picked edges or sketch lines this near each other meet, mm (as the outlines of a 2D contour).
const MEET: f64 = 0.0102;
/// An edge shorter than this seen along the tool is seen on end, mm.
const ON_END: f64 = 1e-6;

/// The box round what is picked in the toolpath's own axes (the setup's, or its work plane's), mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickedBox {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// The circle round what is picked in the toolpath's own axes, before its radius is changed, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickedCircle {
    pub center: [f64; 2],
    pub radius: f64,
    /// The lowest and highest Z of what is picked.
    pub z: [f64; 2],
}

/// The loops a boundary holds the toolpath in, in the toolpath's own axes, its offset taken, mm.
#[derive(Clone, Debug, PartialEq)]
pub struct AsCut {
    /// As `Boundary3d::Region`'s.
    pub loops: Vec<Vec<[f64; 2]>>,
    /// The lowest and highest Z of what is picked.
    pub z: [f64; 2],
}

/// Why a boundary can't be made from its picks.
#[derive(Clone, Debug, PartialEq)]
pub struct NotMade {
    pub why: String,
    /// The two ends an open chain leaves, in the toolpath's own axes.
    pub gap: Option<[[f64; 3]; 2]>,
}

impl From<String> for NotMade {
    fn from(why: String) -> Self {
        NotMade { why, gap: None }
    }
}

/// What a boundary is made from, taken off the design: quick to take, the bodies shared, so what it
/// tells can be worked out on another thread while the design changes.
#[derive(Clone)]
pub struct BoundaryRead {
    st: Arc<ModelState>,
    machined: Vec<String>,
    frame: Frame,
}

/// What a boundary of a toolpath in `setup` is made from. `editing`: the operation being changed, for
/// the bodies it machines.
///
/// # Errors
/// No such setup, or a design or work plane that can't be read.
pub fn boundary_read(s: &Session, setup: &str, editing: Option<&str>, work_plane: Option<WorkPlane>) -> Result<BoundaryRead, String> {
    let setup = s.doc.manufacture.setup(setup).ok_or_else(|| format!("no setup {setup:?}"))?;
    let st = s.world_state().map_err(|e| e.to_string())?;
    let machined = super::manufacture_own_model::machined_by(&st, setup, editing);
    let frame = frame_in(setup, work_plane.as_ref()).ok_or("the work plane could not be read")?;
    Ok(BoundaryRead { st, machined, frame })
}

impl BoundaryRead {
    /// The box a boundary round `around` starts from, its sides not moved yet: what the toolpath is
    /// held by, for a form to draw.
    ///
    /// # Errors
    /// Why there is none: a pick that is gone, or nothing picked.
    pub fn picked_box(&self, around: &BoundaryAround) -> Result<PickedBox, String> {
        round_picked(&self.st, &self.machined, around, &self.frame)
    }

    /// The smallest circle round `around`, its radius not changed yet.
    ///
    /// # Errors
    /// As [`Self::picked_box`]'s, or stopped.
    pub fn picked_circle(&self, around: &BoundaryAround, stop: &AtomicBool) -> Result<PickedCircle, String> {
        circle_round(&self.st, &self.machined, around, &self.frame, Stop::on(stop))
    }

    /// The loops a box, circle, chain or sketch holds the toolpath in, its offset taken: what is cut,
    /// for a form to draw.
    ///
    /// # Errors
    /// Why there are none, and where a chain is open; or stopped.
    pub fn as_cut(&self, boundary: &Boundary3d, stop: &AtomicBool) -> Result<AsCut, NotMade> {
        from_picks(&self.st, &self.machined, boundary, &self.frame, Stop::on(stop))
            .unwrap_or_else(|| Err("this boundary isn't made from picks".to_string().into()))
    }
}

/// Where the tool of `op` may go.
pub(super) fn boundary_of(op: &Operation) -> Option<&Boundary3d> {
    match op.kind.strategy()? {
        Strategy::Adaptive3d { boundary, .. }
        | Strategy::Parallel3d { boundary, .. }
        | Strategy::SteepShallow3d { boundary, .. }
        | Strategy::Contour3d { boundary, .. } => Some(boundary),
        Strategy::Face { boundary, .. } => boundary.as_ref(),
        _ => None,
    }
}

/// The bodies the boundary of `op` names, or the outline its contour goes round, or whose faces they do: a
/// change to one changes the toolpath. (A face named with no body is on one of the bodies machined.)
pub(super) fn bodies_read(op: &Operation) -> Vec<String> {
    let of = |picked: &[String]| picked.iter().filter_map(|f| parse_geometry_ref(f).0.map(String::from)).collect();
    if let Some(Strategy::Contour2d { silhouette: Some(around), .. }) = op.kind.strategy() {
        return match around {
            BoundaryAround::Bodies { bodies } => bodies.clone(),
            BoundaryAround::Faces { faces } => of(faces),
            BoundaryAround::Part => Vec::new(),
        };
    }
    match boundary_of(op) {
        Some(
            Boundary3d::Box { around: BoundaryAround::Bodies { bodies }, .. } | Boundary3d::Circle { around: BoundaryAround::Bodies { bodies }, .. },
        ) => bodies.clone(),
        Some(
            Boundary3d::Box { around: BoundaryAround::Faces { faces: picked }, .. }
            | Boundary3d::Circle { around: BoundaryAround::Faces { faces: picked }, .. }
            | Boundary3d::Faces { faces: picked }
            | Boundary3d::Chain { edges: picked, .. },
        ) => of(picked),
        _ => Vec::new(),
    }
}

/// The loops `boundary` holds the toolpath in, its offset taken; `None` for one that isn't a box, circle,
/// chain or sketch. `machined`: the bodies the toolpath is made from.
pub(super) fn from_picks(st: &ModelState, machined: &[String], boundary: &Boundary3d, frame: &Frame, stop: Stop) -> Option<Result<AsCut, NotMade>> {
    match boundary {
        Boundary3d::Box { around, offsets } => Some(boxed(st, machined, around, *offsets, frame).map_err(NotMade::from)),
        Boundary3d::Circle { around, offset } => Some(circled(st, machined, around, *offset, frame, stop).map_err(NotMade::from)),
        Boundary3d::Chain { edges, offset } => {
            Some(edges_seen(st, machined, edges, frame).map_err(NotMade::from).and_then(|p| looped(p, *offset, stop)))
        }
        Boundary3d::Sketch { sketch_curves, offset } => {
            Some(lines_seen(st, sketch_curves, frame).map_err(NotMade::from).and_then(|p| looped(p, *offset, stop)))
        }
        _ => None,
    }
}

fn boxed(st: &ModelState, machined: &[String], around: &BoundaryAround, offsets: [f64; 4], frame: &Frame) -> Result<AsCut, String> {
    let round = round_picked(st, machined, around, frame)?;
    Ok(AsCut { loops: moved_out(round, offsets)?, z: [round.min[2], round.max[2]] })
}

fn circled(st: &ModelState, machined: &[String], around: &BoundaryAround, offset: f64, frame: &Frame, stop: Stop) -> Result<AsCut, String> {
    let round = circle_round(st, machined, around, frame, stop)?;
    let radius = round.radius + offset;
    if !(radius > FINE) {
        return Err("its circle is made so small that nothing is left inside it: make its offset larger".into());
    }
    let center = Vec2::new(round.center[0], round.center[1]);
    let half = |start: f64| Seg2::Arc { center, radius, start, sweep: std::f64::consts::PI };
    let lines = as_lines(&Loop2 { segs: vec![half(0.0), half(std::f64::consts::PI)] }, FINE).ok_or("its circle can't be drawn")?;
    Ok(AsCut { loops: vec![lines], z: round.z })
}

/// The bodies, or the picked faces as bodies of their own, `around` names.
fn read_around(st: &ModelState, machined: &[String], around: &BoundaryAround) -> Result<Vec<Body>, String> {
    let whole = |names: &[String]| -> Result<Vec<Body>, String> {
        let gone = |n: &String| format!("its boundary goes round {n}, which is not in the design any more");
        names.iter().map(|n| st.body(n).map(|b| b.body.clone()).ok_or_else(|| gone(n))).collect()
    };
    match around {
        BoundaryAround::Part => whole(machined),
        BoundaryAround::Bodies { bodies } => whole(bodies),
        BoundaryAround::Faces { faces } => faces_alone(st, machined, faces),
    }
}

/// `Err` once `stop` is set.
fn still_wanted(stop: Stop) -> Result<(), String> {
    let stopped = stop.flag().is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed));
    if stopped { Err(solidcraft_cam_surface::SurfaceError::Cancelled.to_string()) } else { Ok(()) }
}

/// The smallest circle round what is picked, seen along the tool.
fn circle_round(st: &ModelState, machined: &[String], around: &BoundaryAround, frame: &Frame, stop: Stop) -> Result<PickedCircle, String> {
    let why = |e: String| format!("the circle round what is picked can't be read: {e}");
    let read = read_around(st, machined, around)?;
    if read.is_empty() {
        return Err("nothing is picked for its circle to go round".into());
    }
    let seen = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| why(e.to_string()))?;
    let (mut flat, mut z) = (Vec::new(), [f64::INFINITY, f64::NEG_INFINITY]);
    for body in &read {
        still_wanted(stop)?;
        let (facets, bare, _) = super::manufacture_surface::facets_of(&[(body, Vec::new())], &seen, FINE_ROUND, None).map_err(why)?;
        if !bare.is_empty() {
            return Err(why(format!("{} faces could not be turned into facets", bare.len())));
        }
        for p in facets.corners() {
            flat.push([p[0], p[1]]);
            z = [z[0].min(p[2]), z[1].max(p[2])];
        }
    }
    let (center, radius) = smallest_circle(&flat).ok_or_else(|| why("it has no size".into()))?;
    Ok(PickedCircle { center, radius, z })
}

/// A picked edge or sketch line seen along the tool, end to end, and the Z of its two ends.
pub(super) struct Piece {
    pub segs: Vec<Seg2>,
    ends: [[f64; 3]; 2],
    pub z: [f64; 2],
}

/// Edge `index` of `b` as a piece: a line or an arc exactly, another as lines within [`FINE`]. `None` for
/// one seen on end. `reference` is what a refusal calls it. `q` reads `b`: made once for all its edges, since
/// making it reads the whole body.
pub(super) fn edge_seen(b: &ModelBody, q: &BodyQuery<'_>, index: usize, reference: &str, frame: &Frame) -> Result<Option<Piece>, String> {
    let unread = || format!("`{reference}`, an edge its boundary runs along, could not be read");
    let points = q.edge_points(index, FINE).ok_or_else(unread)?;
    let points: Vec<[f64; 3]> = points.iter().map(|(_, p)| frame.point_in([p.x, p.y, p.z])).collect();
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return Err(unread()) };
    let z = points.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |z, p| [z[0].min(p[2]), z[1].max(p[2])]);
    let mut flat: Vec<Vec2> = points.iter().map(|p| Vec2::new(p[0], p[1])).collect();
    flat.dedup_by(|a, b| a.dist(*b) <= ON_END);
    if flat.len() < 2 {
        return Ok(None);
    }
    let lines = || flat.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] }).collect();
    let segs = level_edge(frame, b, index, reference).map_or_else(|_| lines(), |s| vec![s]);
    Ok(Some(Piece { segs, ends: [*first, *last], z }))
}

/// The picked edges as pieces ([`edge_seen`]), one picked twice there once.
fn edges_seen(st: &ModelState, machined: &[String], edges: &[String], frame: &Frame) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut had: Vec<(String, usize)> = Vec::new();
    for reference in edges {
        let (b, index) = locate(st, machined, reference, RefKind::Edge)?;
        let this = (b.name.clone(), index);
        if had.contains(&this) {
            continue;
        }
        had.push(this);
        pieces.extend(edge_seen(b, &BodyQuery::of(&b.body), index, reference, frame)?);
    }
    if pieces.is_empty() {
        return Err("no edge is picked for its boundary to run along".into());
    }
    Ok(pieces)
}

/// The picked sketch lines as pieces.
fn lines_seen(st: &ModelState, picks: &[SketchCurves], frame: &Frame) -> Result<Vec<Piece>, String> {
    let (paths, left) = super::manufacture_trace::sketch_paths(st, frame, picks);
    if let Some((what, why)) = left.first() {
        return Err(format!("its boundary can't follow {what}: {why}"));
    }
    // Every picked sketch lies level: its height is its origin's.
    let level: Vec<f64> =
        picks.iter().filter_map(|p| st.sketch(p.sketch)).map(|s| frame.point_in([s.plane.origin.x, s.plane.origin.y, s.plane.origin.z])[2]).collect();
    let z = level.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |z, v| [z[0].min(*v), z[1].max(*v)]);
    let mut pieces = Vec::new();
    for segs in paths {
        let (Some(first), Some(last)) = (segs.first().map(Seg2::start), segs.last().map(Seg2::end)) else { continue };
        pieces.push(Piece { segs, ends: [[first.x, first.y, z[1]], [last.x, last.y, z[1]]], z });
    }
    if pieces.is_empty() {
        return Err("the sketch picked for its boundary has no lines".into());
    }
    Ok(pieces)
}

/// The closed loops `pieces` make seen along the tool, moved out by `offset`.
fn looped(pieces: Vec<Piece>, offset: f64, stop: Stop) -> Result<AsCut, NotMade> {
    let z = pieces.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |z, p| [z[0].min(p.z[0]), z[1].max(p.z[1])]);
    let lines: usize = pieces.iter().map(|p| p.segs.len()).sum();
    if lines > MAX_REGION_LINES {
        return Err(format!("its boundary has over {MAX_REGION_LINES} lines").into());
    }
    let (regions, _) = nested(&areas_of(pieces)?).map_err(|e| format!("its boundary can't be used: {e}"))?;
    let cant = |e: String| format!("its boundary can't be used: {e}");
    let flag = stop.flag().map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
    let moved = offset::offset_regions_until(&Solidcore, &regions, offset, flag).map_err(|e| cant(e.to_string()))?;
    let loops = drawn(&moved, FINE).ok_or_else(|| cant("a curve of it can't be read".into()))?;
    if loops.is_empty() {
        return Err("its boundary is moved in so far that nothing is left inside it: make its offset larger".to_string().into());
    }
    check_region(&loops).map_err(|e| cant(e.to_string()))?;
    Ok(AsCut { loops, z })
}

/// The closed loops `pieces` make seen along the tool, counterclockwise, each with the lines it is read as.
pub(super) fn areas_of(pieces: Vec<Piece>) -> Result<Vec<(Loop2, Vec<[f64; 2]>)>, NotMade> {
    let mut loops: Vec<(Loop2, Vec<[f64; 2]>)> = Vec::new();
    for segs in closed_loops(pieces)? {
        let unread = || "a curve of its boundary can't be read".to_string();
        let mut found = Loop2 { segs };
        let mut points = as_lines(&found, FINE).ok_or_else(unread)?;
        if area2(&points) < 0.0 {
            found.segs = found.segs.iter().rev().map(seg_reversed).collect::<Option<_>>().ok_or_else(unread)?;
            points = as_lines(&found, FINE).ok_or_else(unread)?;
        }
        // One that runs out and back along itself holds nothing: the wall between two level edges.
        if points.len() >= 3 && area2(&points) > MEET * MEET {
            loops.push((found, points));
        }
    }
    Ok(loops)
}

/// Whether every one of `a` lies on `b`, as near as ends meet.
fn runs_along(a: &[Seg2], b: &[Seg2]) -> bool {
    let on = |p: Vec2| b.iter().any(|s| s.distance_to(p) <= MEET);
    a.iter().all(|s| on(s.start()) && on(s.point_at(0.5)) && on(s.end()))
}

/// `pieces` joined end to end into closed loops. Refused with its place where one is open.
fn closed_loops(pieces: Vec<Piece>) -> Result<Vec<Vec<Seg2>>, NotMade> {
    let flat = |p: [f64; 3]| Vec2::new(p[0], p[1]);
    // The ends that meet are one place.
    let mut places: Vec<[f64; 3]> = Vec::new();
    let mut runs: Vec<Option<([usize; 2], Vec<Seg2>)>> = Vec::new();
    for piece in pieces {
        let at = piece.ends.map(|end| {
            let i = places.iter().position(|p| flat(*p).dist(flat(end)) <= MEET).unwrap_or(places.len());
            if i == places.len() {
                places.push(end);
            }
            i
        });
        // The top and the bottom edge of an upright wall are one line seen from here.
        let same = |(ends, segs): &([usize; 2], Vec<Seg2>)| (*ends == at || *ends == [at[1], at[0]]) && runs_along(&piece.segs, segs);
        if !runs.iter().flatten().any(same) {
            runs.push(Some((at, piece.segs)));
        }
    }
    // A place an odd number of pieces end at is an open end: the two nearest each other are the gap.
    let mut ending = vec![0usize; places.len()];
    for i in runs.iter().flatten().flat_map(|(ends, _)| ends) {
        if let Some(n) = ending.get_mut(*i) {
            *n += 1;
        }
    }
    let open: Vec<[f64; 3]> = places.iter().zip(&ending).filter(|(_, n)| **n % 2 == 1).map(|(p, _)| *p).collect();
    let pairs = open.iter().enumerate().flat_map(|(i, a)| open.iter().skip(i + 1).map(move |b| [*a, *b]));
    if let Some(gap) = pairs.min_by(|a, b| flat(a[0]).dist(flat(a[1])).total_cmp(&flat(b[0]).dist(flat(b[1])))) {
        return Err(NotMade { why: "what is picked for its boundary doesn't close into a loop: a piece is missing".into(), gap: Some(gap) });
    }
    // Every place has a way out for each way in, so a walk only ends by closing a loop.
    let mut loops = Vec::new();
    while let Some(first) = runs.iter_mut().find_map(Option::take) {
        let mut walk = vec![first];
        while let Some(&([_, at], _)) = walk.last() {
            if let Some(from) = walk.iter().position(|(ends, _)| ends[0] == at) {
                loops.push(walk.split_off(from).into_iter().flat_map(|(_, segs)| segs).collect());
                continue;
            }
            let Some(next) = runs.iter_mut().find(|r| r.as_ref().is_some_and(|(ends, _)| ends.contains(&at))).and_then(Option::take) else {
                return Err("what is picked for its boundary doesn't close into a loop".to_string().into());
            };
            let ([a, b], segs) = next;
            walk.push(if a == at {
                ([a, b], segs)
            } else {
                let turned = segs.iter().rev().map(seg_reversed).collect::<Option<_>>();
                ([b, a], turned.ok_or_else(|| "a curve of its boundary can't be read".to_string())?)
            });
        }
    }
    Ok(loops)
}

/// The box round what is picked, before its sides are moved.
fn round_picked(st: &ModelState, machined: &[String], around: &BoundaryAround, frame: &Frame) -> Result<PickedBox, String> {
    let read = read_around(st, machined, around)?;
    let mut all: Option<PickedBox> = None;
    for body in &read {
        let b = seen_box(body, frame).map_err(|why| format!("the box round what is picked can't be read: {why}"))?;
        all =
            Some(all.map_or(b, |a| PickedBox {
                min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
            }));
    }
    all.ok_or_else(|| "nothing is picked for its box to go round".to_string())
}

/// `rect` with its sides moved out by `offsets` (X-, X+, Y-, Y+; less than 0: in), as the region the
/// tool is held in. Refused where nothing is left between two sides: never the whole part instead.
fn moved_out(rect: PickedBox, offsets: [f64; 4]) -> Result<Vec<Vec<[f64; 2]>>, String> {
    let [left, right, front, back] = offsets;
    let (min, max) = ([rect.min[0] - left, rect.min[1] - front], [rect.max[0] + right, rect.max[1] + back]);
    if !(min[0] < max[0] && min[1] < max[1]) {
        return Err("its box is moved in so far that nothing is left inside it: make its offsets larger".into());
    }
    Ok(vec![vec![[min[0], min[1]], [max[0], min[1]], [max[0], max[1]], [min[0], max[1]]]])
}

/// The outer outlines of `faces` seen along the tool axis, grown by `grow`, as the region the tool is held
/// in. `bound`: how far their facets may stand off them.
pub(super) fn outline_of(
    st: &ModelState,
    machined: &[String],
    faces: &[String],
    frame: &Frame,
    bound: f64,
    grow: f64,
    stop: Stop,
) -> Result<Boundary3d, String> {
    let why = |e: String| format!("the outline of the faces picked for its boundary can't be read: {e}");
    let sheets = faces_alone(st, machined, faces)?;
    let bodies: Vec<(&Body, Vec<usize>)> = sheets.iter().map(|b| (b, Vec::new())).collect();
    let seen = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| why(e.to_string()))?;
    let (facets, bare, _) = super::manufacture_surface::facets_of(&bodies, &seen, bound, None).map_err(why)?;
    if !bare.is_empty() {
        return Err(why(format!("{} of them could not be turned into facets", bare.len())));
    }
    let loops = solidcraft_cam_surface::silhouette::outline(&facets, grow, stop).map_err(|e| e.to_string())?;
    if loops.is_empty() {
        return Err("the faces picked for its boundary have no outline seen along the tool".into());
    }
    Ok(Boundary3d::Region { loops })
}

/// The faces `picked`, each body's as a body of their own.
fn faces_alone(st: &ModelState, machined: &[String], picked: &[String]) -> Result<Vec<Body>, String> {
    let mut on: Vec<(&ModelBody, Vec<Vec3>)> = Vec::new();
    for reference in picked {
        let (b, face) = locate(st, machined, reference, RefKind::Face)?;
        let names = solidcraft_doc::naming::face_names(b);
        let name = names.get(face).ok_or_else(|| format!("`{reference}` has no name on its body"))?;
        let at = solidcraft_doc::naming::named_face_point(st, Some(&b.name), name)?;
        match on.iter_mut().find(|(o, _)| o.name == b.name) {
            Some((_, points)) => points.push(at),
            None => on.push((b, vec![at])),
        }
    }
    on.iter().map(|(b, at)| solidcraft_kernel::copy_faces(&b.body, at).map_err(|e| e.to_string())).collect()
}

/// The exact box of `body` seen in `frame`.
fn seen_box(body: &Body, frame: &Frame) -> Result<PickedBox, String> {
    let t = frame.point_in([0.0; 3]);
    let m = [
        [frame.x[0], frame.y[0], frame.z[0], 0.0],
        [frame.x[1], frame.y[1], frame.z[1], 0.0],
        [frame.x[2], frame.y[2], frame.z[2], 0.0],
        [t[0], t[1], t[2], 1.0],
    ];
    let b = solidcraft_kernel::transform_matrix(body, m).and_then(|b| b.exact_bounds()).map_err(|e| e.to_string())?;
    Ok(PickedBox { min: [b.min.x, b.min.y, b.min.z], max: [b.max.x, b.max.y, b.max.z] })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use solidcraft_doc::manufacture::model::{Wcs, WorkOffset};
    use solidcraft_kernel::FaceSurface;

    use super::super::manufacture_toolpath::tests::{plate, run};
    use super::*;

    /// Not stopped.
    static GOING: AtomicBool = AtomicBool::new(false);

    #[test]
    fn a_box_goes_round_what_is_picked_and_each_side_moves_by_itself() {
        let (mut s, setup) = plate();
        run(&mut s, "solid.box", json!({"length": 30, "width": 20, "height": 10, "corner": [100, 0, 0], "operation": "new", "body_name": "Block"}));
        run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 6, "base": [200, 50, 0], "operation": "new", "body_name": "Pin"}));
        let st = s.model.state();
        let names = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        let around = |a: BoundaryAround, frame: &Frame| round_picked(&st, &names(&["Block"]), &a, frame);
        let near = |r: PickedBox, want: [f64; 4]| {
            let got = [r.min[0], r.max[0], r.min[1], r.max[1]];
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6), "{got:?}, not {want:?}");
        };
        let level = Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 };
        let flat = Frame::of_wcs(&level).unwrap();
        let rect = around(BoundaryAround::Part, &flat).unwrap();
        near(rect, [100.0, 130.0, 0.0, 20.0]);
        assert!(rect.min[2].abs() < 1e-6 && (rect.max[2] - 10.0).abs() < 1e-6, "{rect:?}");
        let zero = Frame::of_wcs(&s.doc.manufacture.setup(&setup).unwrap().wcs).unwrap();
        let block = BoundaryAround::Bodies { bodies: names(&["Block"]) };
        let read = boundary_read(&s, &setup, None, None).unwrap();
        assert_eq!(read.picked_box(&block), around(block.clone(), &zero));
        assert!(boundary_read(&s, "none", None, None).is_err());
        near(around(BoundaryAround::Bodies { bodies: names(&["Block", "Pin"]) }, &flat).unwrap(), [100.0, 204.0, 0.0, 54.0]);
        assert!(around(BoundaryAround::Bodies { bodies: names(&["Gone"]) }, &flat).unwrap_err().contains("Gone"));
        // A round wall by itself, and one end face of the block: as wide as they are, no wider.
        let on = |body: &str, keep: &dyn Fn(&FaceSurface) -> bool| {
            let b = st.body(body).unwrap();
            let all = solidcraft_doc::naming::face_names(b);
            let kept = (0..all.len()).filter(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| keep(&f)));
            let faces: Vec<String> = kept.map(|i| format!("{body}::{}", all[i])).collect();
            assert!(!faces.is_empty(), "no such face on {body}");
            BoundaryAround::Faces { faces }
        };
        near(around(on("Pin", &|f| matches!(f, FaceSurface::Cylinder { .. })), &flat).unwrap(), [196.0, 204.0, 46.0, 54.0]);
        let end = |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.x.abs() > 0.99 && (point.x - 130.0).abs() < 1e-6);
        near(around(on("Block", &end), &flat).unwrap(), [130.0, 130.0, 0.0, 20.0]);
        // Seen from the side, X as before and up for Y.
        let side = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
        near(around(BoundaryAround::Part, &side).unwrap(), [100.0, 130.0, 0.0, 10.0]);
        // Each side by its own offset; nothing left is refused.
        let loops = moved_out(rect, [1.0, 2.0, 3.0, -4.0]).unwrap();
        assert_eq!(loops.len(), 1);
        let corner = |k: usize| [loops[0][k][0], loops[0][k][1], 0.0];
        near(PickedBox { min: corner(0), max: corner(2) }, [99.0, 132.0, -3.0, 16.0]);
        assert!(moved_out(rect, [0.0, 0.0, -10.0, -10.0]).unwrap_err().contains("nothing is left"));
    }

    /// How wide and how large `made`'s loops are: X-, X+, Y-, Y+, and the area they hold.
    fn size(made: &AsCut) -> ([f64; 4], f64) {
        let all = || made.loops.iter().flatten();
        let end = |k: usize, f: fn(f64, f64) -> f64, from: f64| all().map(|p| p[k]).fold(from, f);
        let across = [end(0, f64::min, f64::MAX), end(0, f64::max, f64::MIN), end(1, f64::min, f64::MAX), end(1, f64::max, f64::MIN)];
        (across, 0.5 * made.loops.iter().map(|l| area2(l)).sum::<f64>())
    }

    fn check(made: &AsCut, across: [f64; 4], area: f64) {
        let got = size(made);
        assert!(got.0.iter().zip(across).all(|(g, w)| (g - w).abs() < 0.006), "{:?}, not {across:?}", got.0);
        assert!((got.1 - area).abs() < 0.002 * area, "holds {}, not {area}", got.1);
    }

    #[test]
    fn a_circle_goes_round_what_is_picked_and_grows_by_its_offset() {
        use std::f64::consts::PI;
        let (mut s, setup) = plate();
        run(&mut s, "solid.box", json!({"length": 30, "width": 40, "height": 10, "corner": [100, 0, 0], "operation": "new", "body_name": "Block"}));
        run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 6, "base": [200, 50, 0], "operation": "new", "body_name": "Pin"}));
        let read = boundary_read(&s, &setup, None, None).unwrap();
        let round = |body: &str| BoundaryAround::Bodies { bodies: vec![body.to_string()] };
        let block = read.picked_circle(&round("Block"), &GOING).unwrap();
        assert!((block.radius - 25.0).abs() < 1e-6 && (block.z[1] - block.z[0] - 10.0).abs() < 1e-6, "{block:?}");
        let pin = read.picked_circle(&round("Pin"), &GOING).unwrap();
        assert!((pin.radius - 4.0).abs() < FINE_ROUND, "{pin:?}");
        assert!((pin.center[0] - block.center[0] - 85.0).abs() < 0.02 && (pin.center[1] - block.center[1] - 30.0).abs() < 0.02, "{pin:?}");
        let cut = |around: BoundaryAround, offset: f64| read.as_cut(&Boundary3d::Circle { around, offset }, &GOING);
        for offset in [0.0, 5.0, -5.0] {
            let (c, r) = (block.center, 25.0 + offset);
            check(&cut(round("Block"), offset).unwrap(), [c[0] - r, c[0] + r, c[1] - r, c[1] + r], PI * r * r);
        }
        assert!(cut(round("Block"), -25.0).unwrap_err().why.contains("nothing is left"));
        let stopped = read.as_cut(&Boundary3d::Circle { around: round("Pin"), offset: 0.0 }, &AtomicBool::new(true));
        assert!(stopped.is_err_and(|no| no.gap.is_none()));
        assert!(cut(round("Gone"), 0.0).unwrap_err().why.contains("Gone"));
    }

    #[test]
    fn a_chain_of_edges_moves_out_and_in_and_an_open_one_says_where() {
        use std::f64::consts::PI;
        let (mut s, setup) = plate();
        run(&mut s, "solid.box", json!({"length": 30, "width": 20, "height": 10, "corner": [100, 0, 0], "operation": "new", "body_name": "Block"}));
        run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 30, "base": [110, 10, -5], "operation": "cut", "targets": ["Block"]}));
        let read = boundary_read(&s, &setup, None, None).unwrap();
        let edges = |on: &dyn Fn(&Vec3) -> bool| -> Vec<String> {
            let st = s.model.state();
            let b = st.body("Block").unwrap();
            let names = solidcraft_doc::naming::edge_names(b);
            let all = b.body.edge_faces_and_points();
            (0..names.len()).filter(|i| all[*i].1.iter().all(on)).map(|i| format!("Block::{}", names[i])).collect()
        };
        let top = edges(&|p| (p.z - 10.0).abs() < 1e-9);
        let rim = edges(&|p| (p.z - 10.0).abs() < 1e-9 && p.x > 100.5 && p.x < 129.5 && p.y > 0.5 && p.y < 19.5);
        let sides: Vec<String> = top.iter().filter(|e| !rim.contains(e)).cloned().collect();
        assert!(sides.len() == 4 && !rim.is_empty(), "{sides:?} {rim:?}");
        let zero = read.picked_box(&BoundaryAround::Bodies { bodies: vec!["Block".into()] }).unwrap();
        let (x, y) = (zero.min[0], zero.min[1]);
        let cut = |edges: &[String], offset: f64| read.as_cut(&Boundary3d::Chain { edges: edges.to_vec(), offset }, &GOING);
        let made = cut(&sides, 0.0).unwrap();
        check(&made, [x, x + 30.0, y, y + 20.0], 600.0);
        assert!((made.z[0] - zero.max[2]).abs() < 1e-6 && (made.z[1] - zero.max[2]).abs() < 1e-6, "{:?}", made.z);
        check(&cut(&sides, -3.0).unwrap(), [x + 3.0, x + 27.0, y + 3.0, y + 17.0], 24.0 * 14.0);
        // Out: its corners round, and the island smaller, till it is gone.
        check(&cut(&sides, 2.0).unwrap(), [x - 2.0, x + 32.0, y - 2.0, y + 22.0], 600.0 + 200.0 + PI * 4.0);
        let made = cut(&top, 1.0).unwrap();
        assert_eq!(made.loops.len(), 2);
        check(&made, [x - 1.0, x + 31.0, y - 1.0, y + 21.0], 600.0 + 100.0 + PI - PI * 9.0);
        assert_eq!(cut(&top, 5.0).unwrap().loops.len(), 1, "the island is still there");
        // Moved in till the island reaches past the outside: it cuts into what is left.
        let made = cut(&top, -4.0).unwrap();
        assert!(size(&made).1 < 22.0 * 12.0 - 0.5 * PI * 64.0, "{:?}", size(&made));
        assert!(cut(&sides, -10.5).unwrap_err().why.contains("nothing is left"));
        // Both level edges of each side and the upright ones between them: the same loop.
        check(&cut(&edges(&|p| p.x < 100.5 || p.x > 129.5 || p.y < 0.5 || p.y > 19.5), 0.0).unwrap(), [x, x + 30.0, y, y + 20.0], 600.0);
        // One side missing: said, with its two ends.
        for k in 0..4 {
            let mut open = sides.clone();
            open.remove(k);
            let no = cut(&open, 0.0).unwrap_err();
            let [a, b] = no.gap.expect("where it is open");
            let far = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
            assert!((far - 30.0).abs() < 1e-6 || (far - 20.0).abs() < 1e-6, "{a:?} to {b:?}");
            assert!((a[2] - zero.max[2]).abs() < 1e-6, "{a:?}");
        }
        assert!(cut(&["Block::none".into()], 0.0).is_err());
    }

    #[test]
    fn a_sketch_with_a_loop_in_a_loop_is_held_between_them() {
        use std::f64::consts::PI;
        let (mut s, setup) = plate();
        run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Held"}));
        run(&mut s, "sketch.line", json!({"points": [[0, 0], [30, 0], [30, 20], [0, 20], [0, 0]]}));
        run(&mut s, "sketch.circle.center", json!({"center": [15, 10], "radius": 5}));
        run(&mut s, "sketch.finish", json!({}));
        let sketch = s.world_state().unwrap().sketches.last().unwrap().feature;
        let picks = |curves: Vec<String>| vec![SketchCurves { sketch, curves }];
        let cut = |s: &Session, curves: Vec<String>, offset: f64| {
            boundary_read(s, &setup, None, None).unwrap().as_cut(&Boundary3d::Sketch { sketch_curves: picks(curves), offset }, &GOING)
        };
        let made = cut(&s, Vec::new(), 1.0).unwrap();
        assert_eq!(made.loops.len(), 2);
        assert!((size(&made).1 - (700.0 + PI - PI * 16.0)).abs() < 1.0, "{:?}", size(&made));
        // One line of it by itself is open.
        let line = {
            let st = s.world_state().unwrap();
            let curves = &st.sketch(sketch).unwrap().sketch.curves;
            curves.first().unwrap().id.clone()
        };
        assert!(cut(&s, vec![line], 0.0).unwrap_err().gap.is_some());
        // A text picked as a whole is read as its letters' outlines: an O is a ring.
        run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Letter"}));
        run(&mut s, "sketch.text", json!({"text": "O", "at": [0, 0], "height": 10}));
        run(&mut s, "sketch.finish", json!({}));
        let (letter, link) = {
            let st = s.world_state().unwrap();
            let found = st.sketches.last().unwrap();
            (found.feature, found.sketch.curves.iter().find_map(|c| c.link.clone()).unwrap())
        };
        let ring = Boundary3d::Sketch { sketch_curves: vec![SketchCurves { sketch: letter, curves: vec![link] }], offset: 0.0 };
        assert_eq!(boundary_read(&s, &setup, None, None).unwrap().as_cut(&ring, &GOING).unwrap().loops.len(), 2);
        run(&mut s, "sketch.create", json!({"plane": "XZ", "name": "Up"}));
        run(&mut s, "sketch.circle.center", json!({"center": [15, 10], "radius": 5}));
        run(&mut s, "sketch.finish", json!({}));
        let up = s.world_state().unwrap().sketches.last().unwrap().feature;
        let standing = Boundary3d::Sketch { sketch_curves: vec![SketchCurves { sketch: up, curves: Vec::new() }], offset: 0.0 };
        assert!(boundary_read(&s, &setup, None, None).unwrap().as_cut(&standing, &GOING).unwrap_err().why.contains("right angles"));
    }
}
