//! Helical boring: a mill goes down each round hole (or round a boss) on a helix, then once round
//! flat at the bottom, in radial rings out to the wall. Plan: `cam-plan/Plan - Bore and Trace
//! (2026-12-06).md`.
//!
//! **Rings.** Inside, ring `k` puts the tool's edge at radius `rho_k` from the hole's centre,
//! from the hole already there (or, from solid, a first ring as wide as still cuts the centre:
//! often the only one, [`first_edge`]) out to the wall less the radial stock. Rings are equally spaced, at most
//! `passes.stepover` apart and always less than the tool's diameter (minus [`OVERLAP`]), so each
//! ring's disc sweeps reach back over the ring before it and no band is left between them.
//! Outside, the rings run from the stock's outline in to the boss. The last ring is cut in
//! `finishing_passes` equal radial steps; a spring pass repeats the final radius.
//!
//! **A number of passes** ([`BoreSpec::radial_passes`]) cuts only that many rings, counted in from
//! the wall, for a hole that is already open or whose middle may drop out. What they leave in the
//! middle is named ([`FindingKind::CoreLeft`]), and the tool then stays off the centre: in beside
//! the wall, and back up the cut it has just made at feed.
//!
//! **One ring.** In on a quarter-turn lead arc at the top, down a helix at `pitch` a turn (the
//! turns made whole, so the pitch never grows), once round flat at the bottom, out on a lead
//! arc. Inside, it goes in from the hole's centre and back to it, and up the centre; outside,
//! from and back to a point beside the boss, which assumes the stock round the boss is already
//! cut (a finding says so).
//!
//! **Direction.** With M03, climb is counter-clockwise inside a hole and clockwise round a boss;
//! conventional turns the other way.

use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{CompSide, Finding, FindingKind, ManualAction, Move, MoveKind, MoveRole, Passes, Tool, ToolKind, comp_notes};
use std::f64::consts::PI;

use crate::bore_cone::{Cone, Setting, bore_cone};
use crate::build::Path;
use crate::comp::{ARC_MARGIN, Comp, LEAD_MIN};
use crate::{Feeds, Stop, ToolpathError};

/// How much less than the tool's diameter rings may be apart (mm): consecutive rings overlap.
pub const OVERLAP: f64 = 0.01;
/// The smallest orbit a ring may have (mm): below it the tool would only plunge.
pub const MIN_ORBIT: f64 = 0.01;
/// Room beyond the stock the outside lead-in starts from (mm).
pub const LEAD_CLEARANCE: f64 = 0.5;
/// Most rings (and helix turns) one hole may have.
pub const MAX_RINGS: usize = 10_000;
/// The default pitch: this share of the tool's diameter a turn.
pub const DEFAULT_PITCH_SHARE: f64 = 0.1;

/// A round hole to bore inside, or a boss to bore outside, in the frame's XY plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoreHole {
    pub at: Vec2,
    /// The finished diameter: the hole's wall, or the boss's.
    pub diameter: f64,
    /// What is there now: inside, the drilled hole's diameter (`None`: solid); outside, the
    /// stock's outline round the boss (`None`: the boss is already near size, one ring).
    pub start_diameter: Option<f64>,
    /// Inside: how deep the hole that is there now goes (absolute Z; `None`: at least to the
    /// bore's bottom). A hole that stops short of the bottom is not used: the bore starts from
    /// solid, since below it the centre is still metal.
    pub start_bottom: Option<f64>,
    /// Inside: how high the hole that is there now goes (absolute Z; `None`: at least to the
    /// bore's top), for one drilled from the other side. Short of the top it is not used either.
    pub start_top: Option<f64>,
    /// Inside: whether metal stays under the bore (the hole's floor, or what a bore that stops
    /// short of the hole's foot leaves, unless something before it cut that away: [`reaches`]), so
    /// a core left standing stays put.
    pub floor: bool,
    /// Whether the picked face is a whole cylinder. A half hole or a slot end is not bored.
    pub full: bool,
    /// Inside: the wall is this cone (a countersink, a chamfer round the hole's edge), cut by the
    /// point where a ball or bull nose touches it ([`crate::bore_cone`]); `diameter` is its top's.
    pub cone: Option<Cone>,
    /// Where this hole's (or boss's) own wall ends (absolute Z, before the axial stock to leave):
    /// it is bored to there. `None`: to the operation's bottom, one depth for every hole.
    pub bottom: Option<f64>,
    /// Inside: how much of `bottom` is past the end of the hole's own wall (mm), in the air or the
    /// stock under a through hole; 0 for any other.
    pub past_end: f64,
}

impl BoreHole {
    /// How deep it is bored (absolute Z), the axial stock to leave on it: its own bottom, else the
    /// operation's.
    #[must_use]
    pub fn down_to(&self, passes: &Passes) -> f64 {
        self.bottom.unwrap_or(passes.bottom) + passes.axial_stock_to_leave
    }
}

/// Whether a cutter of radius `cutter` following `moves` gets as low as `at[2]` within `radius` of
/// `at` across the tool axis. For telling whether an earlier operation cut away what holds a core:
/// it may say yes to a near miss (an arc counts as its whole circle, a sloped move as all at its
/// low end), never no to a cut, and it says yes to what can't be told (typed lines of code, a tool
/// axis other than the toolpath's own).
#[must_use]
pub fn reaches(moves: &[Move], cutter: f64, at: [f64; 3], radius: f64) -> bool {
    use solidcraft_math::prelude::*;
    let c = Vec2::new(at[0], at[1]);
    let near = cutter + radius;
    let xy = |p: [f64; 3]| Vec2::new(p[0], p[1]);
    let mut from: Option<[f64; 3]> = None;
    for m in moves {
        match &m.kind {
            MoveKind::Manual { action: ManualAction::PassThrough { .. } } => return true,
            // Nothing cut.
            MoveKind::Section { .. } | MoveKind::Manual { .. } | MoveKind::ProbeMove | MoveKind::Probe { .. } => continue,
            _ => {}
        }
        if m.axis != [0.0, 0.0, 1.0] {
            return true;
        }
        let start = from.unwrap_or(m.to);
        let low = start[2].min(m.to[2]);
        let (low, off) = match &m.kind {
            MoveKind::Cycle { depth, .. } => (m.to[2] - depth, xy(m.to).dist(c)),
            // The letters run on from the first one: how far isn't read.
            MoveKind::TextEngrave { depth, .. } => (m.to[2] - depth, 0.0),
            MoveKind::Arc { center, normal, .. } => {
                let across = xy(start).dist(xy(*center));
                if normal[0] == 0.0 && normal[1] == 0.0 {
                    // Round the tool axis, a helix too: its own circle.
                    (low, (xy(*center).dist(c) - across).abs())
                } else {
                    // Any other way round: the ball it is in.
                    let r = across.hypot(start[2] - center[2]);
                    (center[2] - r, xy(*center).dist(c) - r)
                }
            }
            _ => {
                let (a, b) = (xy(start), xy(m.to));
                let along = b - a;
                let l2 = along.dot(along);
                let t = if l2 > 0.0 { ((c - a).dot(along) / l2).clamp(0.0, 1.0) } else { 0.0 };
                (low, (a + along * t).dist(c))
            }
        };
        // Written so that a number that isn't one says yes.
        if !(low > at[2] || off >= near) {
            return true;
        }
        from = Some(m.to);
    }
    false
}

