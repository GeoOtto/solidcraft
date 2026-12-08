//! SolidCraft CAM: scribing.
//!
//! A scribe operation ([`Strategy::Scribe`]) follows curves an imported file gives on their own
//! (scribe lines) with the tool tip, on the part's surface under them, at a fixed tool axis
//! (`cam-plan/Plan - Imported curves, scribing, PMI and found threads (2026-12-06).md`, piece B):
//!
//! - Each curve is sampled on the curve itself, by the kernel, to a chord tolerance
//!   ([`ScribeCurve`]). Only where it runs is taken from it: its own height is not, so a line
//!   drawn "in the air" over the part lands on the part along the tool axis.
//! - The tool is lowered onto the part's exact faces with `cam-surface` (no mesh), its cutter
//!   taken as raised by the scribe depth ([`scribe_stack`]): where that raised cutter rests, the
//!   real one is `depth` into the surface, and never deeper, on a flat, on a slope and beside a
//!   wall alike. The shank and holder are kept out of the part as they are.
//! - Every cutting move is one `cam-surface` proved clear for that stack, or a part of one.
//! - Where no part lies under the tool's axis the tool is lifted and the stretch is named as a
//!   finding ([`FindingKind::Unreached`]); the rest is still cut (George's rule: a toolpath with
//!   its problem spots named, not a refusal). Nothing at all to cut is the one refusal.
//!
//! Conventions (`crates/cam-model`): millimetres, Z up, tool axis +Z in the toolpath's frame (a
//! setup's WCS or a 3+2 work plane). The toolpath holds rapid and straight feed moves only.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod sample;
mod tool;

pub use tool::scribe_stack;

use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, Operation, OperationKind, Strategy, Tool, Toolpath};
use solidcraft_cam_surface::{Part, Part3d, Piece, Stack, Stop, SurfaceError, path, search};
use solidcraft_kernel_api::Curves;
use solidcraft_kernel_api::record::brep::Curve;

/// The loosest and tightest the surface is followed (mm). In between it is a tenth of the depth,
/// so a shallow scribe is not left noticeably shallower (a followed point is never below the
/// true height, and up to half the tolerance above it).
pub const MAX_TOLERANCE: f64 = 0.01;
pub const MIN_TOLERANCE: f64 = 0.002;
/// The radius of the probe that tells whether the part lies under the tool's axis (mm).
const NEEDLE: f64 = 1e-4;
/// How near the part's edge a cut is ended or begun (mm, along the path).
const EDGE: f64 = 0.005;
/// Curves of one chain whose ends are this near are followed as one path (mm).
const JOIN: f64 = 1e-6;
/// Most tip points one operation may hold.
const MAX_POINTS: usize = 2_000_000;
/// More cuts than this are made in the order given rather than sorted by nearness.
const MAX_SORTED: usize = 4_000;

/// One curve to scribe: an imported curve as the file defines it, with its placement into the
/// toolpath's frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ScribeCurve {
    /// What the operation calls it (`<Import feature id>::<curve name>`), for messages.
    pub reference: String,
    /// Curves with the same number, one after another, are pieces of one chain and are cut
    /// without lifting where they meet.
    pub chain: u64,
    /// The curve where the file defines it.
    pub curve: Curve,
    /// The part of `curve` to follow, min < max, in the curve's own parameter.
    pub interval: [f64; 2],
    /// The file runs it from the interval's min to its max (false: from max to min).
    pub forward: bool,
    /// From the file's frame into the toolpath's (column-major 4×4, millimetres).
    pub placement: [[f64; 4]; 4],
    /// Where it starts, in the toolpath's frame: where a finding about the whole curve is shown
    /// when the curve itself cannot be read.
    pub start: [f64; 3],
}

