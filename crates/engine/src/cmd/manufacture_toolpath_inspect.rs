//! `cam.toolpath.inspect`: one picked move of an operation's toolpath, with its feed, its pass and
//! the tool's clearance from the part along it: the tool's own shape (cam-sim's `check_part`,
//! the flutes grown by the stock to leave) against the part bodies' exact faces (cam-part), never
//! their meshes and never just the tip's path.
//! A click on a drawn toolpath in the view asks this; a whole pass or the whole toolpath is
//! picked from the ranges it gives.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use solidcraft_cam_part::{FacetSolid, PartSolid};
use solidcraft_cam_sim::{Obstacle, ObstacleError, PartCheckOptions, check_part};
use solidcraft_doc::manufacture::model::{MoveKind, Operation, Tool, Toolpath};
use solidcraft_kernel::Body;
use solidcraft_kernel_api::Vec3;

use super::CommandSpec;
use super::manufacture_part_check::{FACET_SHARE, Framed, in_its_plane, stock_to_leave};
use super::manufacture_same_part::same_part;
use super::manufacture_toolpath::{Frame, current_toolpath, toolpath_frame};
use crate::params::bad;
use crate::schema::manufacture_toolpath_edit::{InspectParams, InspectResult, PartDistance};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const INSPECT: TypedContract<InspectParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.toolpath.inspect", "Inspect Toolpath Move", crate::checked!("cam.toolpath.inspect", inspect))
    .icon("measure")
    .contract(&INSPECT)
    .output(output_schema_for::<InspectResult>)
    .noundo()
    .read_only()
    .params("operation: id; move: index; part?: bool (default true) → kind, feed, start, end, pass, pass_moves, moves, part: {clearance (tool shape grown by the stock to leave, to exact faces; negative = into the part), resolution, at_least, radial_stock, axial_stock}, part_error?")];

/// Clearances further out than this are given as "at least this", mm: the part's exact faces are
/// read this near (cam-part's own reach), its box further out.
const CLEARANCE_LIMIT: f64 = solidcraft_cam_part::EXACT_WITHIN;

/// The most work the command's own measure takes, on the thread that asked: some seconds, after which
/// it says the move takes too long to check. Counted, never timed ([`PartCheckOptions::most_work`]).
const WORK_WAITED_FOR: u64 = 200_000;

/// And the measure of a pick, beside the window: a minute or two.
const WORK_BESIDE: u64 = 3_000_000;

/// The move's own start and end in the toolpath's frame: where the tool was before it and where
/// it goes (a cycle: from its R plane down to the hole's bottom).
fn ends(t: &Toolpath, i: usize) -> Option<([f64; 3], [f64; 3])> {
    let m = t.moves.get(i)?;
    let before = t.moves[..i].iter().rev().find(|p| !p.kind.is_marker()).map_or(m.to, |p| p.to);
    Some(match &m.kind {
        MoveKind::Cycle { depth, retract, .. } => {
            let a = m.axis;
            let n = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let a = if n.is_finite() && n > 0.0 { [a[0] / n, a[1] / n, a[2] / n] } else { [0.0, 0.0, 1.0] };
            ([m.to[0], m.to[1], *retract], [m.to[0] - a[0] * depth, m.to[1] - a[1] * depth, m.to[2] - a[2] * depth])
        }
        _ => (before, m.to),
    })
}

/// A measured clearance (`None`: the setup names no part body), or why it could not be measured.
pub type Clearance = std::result::Result<Option<PartDistance>, String>;

/// The part bodies `names` in `st`, or the first one the design no longer has.
fn part_bodies(st: &solidcraft_doc::ModelState, names: &[String]) -> std::result::Result<Vec<Body>, String> {
    names.iter().map(|n| st.body(n).map(|b| b.body.clone()).ok_or_else(|| format!("the part body {n:?} is not in the design"))).collect()
}