/// What the operation asks, read from `Strategy::Bore`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoreSpec {
    pub internal: bool,
    /// Depth a turn (mm); `None`: [`DEFAULT_PITCH_SHARE`] of the tool's diameter.
    pub pitch: Option<f64>,
    /// Inside a round hole: only this many rings, counted in from the wall at the stepover;
    /// `None`: as many as clear everything from the hole already there.
    pub radial_passes: Option<u32>,
    pub finishing_passes: u32,
    pub spring_pass: bool,
    pub climb: bool,
    /// The tool's radial-width limit (mm, its preset's stepover); `None`: the stepover in use.
    /// A ring wider than this is cut and named ([`FindingKind::EngagementOverLimit`]).
    pub ae_limit: Option<f64>,
}

/// The default pitch for a tool: 10% of its diameter a turn.
pub fn default_pitch(tool_diameter: f64) -> f64 {
    DEFAULT_PITCH_SHARE * tool_diameter
}

/// Whether orbits go counter-clockwise (seen from above, with M03).
pub fn orbit_ccw(internal: bool, climb: bool) -> bool {
    internal == climb
}

/// The edge radii of the rings, in cutting order, from `start` to `end` (mm from the centre),
/// at most `step` apart, the last span split into `finishing` equal steps. Inside `start <
/// end`, outside `start > end`. None when that is more than [`MAX_RINGS`] rings.
pub fn ring_edges(start: f64, end: f64, step: f64, finishing: u32) -> Option<Vec<f64>> {
    let span = end - start;
    if span.abs() < 1e-9 {
        return Some(vec![end]);
    }
    let rough = (span.abs() / step).ceil().max(1.0);
    if !(rough + f64::from(finishing) <= MAX_RINGS as f64) {
        return None;
    }
    let rough = rough as usize;
    let mut out: Vec<f64> = (1..rough).map(|k| start + span * k as f64 / rough as f64).collect();
    let last_from = out.last().copied().unwrap_or(start);
    let n = finishing.max(1);
    out.extend((1..=n).map(|k| last_from + (end - last_from) * f64::from(k) / f64::from(n)));
    Some(out)
}

/// The edge radius of the first ring cut from solid by a tool of radius `r` with corner radius
/// `corner`: as wide as still cuts the centre, 5% of the tool's flat short of it, and never under
/// half the tool's radius out (all a ball has).
pub fn first_edge(r: f64, corner: f64) -> f64 {
    let flat = if corner.is_finite() { (r - corner.max(0.0)).max(0.0) } else { 0.0 };
    r + (0.95 * flat).max(0.5 * r)
}

/// The edge radius of the first ring cut from solid on the way to `end`, rings `step` apart: the
/// widest that still cuts the centre ([`first_edge`]) when that is the wall and no finishing
/// passes are asked for, so one ring clears the hole. Otherwise no wider than leaves the same
/// number of rings after it, for the shorter way round, and never under half the tool's radius
/// out (SurfCAM row 236: a .4331 hole's first helix would be .089 in out where .047 does).
fn first_ring(end: f64, step: f64, r: f64, corner: f64, finishing: u32) -> f64 {
    let widest = first_edge(r, corner);
    if widest >= end {
        return if finishing > 1 { 1.5 * r } else { widest };
    }
    let after = ((end - widest) / step).ceil().max(1.0);
    (end - after * step + 1e-9).clamp(1.5 * r, widest)
}

/// The edge radii of `count` rings counted in from `end` at `step`, in cutting order (inside
/// out), the last span split into `finishing` equal steps. Rings that would cut nothing (within
/// the radius `open` already there) or have no orbit for a tool of radius `r` are left off; the
/// wall's own ring always stays. None when that is more than [`MAX_RINGS`] rings.
pub fn counted_edges(open: Option<f64>, end: f64, step: f64, count: u32, finishing: u32, r: f64) -> Option<Vec<f64>> {
    let least = open.map_or(r + MIN_ORBIT, |o| o.max(r + MIN_ORBIT));
    let inside = ((end - least) / step).max(0.0).ceil().min(f64::from(count.saturating_sub(1)));
    if !(inside + f64::from(finishing) <= MAX_RINGS as f64) {
        return None;
    }
    let mut out: Vec<f64> = (1..=inside as usize).rev().map(|k| end - step * k as f64).filter(|e| *e > least + 1e-9).collect();
    let last_from = out.last().copied().unwrap_or_else(|| (end - step).max(least)).min(end);
    let n = finishing.max(1);
    out.extend((1..n).map(|k| last_from + (end - last_from) * f64::from(k) / f64::from(n)).filter(|e| *e > least + 1e-9));
    out.push(end);
    Some(out)
}

fn positive(name: &'static str, v: f64) -> Result<f64, ToolpathError> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(ToolpathError::Parameter { name, value: v }) }
}

fn finite(name: &'static str, v: f64) -> Result<f64, ToolpathError> {
    if v.is_finite() { Ok(v) } else { Err(ToolpathError::Parameter { name, value: v }) }
}