/// Why no toolpath was made. Every failure is a value; nothing here panics on hostile input.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ScribeError {
    /// The operation's strategy is not a fixed-axis scribe.
    #[error("operation {0:?} is not a scribe operation")]
    NotScribe(String),
    /// A value that is not finite or is out of its range.
    #[error("the {name} {value} is not usable")]
    Parameter { name: &'static str, value: f64 },
    /// A tool that cannot scribe, with the reason.
    #[error("tool {number} ({tool}) can't scribe: {why}")]
    Tool { tool: String, number: u32, why: &'static str },
    /// The part has no face to scribe on.
    #[error("there is no part to scribe on")]
    NoPart,
    /// None of the curves gives any cut, with the reason for the first.
    #[error("nothing to scribe: {why}")]
    NothingToCut { why: String },
    /// More tip points than one operation may hold.
    #[error("the scribe is too long for one operation: split the curves over more operations")]
    TooLong,
    /// The part could not be read for the tool to be lowered onto it.
    #[error("{0}")]
    Surface(SurfaceError),
    /// Stopped on request ([`Stop`]).
    #[error("stopped")]
    Cancelled,
}

impl From<SurfaceError> for ScribeError {
    fn from(e: SurfaceError) -> ScribeError {
        match e {
            SurfaceError::Cancelled => ScribeError::Cancelled,
            other => ScribeError::Surface(other),
        }
    }
}

/// A tip point, and whether the part lies under the tool's axis there.
#[derive(Clone, Copy)]
struct Tip {
    p: [f64; 3],
    on: bool,
}

fn xy_distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn lerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Everything one generation lowers the tool with.
struct Lowering<'a> {
    part: &'a Part3d,
    stack: Stack,
    needle: Stack,
    floor: f64,
    tolerance: f64,
    stop: Stop<'a>,
}

impl Lowering<'_> {
    /// Whether the part lies under the tool's axis at `(x, y)`.
    fn on_part(&self, x: f64, y: f64) -> Result<bool, ScribeError> {
        Ok(search::drop(self.part, &self.needle, x, y, self.tolerance, self.stop)?.z.is_some())
    }

    /// The tip points along `path` (its heights ignored), each marked on or off the part.
    fn follow(&self, path: &[[f64; 3]], budget: &mut usize, trouble: &mut Vec<[f64; 3]>) -> Result<Vec<Tip>, ScribeError> {
        let mut out: Vec<Tip> = Vec::new();
        for w in path.windows(2) {
            let [a, b] = [w[0], w[1]];
            if !(xy_distance(a, b) > 1e-9) {
                continue;
            }
            let followed = path::follow(self.part, &self.stack, [a[0], a[1]], [b[0], b[1]], self.floor, self.tolerance, self.stop)?;
            // A height the shank or holder set, or one that would not settle: the scribe is
            // shallower than asked there (never deeper). One note a stretch is enough.
            trouble.extend(followed.held.first().or(followed.unsettled.first()).filter(|p| p[2] > self.floor));
            let skip = usize::from(!out.is_empty());
            for p in followed.points.iter().skip(skip) {
                *budget = budget.checked_sub(1).ok_or(ScribeError::TooLong)?;
                let on = p[2] > self.floor && self.on_part(p[0], p[1])?;
                out.push(Tip { p: *p, on });
            }
        }
        Ok(out)
    }

    /// The last point still on the part going from `on` (on it) toward `off` (off it), on the
    /// move between them: a part of a move already proved clear, so clear itself.
    fn edge(&self, on: [f64; 3], off: [f64; 3]) -> Result<[f64; 3], ScribeError> {
        let length = xy_distance(on, off);
        if !(length > EDGE) {
            return Ok(on);
        }
        let (mut near, mut far) = (0.0, 1.0);
        while (far - near) * length > EDGE {
            let mid = 0.5 * (near + far);
            let p = lerp(on, off, mid);
            if self.on_part(p[0], p[1])? {
                near = mid;
            } else {
                far = mid;
            }
        }
        Ok(lerp(on, off, near))
    }

    /// The stretches of `tips` on the part, each run out to the part's edge; and for each
    /// stretch off the part, the point where the cut stops or starts beside it.
    fn cuts(&self, tips: &[Tip], lifted: &mut Vec<[f64; 3]>) -> Result<Vec<Vec<[f64; 3]>>, ScribeError> {
        let mut out = Vec::new();
        let mut run: Vec<[f64; 3]> = Vec::new();
        let mut before: Option<Tip> = None;
        // One note a stretch off the part: where the cut stops beside it, or, for a path that
        // begins off the part, where the cut starts.
        let mut cut_yet = false;
        for tip in tips {
            match (before, tip.on) {
                (Some(b), true) if !b.on => {
                    let start = self.edge(tip.p, b.p)?;
                    if !cut_yet {
                        lifted.push(start);
                    }
                    if distance(start, tip.p) > 1e-9 {
                        run.push(start);
                    }
                    run.push(tip.p);
                }
                (_, true) => run.push(tip.p),
                (Some(b), false) if b.on => {
                    let end = self.edge(b.p, tip.p)?;
                    lifted.push(end);
                    if distance(end, b.p) > 1e-9 {
                        run.push(end);
                    }
                    out.push(std::mem::take(&mut run));
                }
                (_, false) => {}
            }
            cut_yet |= tip.on;
            before = Some(*tip);
        }
        out.push(run);
        out.retain(|r| r.len() >= 2);
        Ok(out)
    }
}