/// The tool's clearance from the part bodies along move `i` of `t` (the toolpath's frame placed in
/// the design by `frame`).
pub(crate) fn clearance(
    st: &solidcraft_doc::ModelState,
    bodies: &[String],
    frame: Frame,
    op: &Operation,
    tool: &Tool,
    t: &Toolpath,
    i: usize,
) -> Clearance {
    clearance_of(part_bodies(st, bodies)?, frame, op, tool, t, i, WORK_WAITED_FOR, &AtomicBool::new(false))
}

/// An obstacle that stops answering once `stop` is set, so a measure nobody waits for any more
/// (the pick was replaced) ends at its next question instead of running on.
struct Stoppable<'a> {
    inner: &'a dyn Obstacle,
    stop: &'a AtomicBool,
}

impl Stoppable<'_> {
    fn go(&self) -> std::result::Result<(), ObstacleError> {
        if self.stop.load(Ordering::Relaxed) { Err(ObstacleError::Failed("stopped: the pick was replaced".into())) } else { Ok(()) }
    }
}

impl Obstacle for Stoppable<'_> {
    fn signed_distance(&self, p: Vec3) -> std::result::Result<f64, ObstacleError> {
        self.go()?;
        self.inner.signed_distance(p)
    }

    fn signed_distance_over(&self, p: Vec3, want: f64) -> std::result::Result<f64, ObstacleError> {
        self.go()?;
        self.inner.signed_distance_over(p, want)
    }

    fn signed_distances(&self, points: &[Vec3]) -> std::result::Result<Vec<f64>, ObstacleError> {
        self.go()?;
        self.inner.signed_distances(points)
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        self.inner.bounds()
    }

    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<std::result::Result<f64, ObstacleError>> {
        if let Err(e) = self.go() {
            return Some(Err(e));
        }
        self.inner.min_over_disc(center, normal, radius)
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<std::result::Result<(f64, f64), ObstacleError>> {
        if let Err(e) = self.go() {
            return Some(Err(e));
        }
        self.inner.box_bounds(min, max)
    }

    fn corner_radius_cut(&self, tip: Vec3, axis: Vec3, radius: f64, corner: f64, depth: f64) -> Option<f64> {
        self.inner.corner_radius_cut(tip, axis, radius, corner, depth)
    }

    fn words_at(&self, p: Vec3) -> Option<String> {
        self.inner.words_at(p)
    }

    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<std::result::Result<bool, ObstacleError>> {
        if let Err(e) = self.go() {
            return Some(Err(e));
        }
        self.inner.misses_cylinder(base, axis, h0, h1, radius)
    }

    fn holds_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<(f64, f64)> {
        self.inner.holds_cylinder(base, axis, h0, h1, radius)
    }
}

/// The part as a pick measures it, and how far under the true distance it can read, mm.
struct MeasuredPart {
    solid: Box<dyn Obstacle + Send + Sync>,
    reads_low: f64,
}

/// The part measured last and the bodies it was made of, so that the next pick on it doesn't
/// make its facets again. One part only.
static LAST_PART: Mutex<Option<(Vec<Body>, Arc<MeasuredPart>)>> = Mutex::new(None);

/// `bodies` on their facets, as Simulate reads a part, the exact faces asked only at a touch: on
/// the exact faces alone a tool along a 40 x 20 mm pocket's wall was minutes to measure. Bodies
/// whose facets do not close are measured exactly.
fn measured_part(bodies: Vec<Body>, tolerance: f64) -> std::result::Result<Arc<MeasuredPart>, String> {
    // A second pick waits here for the first one's facets instead of making its own.
    let mut last = LAST_PART.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((of, part)) = &*last
        && of.len() == bodies.len()
        && of.iter().zip(&bodies).all(|(a, b)| same_part(a, b))
    {
        return Ok(part.clone());
    }
    // Let go first: two parts are never held at once.
    *last = None;
    let exact = PartSolid::new(bodies.clone()).map_err(|e| format!("the part's faces: {e}"))?.with_exact_within(CLEARANCE_LIMIT);
    let part = Arc::new(match FacetSolid::from_part(exact, tolerance * FACET_SHARE, tolerance) {
        Ok(facets) => MeasuredPart { reads_low: facets.proud(), solid: Box::new(facets) },
        Err((exact, _why)) => MeasuredPart { solid: exact, reads_low: 0.0 },
    });
    *last = Some((bodies, part.clone()));
    Ok(part)
}