/// A wall left out because the tool's holder would come down past `top` before the tool is at
/// `bottom`: how far down it is, how far the tool sticks out and how much is missing.
fn too_short(at: Vec2, top: f64, bottom: f64, tool: &Tool) -> Finding {
    let (deep, out) = (top - bottom, tool.body_length);
    let why = "The tool is {} too short, so this is not bored: it goes {} deep and {} of the tool is out of the holder".to_string();
    Finding { at: [at.x, at.y, top - out], kind: FindingKind::LeftUncut { why, lengths: vec![deep - out, deep, out] } }
}

/// Less of a hole than this left tight at its end (mm) is not worth a word.
const SHORT_END: f64 = 1e-3;

/// The radius of a hole already there that is open from `top` but stops short of `bottom`, and
/// the height it goes down to.
fn open_above(hole: &BoreHole, top: f64, bottom: f64) -> Option<(f64, f64)> {
    let foot = hole.start_bottom.filter(|z| *z > bottom + 1e-9 && *z < top)?;
    let radius = hole.start_diameter.map(|s| s / 2.0).filter(|s| s.is_finite() && *s > 0.0)?;
    hole.start_top.is_none_or(|z| z >= top - 1e-9).then_some((radius, foot))
}

/// The radius of the hole already there, when it goes from `top` to `bottom`.
fn open_through(hole: &BoreHole, top: f64, bottom: f64) -> Option<f64> {
    hole.start_diameter.map(|s| s / 2.0).filter(|s| {
        hole.start_bottom.is_none_or(|z| z.is_finite() && z <= bottom + 1e-9)
            && hole.start_top.is_none_or(|z| z.is_finite() && z >= top - 1e-9)
            && s.is_finite()
    })
}