/// The scribe depth and heights of `op`, and its work plane, when it is a fixed-axis scribe.
type Asked<'a> = (f64, &'a solidcraft_cam_model::Passes, Option<([f64; 3], [f64; 3], [f64; 3])>);

fn asked(op: &Operation) -> Result<Asked<'_>, ScribeError> {
    let (strategy, plane) = match &op.kind {
        OperationKind::ThreeAxis(s) => (s, None),
        OperationKind::Positional { origin, x_axis, z_axis, strategy } => (strategy, Some((*origin, *x_axis, *z_axis))),
        // Multi-axis and 4th-axis operations are made by cam-multiaxis, never as a fixed-axis scribe.
        OperationKind::MultiAxis(_) | OperationKind::RotaryIndexed { .. } | OperationKind::Wrapped { .. } => {
            return Err(ScribeError::NotScribe(op.id.clone()));
        }
    };
    match strategy {
        Strategy::Scribe { depth, passes, .. } => Ok((*depth, passes, plane)),
        _ => Err(ScribeError::NotScribe(op.id.clone())),
    }
}

/// The curves as paths to follow: pieces of one chain that meet end to end are one path.
fn paths<K: Curves>(kernel: &K, curves: &[ScribeCurve], chord: f64, unread: &mut Vec<(String, [f64; 3])>) -> Vec<Vec<[f64; 3]>> {
    let mut out: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut chain = None;
    for c in curves {
        let Some(points) = sample::points(kernel, c, chord).filter(|p| p.len() >= 2) else {
            unread.push((c.reference.clone(), c.start));
            chain = None;
            continue;
        };
        let meets = |last: &Vec<[f64; 3]>| last.last().zip(points.first()).is_some_and(|(e, s)| distance(*e, *s) <= JOIN);
        match out.last_mut().filter(|last| chain == Some(c.chain) && meets(last)) {
            Some(last) => last.extend(points.iter().skip(1)),
            None => out.push(points),
        }
        chain = Some(c.chain);
    }
    out
}

/// The cuts in the order they are made: each next one is the one with an end nearest where the
/// last stopped, run from that end.
fn ordered(mut cuts: Vec<Vec<[f64; 3]>>) -> Vec<Vec<[f64; 3]>> {
    if cuts.len() > MAX_SORTED {
        return cuts;
    }
    let mut out: Vec<Vec<[f64; 3]>> = Vec::with_capacity(cuts.len());
    while !cuts.is_empty() {
        let Some(from) = out.last().and_then(|c| c.last().copied()) else {
            out.push(cuts.remove(0));
            continue;
        };
        let mut best: Option<(usize, bool, f64)> = None;
        for (i, c) in cuts.iter().enumerate() {
            for (end, reversed) in [(c.first(), false), (c.last(), true)] {
                let Some(end) = end else { continue };
                let d = xy_distance(from, *end);
                if best.is_none_or(|(_, _, nearest)| d < nearest) {
                    best = Some((i, reversed, d));
                }
            }
        }
        let Some((i, reversed, _)) = best else { break };
        let mut next = cuts.remove(i);
        if reversed {
            next.reverse();
        }
        out.push(next);
    }
    out
}