/// Lets go of the part measured last: a design was closed, whose bodies it holds, or the computer
/// is nearly out of memory. Never waits: one being made now stays.
pub(super) fn let_go_part() {
    if let Ok(mut last) = LAST_PART.try_lock() {
        *last = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn clearance_of(
    bodies: Vec<Body>,
    frame: Frame,
    op: &Operation,
    tool: &Tool,
    t: &Toolpath,
    i: usize,
    most_work: u64,
    stop: &AtomicBool,
) -> Clearance {
    let m = t.moves.get(i).ok_or_else(|| format!("the toolpath has no move {i}"))?;
    if bodies.is_empty() {
        return Ok(None);
    }
    // A probing cycle goes to the part on purpose: a distance from it would read as a touch.
    if matches!(m.kind, MoveKind::Probe { .. }) {
        return Err("a probing cycle touches the part on purpose: its distance from the part is not measured".into());
    }
    // Also asked here: a move far from the part may never ask the part anything.
    if stop.load(Ordering::Relaxed) {
        return Err("stopped: the pick was replaced".into());
    }
    let (radial, axial) = stock_to_leave(op);
    let options = PartCheckOptions {
        radial_stock_to_leave: radial,
        axial_stock_to_leave: axial,
        clearance_limit: CLEARANCE_LIMIT,
        least_alone: true,
        most_work,
        ..PartCheckOptions::default()
    };
    let part = measured_part(bodies, options.tolerance)?;
    // Making it is not heard by a stop: the next pick on the part uses it.
    if stop.load(Ordering::Relaxed) {
        return Err("stopped: the pick was replaced".into());
    }
    let framed = Framed { inner: &*part.solid, frame };
    let placed = Stoppable { inner: &framed, stop };
    // The move alone, from where the tool was before it. A straight move that goes nowhere (the
    // toolpath's first, say) is the tool standing at its end: measured from a micron along its
    // axis, as the check skips a span of no length.
    let before = t.moves[..i].iter().rev().find(|p| !p.kind.is_marker()).map(|p| p.to);
    let straight = matches!(m.kind, MoveKind::Rapid | MoveKind::Linear);
    let before = match before {
        Some(b) if !(straight && b == m.to) => Some(b),
        _ if straight => {
            let a = m.axis;
            let n = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let a = if n.is_finite() && n > 0.0 { [a[0] / n, a[1] / n, a[2] / n] } else { [0.0, 0.0, 1.0] };
            Some([m.to[0] + a[0] * 1e-3, m.to[1] + a[1] * 1e-3, m.to[2] + a[2] * 1e-3])
        }
        other => other,
    };
    let one = Toolpath { moves: vec![m.clone()], findings: Vec::new(), ..in_its_plane(t).into_owned() };
    let options = PartCheckOptions { start: before, ..options };
    let report = check_part(&one, tool, Some(&placed as &dyn Obstacle), None, &options).map_err(|e| e.to_string())?;
    // A move the check could not follow, or where the part could not answer, has no clearance
    // to give: the poses that were measured would read as the whole move's.
    if let Some(l) = report.left_out.first() {
        return Err(format!("this move could not be checked: {}", l.why));
    }
    // Nor has one where which side of the part the tool is on can't be told.
    if report.unsure.is_some() {
        return Err("this move could not be checked: the part can't tell which side of it the tool is on, right beside a corner its file states loosely".into());
    }
    let c = report.min_clearance.first().copied().flatten().ok_or_else(|| "the check found no position of the tool on this move".to_string())?;
    // Between two poses checked a point of the tool travels at most `pose_step`, so the clearance
    // there is at most half that below the nearer pose's; on facets it can read low by theirs. (A
    // pose shown to come no nearer than another was is shown it to the tolerance both ways.)
    let resolution = (options.resolution + 2.0 * options.tolerance + options.pose_step / 2.0).max(part.reads_low);
    // check_part grows the flutes by the stock on feed moves only.
    let (radial_stock, axial_stock) = if matches!(m.kind, MoveKind::Rapid) { (0.0, 0.0) } else { (radial, axial) };
    Ok(Some(PartDistance { clearance: c, resolution, at_least: c >= CLEARANCE_LIMIT, radial_stock, axial_stock }))
}

/// The tool's clearance from the part along move `index` of `operation`'s current toolpath, as
/// work that owns what it reads, to run beside the window (`None` when there is nothing to
/// measure: no such move, no toolpath, no tool). The work answers as [`Clearance`]; once `stop`
/// is set it ends early with an error.
pub fn clearance_job(s: &Session, operation: &str, index: usize, stop: Arc<AtomicBool>) -> Option<impl FnOnce() -> Clearance + Send + 'static> {
    let (si, oi) = s.doc.manufacture.find_operation(operation)?;
    let t = current_toolpath(s, operation)?;
    t.moves.get(index)?;
    let setup = &s.doc.manufacture.setups[si];
    let op = setup.operations[oi].clone();
    let tool = s.doc.manufacture.tool(&op.tool)?.clone();
    let st = s.world_state().ok()?;
    let bodies = part_bodies(&st, &setup.part_bodies);
    let frame = toolpath_frame(&Frame::of_wcs(&setup.wcs).ok()?, &t);
    let t = (*t).clone();
    Some(move || clearance_of(bodies?, frame, &op, &tool, &t, index, WORK_BESIDE, &stop))
}

fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.inspect";
    let r: InspectParams = crate::schema::read(CMD, p)?;
    let (si, oi) = s.doc.manufacture.find_operation(&r.operation).ok_or_else(|| bad(CMD, format!("no operation {:?}", r.operation)))?;
    let t = current_toolpath(s, &r.operation)
        .ok_or_else(|| bad(CMD, "this toolpath is not generated or is out of date: generate it first (cam.operation.generate)"))?;
    let m = t.moves.get(r.index).ok_or_else(|| bad(CMD, format!("`move`: the toolpath has {} moves", t.moves.len())))?;
    let setup = &s.doc.manufacture.setups[si];
    let op = &setup.operations[oi];
    let tool = s.doc.manufacture.tool(&op.tool);
    let (start, end) = ends(&t, r.index).unwrap_or((m.to, m.to));
    let kind = match m.kind {
        MoveKind::Rapid => "rapid",
        MoveKind::Linear => "feed",
        MoveKind::Arc { .. } => "arc",
        MoveKind::Cycle { .. } => "cycle",
        MoveKind::TextEngrave { .. } => "engrave",
        MoveKind::Section { .. } => "section",
        MoveKind::ProbeMove => "probe_move",
        MoveKind::Probe { .. } => "probe",
        MoveKind::Compensation { .. } => "compensation",
        MoveKind::Manual { .. } => "manual",
    };
    let ranges = solidcraft_cam_edit::pass_moves(&t);
    let pass = ranges.iter().position(|g| g.contains(&r.index));
    let st = s.world_state()?;
    let wcs = Frame::of_wcs(&setup.wcs).map_err(|e| bad(CMD, e))?;
    let frame = toolpath_frame(&wcs, &t);
    let measured = match (r.part, tool) {
        (Some(false), _) | (_, None) => Ok(None),
        (_, Some(tool)) => clearance(&st, &setup.part_bodies, frame, op, tool, &t, r.index),
    };
    let (part, part_error) = match measured {
        Ok(d) => (d, None),
        Err(why) => (None, Some(why)),
    };
    let out = InspectResult {
        operation: r.operation.clone(),
        name: op.name.clone(),
        tool: op.tool.clone(),
        tool_number: tool.map_or(0, |t| t.number),
        tool_diameter: tool.map_or(0.0, |t| t.diameter),
        index: r.index,
        kind: kind.into(),
        feed: if matches!(m.kind, MoveKind::Rapid) { 0.0 } else { m.feed },
        start,
        end,
        pass,
        pass_moves: pass.and_then(|k| ranges.get(k)).map(|g| [g.start, g.end]),
        moves: t.moves.len(),
        part,
        part_error,
    };
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_toolpath_inspect_tests.rs"]
mod tests;