/// The edge radii of the rings inside a hole out to `end`, in cutting order, from the hole
/// already there (`pilot`, wide enough to orbit in) or from solid. `None`: too narrow for `tool`.
fn inside_edges(end: f64, pilot: Option<f64>, spec: &BoreSpec, tool: &Tool, step: f64) -> Result<Option<Vec<f64>>, ToolpathError> {
    let r = tool.diameter / 2.0;
    if end - r < MIN_ORBIT {
        return Ok(None);
    }
    let edges = match pilot {
        _ if let Some(count) = spec.radial_passes => {
            counted_edges(pilot, end, step, count, spec.finishing_passes, r).ok_or(ToolpathError::TooManyPasses)?
        }
        // Open wide enough to orbit in: rings from the hole that is there.
        Some(open) if open < end => ring_edges(open, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?,
        Some(_) => vec![end],
        // From solid (or a pilot too small to orbit in, which the first ring swallows):
        // the first ring is as wide as still cuts the centre. Where that is the wall it is
        // the only one, unless finishing passes are asked for.
        None => {
            let first = first_ring(end, step, r, tool.corner_radius, spec.finishing_passes);
            if first >= end {
                vec![end]
            } else {
                [vec![first], ring_edges(first, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?].concat()
            }
        }
    };
    Ok(Some(edges))
}

/// The stepover rings are cut at (mm): the one asked for, or half the tool, never so wide that a
/// band is left between two.
fn ring_step(passes: &Passes, d: f64) -> f64 {
    let step = if passes.stepover.is_finite() && passes.stepover > 0.0 { passes.stepover } else { d / 2.0 };
    step.min(d - OVERLAP).max(OVERLAP)
}

/// How many passes [`bore`] takes in the round hole `hole`, finishing passes counted and the
/// spring pass not; `None` when it can't bore it, or for a cone (its layers follow its wall). For a form to say what "All" makes.
pub fn passes_in(hole: &BoreHole, spec: &BoreSpec, passes: &Passes, tool: &Tool) -> Option<usize> {
    let d = positive("tool diameter", tool.diameter).ok()?;
    let end = positive("hole diameter", hole.diameter).ok()? / 2.0 - finite("radial stock to leave", passes.radial_stock_to_leave).ok()?;
    if !spec.internal || !hole.full || hole.cone.is_some() || spec.finishing_passes == 0 || spec.radial_passes == Some(0) {
        return None;
    }
    let pilot = open_through(hole, passes.top, hole.down_to(passes)).filter(|s| *s >= d / 2.0 + MIN_ORBIT);
    inside_edges(end, pilot, spec, tool, ring_step(passes, d)).ok()?.map(|e| e.len())
}

/// Compensation at the control for [`bore`]'s holes.
#[derive(Clone, Copy, Debug)]
pub struct BoreComp<'a> {
    pub comp: &'a Comp,
    /// The holes cut without it, a fixture being where their leads would go: each is named.
    pub without: &'a [BoreHole],
}

impl<'a> BoreComp<'a> {
    /// On every hole with room for it.
    pub fn all(comp: &'a Comp) -> Self {
        Self { comp, without: &[] }
    }
}

/// The moves for boring `holes`, and a finding for each hole skipped or assumed.
pub fn bore(
    holes: &[BoreHole],
    spec: &BoreSpec,
    passes: &Passes,
    tool: &Tool,
    feeds: &Feeds,
    comp: Option<BoreComp<'_>>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    if holes.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if matches!(
        tool.kind,
        ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::Reamer | ToolKind::Tap | ToolKind::Probe
    ) {
        return Err(ToolpathError::Parameter { name: "tool (a bore needs a mill)", value: tool.diameter });
    }
    let d = positive("tool diameter", tool.diameter)?;
    let r = d / 2.0;
    let pitch = positive("pitch", spec.pitch.unwrap_or_else(|| default_pitch(d)))?;
    if spec.finishing_passes == 0 {
        return Err(ToolpathError::Parameter { name: "finishing passes", value: 0.0 });
    }
    if spec.radial_passes == Some(0) {
        return Err(ToolpathError::Parameter { name: "number of passes", value: 0.0 });
    }
    let top = finite("top", passes.top)?;
    finite("bottom", passes.bottom)?;
    finite("axial stock to leave", passes.axial_stock_to_leave)?;
    // Asked of the operation's own bottom only where a hole goes to it.
    if holes.iter().any(|h| h.bottom.is_none()) && passes.bottom + passes.axial_stock_to_leave >= top {
        return Err(ToolpathError::Parameter { name: "bottom (not below the top)", value: passes.bottom });
    }
    let stock = finite("radial stock to leave", passes.radial_stock_to_leave)?;
    let retract = finite("retract height", passes.retract_height)?.max(top);
    let clearance = finite("clearance height", passes.clearance_height)?.max(retract);
    let lead_r = finite("lead radius", passes.lead_radius)?.max(0.0);
    let overlap = finite("overlap", passes.overlap)?.max(0.0);
    let step = ring_step(passes, d);
    let ae_limit = match spec.ae_limit {
        Some(a) => positive("radial width limit", a)?,
        None => step,
    };
    let ccw = orbit_ccw(spec.internal, spec.climb);
    let mut path = Path::new(*feeds);
    let mut findings = Vec::new();
    for hole in holes {
        stop.check()?;
        let wall = positive("hole diameter", hole.diameter)? / 2.0;
        let at3 = [hole.at.x, hole.at.y, top];
        if !hole.full {
            // A half hole or a slot end: boring it as a whole circle would cut past its sides.
            findings.push(Finding { at: at3, kind: FindingKind::Unreached });
            continue;
        }
        if let Some(cone) = &hole.cone {
            if !spec.internal {
                findings.push(Finding { at: at3, kind: FindingKind::note("A cone is bored inside a hole only: it is left uncut", &[]) });
                continue;
            }
            let before = path.moves.len();
            bore_cone(&mut path, hole, cone, spec, passes, tool, Setting { step, ae_limit, retract, clearance }, &mut findings, stop)?;
            // Short lines the control can't offset.
            if comp.is_some() && path.moves.len() > before {
                findings.push(Finding { at: at3, kind: FindingKind::note(comp_notes::CONE, &[]) });
            }
            continue;
        }
        let mut bottom = finite("hole bottom", hole.down_to(passes))?;
        if bottom >= top {
            findings.push(Finding { at: at3, kind: FindingKind::note("The heights leave none of this hole to cut", &[]) });
            continue;
        }
        // Nobody asked for the way past the hole's own end: a tool too short for all of it goes as
        // far past as it reaches, and never loses the hole to it (Verify Vera, 2026-12-26).
        let (own_end, reached) = (bottom + hole.past_end.max(0.0), top - tool.body_length);
        if tool.body_length > 0.0 && bottom < reached && reached <= own_end {
            bottom = reached;
            let left = tool.round_end().clamp(0.0, r) - (own_end - bottom);
            if left > SHORT_END {
                let text = "The tool is too short to go past this hole's end: the last {} stays tight, where its corner radius ends inside the hole";
                findings.push(Finding { at: [hole.at.x, hole.at.y, own_end], kind: FindingKind::note(text, &[left]) });
            }
        }
        let turns = ((top - bottom) / pitch - 1e-9).ceil().max(1.0);
        if !(turns <= MAX_RINGS as f64) {
            return Err(ToolpathError::TooManyPasses);
        }
        let turns = turns as usize;
        // The holder must stay above the top.
        if tool.body_length > 0.0 && bottom + tool.body_length < top {
            findings.push(too_short(hole.at, top, bottom, tool));
            continue;
        }
        // Inside, the hole that is there now, used only when it goes from the top to the bottom
        // (past its end the centre is still metal).
        let there = open_through(hole, top, bottom);
        // The rings start from it when it is wide enough that every ring's edge stays at least
        // `r + MIN_ORBIT` out: a ring inside that would have no orbit and cut past the wall.
        let pilot = there.filter(|s| *s >= r + MIN_ORBIT);
        let edges = if spec.internal {
            match inside_edges(wall - stock, pilot, spec, tool, step)? {
                Some(edges) => edges,
                None => {
                    findings.push(Finding { at: at3, kind: FindingKind::TooNarrow { needs: 2.0 * (r + stock + MIN_ORBIT) } });
                    continue;
                }
            }
        } else {
            let end = wall + stock;
            if end <= 0.0 {
                return Err(ToolpathError::Parameter { name: "boss diameter (no room for the stock)", value: hole.diameter });
            }
            match hole.start_diameter.map(|s| s / 2.0).filter(|s| s.is_finite() && *s > end) {
                Some(outline) => ring_edges(outline, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?,
                None => vec![end],
            }
        };
        if edges.len() > MAX_RINGS {
            return Err(ToolpathError::TooManyPasses);
        }
        // Rings counted in from the wall may stop short of the middle: metal the first one leaves
        // inside it that is not open already stands as a core.
        let core = edges.first().map(|e| e - 2.0 * r).filter(|c| spec.internal && *c > there.unwrap_or(0.0).max(0.0) + 1e-9);
        if let Some(c) = core {
            findings.push(Finding { at: at3, kind: FindingKind::CoreLeft { diameter: 2.0 * c, loose: !hole.floor } });
        }
        if !spec.internal && spec.radial_passes.is_some() {
            findings.push(Finding {
                at: at3,
                kind: FindingKind::note("The number of passes is for holes: the stock round the boss is cleared whole", &[]),
            });
        }
        // What is open before the first ring: the drilled hole (inside; one already as wide as
        // the ring leaves it nothing to cut, Verify Vera on #468), the stock's outline (outside),
        // or nothing (from solid: the first ring is a full-width cut).
        let mut open = if spec.internal { pilot } else { Some(hole.start_diameter.map_or(wall + stock, |s| (s / 2.0).max(wall + stock))) };
        let short = open_above(hole, top, bottom).filter(|_| spec.internal);
        for edge in &edges {
            // Only the stock the ring takes away counts: inside, from what is open out to its
            // edge; outside, from its edge out to what is open.
            let width = |open: Option<f64>| open.map_or(d, |o| (if spec.internal { edge - o } else { o - edge }).max(0.0));
            if width(open) > ae_limit + 1e-9 {
                let rc = if spec.internal { edge - r } else { edge + r };
                // Down a drilled hole that stops short, only the turns below its foot may be over
                // the limit (a casting's bores, 2026-12-25: said all the way down).
                let below = short.filter(|(s, _)| width(Some(open.map_or(*s, |o| o.max(*s)))) <= ae_limit + 1e-9).map(|(_, foot)| foot);
                let over = below.map_or(turns, |foot| (((foot - bottom) * turns as f64 / (top - bottom) - 1e-9).ceil().max(1.0) as usize).min(turns));
                findings.push(Finding {
                    at: [hole.at.x + rc, hole.at.y, below.unwrap_or(top)],
                    kind: FindingKind::EngagementOverLimit {
                        angle: ring_engagement(spec.internal, rc, r, open),
                        limit: (1.0 - ae_limit / r).clamp(-1.0, 1.0).acos(),
                        length: 2.0 * PI * rc * (over + 1) as f64,
                        mean: None,
                        load: None,
                        spots: 1,
                        longest: 0.0,
                    },
                });
            }
            // What is open only grows (inside) or shrinks (outside), whatever order the rings
            // come in (Bench Ben on #468: exact, never over-warning).
            open = Some(open.map_or(*edge, |o| if spec.internal { o.max(*edge) } else { o.min(*edge) }));
        }
        let mut edges = edges;
        if spec.spring_pass
            && let Some(last) = edges.last().copied()
        {
            edges.push(last);
        }
        // Outside, the entry is beside the stock's outline (or the boss).
        let outer = hole.start_diameter.map_or(wall, |s| (s / 2.0).max(wall));
        if !spec.internal {
            // The way down beside the boss is not checked against stock: it assumes it is cut.
            findings.push(Finding {
                at: [hole.at.x + outer + r + LEAD_CLEARANCE, hole.at.y, top],
                kind: FindingKind::note("The way down beside the boss is not checked against stock: it assumes the stock there is already cut", &[]),
            });
        }
        let way = match core {
            _ if !spec.internal => Way::Outside { clear: outer + r },
            Some(_) => Way::BesideCore { lead: CORE_LEAD.min(CORE_LEAD_SHARE * d) },
            None => Way::Centre,
        };
        // Compensation is for the ring that sizes the wall (and its spring pass): the rings before
        // it only clear, so a wear change never moves them.
        let comped = comp.zip(edges.last().copied()).and_then(|(BoreComp { comp, without }, last)| {
            let rc = if spec.internal { last - r } else { last + r };
            let leads = comp_leads(way, rc, comp).filter(|_| !without.contains(hole));
            if leads.is_none() {
                findings.push(Finding { at: at3, kind: FindingKind::note(comp_notes::NO_ROOM, &[]) });
            }
            if leads.is_some_and(|l| l.arc.is_none()) {
                findings.push(Finding { at: at3, kind: FindingKind::note(SQUARE_LEAD, &[]) });
            }
            leads.map(|l| (last, l))
        });
        let side = if spec.climb { CompSide::Left } else { CompSide::Right };
        path.section("bore", false);
        for edge in &edges {
            stop.check()?;
            let rc = if spec.internal { edge - r } else { edge + r };
            // On the wall, the turn at the bottom runs on past its start, once round at most.
            let on = if edges.last() == Some(edge) { (overlap / rc).min(2.0 * PI) } else { 0.0 };
            if let Some((_, leads)) = comped.filter(|(last, _)| last == edge) {
                comped_ring(&mut path, hole.at, spec.internal, rc, leads, side, ccw, (top, bottom), turns, on, feeds.cutting, (retract, clearance));
                continue;
            }
            ring(&mut path, hole.at, way, rc, lead_r, ccw, (top, bottom), turns, on, feeds.cutting, (retract, clearance));
        }
        if let Some(q) = path.pos() {
            // Beside a core the way back up may still shave it: at feed, not a rapid.
            if core.is_some() {
                path.line([q[0], q[1], top], feeds.cutting);
            }
            path.rapid([q[0], q[1], retract.max(q[2])]);
        }
    }
    Ok((path.finish(clearance), findings))
}

/// The engagement angle (radians, from the tool's outward side to where its edge leaves the
/// metal, as `acos(1 - ae / r)` for a straight cut) of a tool of radius `r` orbiting at `rc`
/// when the metal is open to radius `open` (inside: within it; outside: beyond it). `None`
/// (from solid): a full slot, pi.
pub fn ring_engagement(internal: bool, rc: f64, r: f64, open: Option<f64>) -> f64 {
    let Some(o) = open else { return PI };
    if rc <= 0.0 || r <= 0.0 {
        return PI;
    }
    // A point of the tool's edge at angle phi from the outward (inside) or inward (outside)
    // direction is at distance^2 = rc^2 + r^2 +- 2 rc r cos(phi) from the centre; it is in metal
    // beyond (inside) or within (outside) `o`.
    let c = if internal { (o * o - rc * rc - r * r) / (2.0 * rc * r) } else { (rc * rc + r * r - o * o) / (2.0 * rc * r) };
    c.clamp(-1.0, 1.0).acos()
}

/// How far the lead arcs step off the wall beside a core left standing (mm; .010 in), and so the
/// most they cut into it (Verify Vera, 2026-12-23).
pub const CORE_LEAD: f64 = 0.254;
/// The same for a small tool: at most this share of its diameter.
pub const CORE_LEAD_SHARE: f64 = 0.05;

/// How a ring is gone into and left.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// Inside, by the open centre.
    Centre,
    /// Inside, round a core left standing: by the cut itself, the lead arcs at most `lead` (mm).
    BesideCore { lead: f64 },
    /// Outside, from at least `clear` from the centre (mm).
    Outside { clear: f64 },
}