/// The scribe toolpath of `op` with `tool`: `curves` (in the toolpath's frame by their
/// placements) followed on `part` (read in the same frame). `ceiling` is the height in that
/// frame with nothing of the stock, part or workholding above it; the operation's retract and
/// clearance heights are distances above it (it is never taken lower than the part's top).
/// `kernel` evaluates the curves.
///
/// # Errors
/// [`ScribeError`]: a value out of range, a tool that cannot scribe, a part with no faces, or
/// no curve giving any cut. A curve that gives none while others do is a finding instead.
pub fn generate<K: Curves>(
    kernel: &K,
    part: &Part3d,
    tool: &Tool,
    op: &Operation,
    curves: &[ScribeCurve],
    ceiling: f64,
    stop: Stop,
) -> Result<Toolpath, ScribeError> {
    let (depth, passes, work_plane) = asked(op)?;
    let positive = |name: &'static str, v: f64| if v.is_finite() && v > 0.0 { Ok(v) } else { Err(ScribeError::Parameter { name, value: v }) };
    let stack = scribe_stack(tool, depth)?;
    let retract = positive("retract height", passes.retract_height)?;
    let clearance = positive("clearance height", passes.clearance_height)?;
    if clearance < retract {
        return Err(ScribeError::Parameter { name: "clearance height", value: clearance });
    }
    let cutting_feed = positive("cutting feed", op.cutting_feed)?;
    let plunge_feed = positive("plunge feed", op.plunge_feed)?;
    if !ceiling.is_finite() {
        return Err(ScribeError::Parameter { name: "top of the stock", value: ceiling });
    }
    let bounds = part.bounds().ok_or(ScribeError::NoPart)?;
    let ceiling = ceiling.max(bounds.max[2]);
    let tolerance = (0.1 * depth).clamp(MIN_TOLERANCE, MAX_TOLERANCE);
    let lowering = Lowering {
        part,
        stack,
        needle: Stack { pieces: vec![Piece::cylinder(NEEDLE, 0.0, Part::Flutes)] },
        // Below anything the tool can rest on: a tip there is a tip with nothing under the tool.
        floor: bounds.min[2] - depth - 1.0,
        tolerance,
        stop,
    };

    let mut unread = Vec::new();
    let mut findings = Vec::new();
    let mut budget = MAX_POINTS;
    let mut cuts = Vec::new();
    let mut first_miss: Option<String> = None;
    for (path, c) in paths(kernel, curves, tolerance, &mut unread).iter().zip(0usize..) {
        let (mut trouble, mut lifted) = (Vec::new(), Vec::new());
        let tips = lowering.follow(path, &mut budget, &mut trouble)?;
        let made = lowering.cuts(&tips, &mut lifted)?;
        if made.is_empty() {
            first_miss.get_or_insert_with(|| format!("path {} has no part under it along the tool axis", c + 1));
            // Named where the curve itself starts, at the height the tool clears everything.
            lifted.extend(path.first().map(|p| [p[0], p[1], ceiling]));
        }
        findings.extend(trouble.into_iter().chain(lifted).map(|at| Finding { at, kind: FindingKind::Unreached }));
        cuts.extend(made);
    }
    if cuts.is_empty() {
        let why = match (unread.first(), first_miss) {
            (Some((reference, _)), _) => format!("curve {reference} could not be read"),
            (None, Some(miss)) => miss,
            (None, None) => "the operation names no curves".to_string(),
        };
        return Err(ScribeError::NothingToCut { why });
    }

    // A curve that could not be read, where it starts, at the height the tool clears everything.
    findings.extend(unread.iter().map(|(_, at)| Finding { at: [at[0], at[1], ceiling], kind: FindingKind::Unreached }));

    let axis = [0.0, 0.0, 1.0];
    let rapid = |to: [f64; 3]| Move { kind: MoveKind::Rapid, to, axis, feed: 0.0 };
    let feed = |to: [f64; 3], feed: f64| Move { kind: MoveKind::Linear, to, axis, feed };
    let (retract_z, clearance_z) = (ceiling + retract, ceiling + clearance);
    let mut moves = Vec::new();
    let cuts = ordered(cuts);
    for (cut, n) in cuts.iter().zip(0usize..) {
        let (Some(start), Some(end)) = (cut.first().copied(), cut.last().copied()) else { continue };
        moves.push(rapid([start[0], start[1], if n == 0 { clearance_z } else { retract_z }]));
        // Straight down over the cut's start to the retract height above the surface there: the
        // tool is clear at the start (the raised cutter rests on the part) and every piece of it
        // only opens upward, so it is clear anywhere above the start too.
        let above = (start[2] + depth + retract).min(retract_z);
        moves.push(rapid([start[0], start[1], above]));
        moves.push(feed(start, plunge_feed));
        moves.extend(cut.iter().skip(1).map(|p| feed(*p, cutting_feed)));
        // Straight up from the cut's end: clear for the same reason.
        moves.push(rapid([end[0], end[1], if n + 1 == cuts.len() { clearance_z } else { retract_z }]));
    }
    Ok(Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane,
        moves,
        findings,
        rotary_lock: None,
    })
}