/// One ring at orbit radius `rc` round `c`: lead arc in at `top`, `turns` helical turns down to
/// `bottom`, a flat circle there and `on` (radians) past its start, lead arc out, and away.
#[allow(clippy::too_many_arguments)]
fn ring(
    path: &mut Path,
    c: Vec2,
    way: Way,
    rc: f64,
    lead_r: f64,
    ccw: bool,
    (top, bottom): (f64, f64),
    turns: usize,
    on: f64,
    feed: f64,
    (retract, clearance): (f64, f64),
) {
    let s = if ccw { 1.0 } else { -1.0 };
    // The lead arc: a quarter turn of radius rho tangent to the orbit at its +X point.
    let rho = match way {
        Way::Centre | Way::BesideCore { .. } => {
            let most = if let Way::BesideCore { lead } = way { lead.min(rc / 2.0) } else { rc / 2.0 };
            if lead_r > 0.0 { lead_r.min(most) } else { most }
        }
        Way::Outside { clear } => lead_r.max(clear + LEAD_CLEARANCE - rc).max(LEAD_CLEARANCE),
    };
    let internal = !matches!(way, Way::Outside { .. });
    let by_centre = way == Way::Centre;
    let arc_c = if internal { rc - rho } else { rc + rho };
    let lead_centre = Vec2::new(c.x + arc_c, c.y);
    let p_in = Vec2::new(c.x + arc_c, c.y - s * rho);
    let p_out = turned(c, Vec2::new(c.x + arc_c, c.y + s * rho), s * on);
    let lead_ccw = if internal { ccw } else { !ccw };
    let lead_sweep = if lead_ccw { PI / 2.0 } else { -PI / 2.0 };
    match path.pos() {
        // Inside, between rings: back up the cleared centre to the top.
        Some(q) if by_centre && q[2] < retract - 1e-9 => path.rapid([c.x, c.y, top]),
        // Round a core: back up the cut just made, at feed, and across to the next ring's start.
        Some(q) if internal && q[2] < retract - 1e-9 => {
            path.line([q[0], q[1], top], feed);
            if solidcraft_math::Vec2Geom::dist(p_in, Vec2::new(q[0], q[1])) > 4.0 * rho {
                // Come off far round: not straight across over the core.
                path.retract_and_enter(p_in, top, retract, clearance);
            } else {
                path.line([p_in.x, p_in.y, top], feed);
            }
        }
        _ if by_centre => path.retract_and_enter(c, top, retract, clearance),
        // Down to the top beside the wall, or beside the boss, at the plunge feed.
        _ => path.retract_and_enter(p_in, top, retract, clearance),
    }
    path.tagged(MoveRole::LeadIn, |path| {
        if by_centre {
            path.line([p_in.x, p_in.y, top], feed);
        }
        path.seg(&Seg2::Arc { center: lead_centre, radius: rho, start: -s * PI / 2.0, sweep: lead_sweep }, top, top, feed);
    });
    wall_turns(path, c, rc, s, (top, bottom), turns, on, feed);
    let a_out = if internal { 0.0 } else { PI };
    path.tagged(MoveRole::LeadOut, |path| {
        path.seg(&Seg2::Arc { center: turned(c, lead_centre, s * on), radius: rho, start: a_out + s * on, sweep: lead_sweep }, bottom, bottom, feed);
        if by_centre {
            path.line([c.x, c.y, bottom], feed);
        } else if !internal {
            path.line([p_out.x, p_out.y, bottom], feed);
        }
    });
    if !internal {
        path.rapid([p_out.x, p_out.y, retract]);
    }
}

/// Round `c` at `rc` from its +X point, `s` 1 counter-clockwise or -1: down in half turns, then
/// once round flat and `on` (radians) more.
#[allow(clippy::too_many_arguments)]
fn wall_turns(path: &mut Path, c: Vec2, rc: f64, s: f64, (top, bottom): (f64, f64), turns: usize, on: f64, feed: f64) {
    let halves = 2 * turns;
    let drop = (top - bottom) / halves as f64;
    for i in 0..halves {
        let start = if i % 2 == 0 { 0.0 } else { PI };
        let z0 = top - drop * i as f64;
        let z1 = if i + 1 == halves { bottom } else { z0 - drop };
        // The helix down cuts the bore (not a ramp onto it).
        path.tagged(MoveRole::Cut, |path| path.seg(&Seg2::Arc { center: c, radius: rc, start, sweep: s * PI }, z0, z1, feed));
    }
    for start in [0.0, PI] {
        path.seg(&Seg2::Arc { center: c, radius: rc, start, sweep: s * PI }, bottom, bottom, feed);
    }
    for (start, sweep) in [(0.0, on.min(PI)), (PI, on - PI)] {
        if sweep * rc > crate::geom2::TOL {
            path.seg(&Seg2::Arc { center: c, radius: rc, start, sweep: s * sweep }, bottom, bottom, feed);
        }
    }
}

/// `p` turned round `c` by `angle` (radians).
fn turned(c: Vec2, p: Vec2, angle: f64) -> Vec2 {
    if angle == 0.0 {
        return p;
    }
    use solidcraft_math::prelude::*;
    let (sin, cos) = (angle.det_sin(), angle.det_cos());
    let v = p - c;
    Vec2::new(c.x + v.x * cos - v.y * sin, c.y + v.x * sin + v.y * cos)
}

/// The note where a compensated ring's arc doesn't fit.
pub const SQUARE_LEAD: &str = "No room for a cutter comp arc in this hole: the tool goes straight to the wall, which can leave a mark there";

/// How a compensated ring is gone into and left: a straight of `straight`, then a quarter-turn arc
/// of radius `arc` onto the wall, or the straight square to it; the same off.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CompLeads {
    straight: f64,
    arc: Option<f64>,
}

/// The compensation leads of the ring at orbit radius `rc`, or `None` where there is no room: a
/// hole too small for the shortest straight, or a core left standing in the middle. An arc is
/// bigger than the tool by [`ARC_MARGIN`], as on every compensated wall: a smaller one asked for is
/// made that big, and half the ring's radius is only what it is held to where the tool allows it.
fn comp_leads(way: Way, rc: f64, comp: &Comp) -> Option<CompLeads> {
    let least = comp.tool_radius + ARC_MARGIN;
    match way {
        Way::BesideCore { .. } => None,
        Way::Centre => {
            let arc = if comp.radius > 0.0 { comp.radius.min(rc / 2.0) } else { rc / 2.0 }.max(least);
            // The straight starts inside the orbit, in what the ring before (or this one) opens.
            let inside = |rho: f64| (rc - rho - comp.straight).hypot(rho) <= rc;
            if inside(arc) {
                return Some(CompLeads { straight: comp.straight, arc: Some(arc) });
            }
            // Square to the wall, from the centre: the longest straight there is.
            (rc >= LEAD_MIN).then_some(CompLeads { straight: rc, arc: None })
        }
        Way::Outside { clear } => Some(CompLeads { straight: comp.straight, arc: Some(comp.radius.max(clear + LEAD_CLEARANCE - rc).max(least)) }),
    }
}

/// One ring compensated at the control ([`ring`] otherwise): compensation on along the straight at
/// `top`, the arc on, the helix and the flat circle, the arc off, and compensation off along the
/// straight at `bottom`.
#[allow(clippy::too_many_arguments)]
fn comped_ring(
    path: &mut Path,
    c: Vec2,
    internal: bool,
    rc: f64,
    leads: CompLeads,
    side: CompSide,
    ccw: bool,
    (top, bottom): (f64, f64),
    turns: usize,
    on: f64,
    feed: f64,
    (retract, clearance): (f64, f64),
) {
    let s = if ccw { 1.0 } else { -1.0 };
    // From the wall towards where the tool is free: the centre inside, away from the boss outside.
    let free = if internal { -1.0 } else { 1.0 };
    let rho = leads.arc.unwrap_or(0.0);
    let arc_x = c.x + rc + free * rho;
    let far_x = arc_x + free * leads.straight;
    let start = Vec2::new(far_x, c.y - s * rho);
    let end = turned(c, Vec2::new(far_x, c.y + s * rho), s * on);
    let arc =
        |from: f64| Seg2::Arc { center: Vec2::new(arc_x, c.y), radius: rho, start: from, sweep: if ccw == internal { PI / 2.0 } else { -PI / 2.0 } };
    match path.pos() {
        // Inside, between rings: back up the cleared centre to the top.
        Some(q) if internal && q[2] < retract - 1e-9 => path.rapid([c.x, c.y, top]),
        _ if internal => path.retract_and_enter(c, top, retract, clearance),
        _ => path.retract_and_enter(start, top, retract, clearance),
    }
    path.tagged(MoveRole::LeadIn, |path| {
        if internal && (far_x, rho) != (c.x, 0.0) {
            path.line([start.x, start.y, top], feed);
        }
        path.compensation(Some(side));
        path.line([arc_x, start.y, top], feed);
        if leads.arc.is_some() {
            path.seg(&arc(-s * PI / 2.0), top, top, feed);
        }
    });
    wall_turns(path, c, rc, s, (top, bottom), turns, on, feed);
    path.tagged(MoveRole::LeadOut, |path| {
        if leads.arc.is_some() {
            let Seg2::Arc { radius, start, sweep, .. } = arc(if internal { 0.0 } else { PI }) else { return };
            path.seg(&Seg2::Arc { center: turned(c, Vec2::new(arc_x, c.y), s * on), radius, start: start + s * on, sweep }, bottom, bottom, feed);
        }
        path.compensation(None);
        path.line([end.x, end.y, bottom], feed);
        if internal && (far_x, rho) != (c.x, 0.0) {
            path.line([c.x, c.y, bottom], feed);
        }
    });
    if !internal {
        path.rapid([end.x, end.y, retract]);
    }
}

/// The moves for boring round loops of walls that are not one round hole (George 2026-12-16:
/// "ramp around it like Bore's helix", a slot or any closed pocket outline), and a finding for
/// each loop skipped or cut over the tool's limit. Each `walls` region is the area inside the
/// walls. Rings are the walls' loop stepped in by the tool's radius plus the radial stock, and
/// further in by the stepover (at most the tool's radius, so each ring's laps reach back over
/// the one inside it) as far as a ring still fits: cut inside out, each ramped down round its
/// loop at the pitch a lap from the top, once round flat at the bottom, the last span split
/// into the finishing passes, a spring pass repeating the last.
pub fn wall_loops<K: solidcraft_kernel_api::regions::Regions>(
    kernel: &K,
    walls: &[cad_values::Region2],
    spec: &BoreSpec,
    passes: &Passes,
    tool: &Tool,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let walls: Vec<(cad_values::Region2, Option<Vec2>)> = walls.iter().map(|w| (w.clone(), None)).collect();
    loops_cut(kernel, &walls, spec, passes, tool, feeds, stop)
}

/// A slot open to the stock's edge (George 2026-12-16, "pick a loop of slot wall faces and ramp
/// around it"): the walls picked, end to end, the part's metal on their left (as the part's
/// outline runs), the slot's mouth from the last end back to the first, and the way out of it.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenSlot {
    pub walls: Vec<Seg2>,
    /// Out of the slot through its mouth, square to it (a unit vector in the frame's XY plane).
    pub out: Vec2,
    /// How far past the mouth the stock reaches along `out` (mm, 0 or more).
    pub beyond: f64,
    /// Where its own walls end (absolute Z), as [`BoreHole::bottom`].
    pub bottom: Option<f64>,
}

/// How far past the stock's edge an open slot's loop runs out into the air, beyond the tool's
/// radius (mm).
pub const OPEN_RUN_OUT: f64 = 1.0;

impl OpenSlot {
    /// The area the tool may sweep: inside the walls, and on out through the mouth (between the
    /// walls' ends carried straight on) far enough that every ring's far end clears the stock's
    /// edge by the tool radius `r` and [`OPEN_RUN_OUT`]. `None` when the walls don't make an
    /// area.
    pub fn opened(&self, r: f64) -> Option<cad_values::Region2> {
        use solidcraft_math::prelude::*;
        let (Some(first), Some(last)) = (self.walls.first(), self.walls.last()) else { return None };
        let (s, e) = (first.start(), last.end());
        let n = self.out.normalized()?;
        // Each ring inside is offset by at most half the mouth: its far end still clears the
        // stock by the run-out.
        let reach = self.beyond.max(0.0) + r + OPEN_RUN_OUT + s.dist(e) / 2.0;
        if !reach.is_finite() || s.dist(e) <= crate::geom2::TOL {
            return None;
        }
        let (e2, s2) = (e + n * reach, s + n * reach);
        let mut segs = self.walls.clone();
        segs.extend([Seg2::Line { a: e, b: e2 }, Seg2::Line { a: e2, b: s2 }, Seg2::Line { a: s2, b: s }]);
        let lp = cad_values::Loop2 { segs }.ccw();
        (lp.signed_area() > crate::geom2::TOL).then(|| cad_values::Region2 { outer: lp, holes: Vec::new() })
    }
}

/// [`wall_loops`] for slots open to the stock's edge: each the area [`OpenSlot::opened`] gives,
/// every ring of it ramped down from its point furthest out in the air, so the tool comes down
/// beside the stock and into the slot from its open end.
#[allow(clippy::too_many_arguments)]
pub fn open_slots<K: solidcraft_kernel_api::regions::Regions>(
    kernel: &K,
    slots: &[(cad_values::Region2, Vec2)],
    spec: &BoreSpec,
    passes: &Passes,
    tool: &Tool,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let walls: Vec<(cad_values::Region2, Option<Vec2>)> = slots.iter().map(|(w, out)| (w.clone(), Some(*out))).collect();
    loops_cut(kernel, &walls, spec, passes, tool, feeds, stop)
}

/// The rings of each loop of walls, each ramped from its start or, with a way `out`, from its
/// point furthest that way.
fn loops_cut<K: solidcraft_kernel_api::regions::Regions>(
    kernel: &K,
    walls: &[(cad_values::Region2, Option<Vec2>)],
    spec: &BoreSpec,
    passes: &Passes,
    tool: &Tool,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    use solidcraft_math::prelude::*;
    if walls.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if matches!(
        tool.kind,
        ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::Reamer | ToolKind::Tap | ToolKind::Probe
    ) {
        return Err(ToolpathError::Parameter { name: "tool (a bore needs a mill)", value: tool.diameter });
    }
    let d = positive("tool diameter", tool.diameter)?;
    let r = d / 2.0;
    let pitch = positive("pitch", spec.pitch.unwrap_or_else(|| default_pitch(d)))?;
    if spec.finishing_passes == 0 {
        return Err(ToolpathError::Parameter { name: "finishing passes", value: 0.0 });
    }
    let top = finite("top", passes.top)?;
    let bottom = finite("bottom", passes.bottom)? + finite("axial stock to leave", passes.axial_stock_to_leave)?;
    if bottom >= top {
        return Err(ToolpathError::Parameter { name: "bottom (not below the top)", value: passes.bottom });
    }
    let stock = finite("radial stock to leave", passes.radial_stock_to_leave)?;
    let retract = finite("retract height", passes.retract_height)?.max(top);
    let clearance = finite("clearance height", passes.clearance_height)?.max(retract);
    let step = if passes.stepover.is_finite() && passes.stepover > 0.0 { passes.stepover } else { r };
    let step = step.min(r).max(OVERLAP);
    let ae_limit = match spec.ae_limit {
        Some(a) => positive("radial width limit", a)?,
        None => step,
    };
    let ccw = orbit_ccw(true, spec.climb);
    let overlap = finite("overlap", passes.overlap)?.max(0.0);
    let mut path = Path::new(*feeds);
    let mut findings = Vec::new();
    for (wall, out) in walls {
        stop.check()?;
        let at = wall.outer.segs.first().map(|s| s.start()).unwrap_or_default();
        let at3 = [at.x, at.y, top];
        // The holder must stay above the top.
        if tool.body_length > 0.0 && bottom + tool.body_length < top {
            findings.push(too_short(at, top, bottom, tool));
            continue;
        }
        let end = r + stock;
        let ring_at = |o: f64| crate::offset::offset_regions_until(kernel, std::slice::from_ref(wall), -o, stop);
        if ring_at(end)?.is_empty() {
            findings.push(Finding { at: at3, kind: FindingKind::note("The tool is wider than the slot here: it is left out", &[]) });
            continue;
        }
        // Inside out: the innermost ring that still fits, by whole steps from the last.
        let mut inner = end;
        while inner - end < MAX_RINGS as f64 * step && !ring_at(inner + step)?.is_empty() {
            stop.check()?;
            inner += step;
        }
        let mut offsets = vec![inner];
        if inner > end + 1e-9 {
            offsets.extend(ring_edges(inner, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?);
        } else if spec.finishing_passes > 1 {
            // One ring: the finishing steps come in from where the first one leaves the wall.
            let from = (end + step).min(end + r);
            if !ring_at(from)?.is_empty() {
                offsets = vec![from];
                offsets.extend(ring_edges(from, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?);
            }
        }
        if spec.spring_pass
            && let Some(last) = offsets.last().copied()
        {
            offsets.push(last);
        }
        // The first ring cuts from solid: a full slot.
        if d > ae_limit + 1e-9 {
            findings.push(Finding {
                at: at3,
                kind: FindingKind::EngagementOverLimit {
                    angle: PI,
                    limit: (1.0 - ae_limit / r).clamp(-1.0, 1.0).acos(),
                    length: 0.0,
                    mean: None,
                    load: None,
                    spots: 1,
                    longest: 0.0,
                },
            });
        }
        path.section("bore", false);
        for o in &offsets {
            stop.check()?;
            for g in ring_at(*o)? {
                let mut lp = if g.outer.is_ccw() == ccw { g.outer.clone() } else { g.outer.reversed() };
                // An open slot's ring starts out in the air past the stock's edge.
                if let Some(n) = out
                    && let Some(k) = (0..lp.segs.len()).max_by(|&i, &j| lp.segs[i].start().dot(*n).total_cmp(&lp.segs[j].start().dot(*n)))
                {
                    lp.segs.rotate_left(k);
                }
                let len = crate::geom2::length(&lp.segs);
                let Some(start) = lp.segs.first().map(|s| s.start()) else { continue };
                if len <= crate::geom2::TOL {
                    continue;
                }
                if let Some(q) = path.pos() {
                    path.rapid([q[0], q[1], retract.max(q[2])]);
                }
                path.rapid([start.x, start.y, retract]);
                path.down_from(start, retract, top);
                // Down round the loop at the pitch a lap, then once round flat at the bottom.
                let rest = path.ramp_on_loop(&lp.segs, top, bottom, (pitch / len).atan());
                path.segs_at(&rest, bottom);
                if offsets.last() == Some(o) {
                    path.segs_at(&crate::contour::first_part(&rest, overlap), bottom);
                }
            }
        }
        if let Some(q) = path.pos() {
            path.rapid([q[0], q[1], retract.max(q[2])]);
        }
    }
    Ok((path.finish(clearance), findings))
}
