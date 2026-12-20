//! Helical boring: a mill goes down each round hole (or round a boss) on a helix, then once round
//! flat at the bottom, in radial rings out to the wall. Plan: `cam-plan/Plan - Bore and Trace
//! (2026-12-06).md`.
//!
//! **Rings.** Inside, ring `k` puts the tool's edge at radius `rho_k` from the hole's centre,
//! from the drilled hole (or, from solid, a first ring at half the tool's radius, which also
//! cuts the centre) out to the wall less the radial stock. Rings are equally spaced, at most
//! `passes.stepover` apart and always less than the tool's diameter (minus [`OVERLAP`]), so each
//! ring's disc sweeps reach back over the ring before it and no band is left between them.
//! Outside, the rings run from the stock's outline in to the boss. The last ring is cut in
//! `finishing_passes` equal radial steps; a spring pass repeats the final radius.
//!
//! **One ring.** In on a quarter-turn lead arc at the top, down a helix at `pitch` a turn (the
//! turns made whole, so the pitch never grows), once round flat at the bottom, out on a lead
//! arc. Inside, it goes in from the hole's centre and back to it, and up the centre; outside,
//! from and back to a point beside the boss, which assumes the stock round the boss is already
//! cut (a finding says so).
//!
//! **Direction.** With M03, climb is counter-clockwise inside a hole and clockwise round a boss;
//! conventional turns the other way.

use cad_geom::det::DetMath;
use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, Passes, Tool, ToolKind};
use std::f64::consts::PI;

use crate::build::Path;
use crate::{Feeds, Stop, ToolpathError};

/// How much less than the tool's diameter rings may be apart (mm): consecutive rings overlap.
pub const OVERLAP: f64 = 0.01;
/// The smallest orbit a ring may have (mm): below it the tool would only plunge.
pub const MIN_ORBIT: f64 = 0.01;
/// Room beyond the stock the outside lead-in starts from (mm).
pub const LEAD_CLEARANCE: f64 = 0.5;
/// Most rings (and helix turns) one hole may have.
pub const MAX_RINGS: usize = 10_000;
/// The default pitch: this share of the tool's diameter a turn (the operation form shows the
/// same number, from `cam_model::defaults`).
pub use solidcraft_cam_model::defaults::BORE_PITCH_SHARE as DEFAULT_PITCH_SHARE;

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
    /// Whether the picked face is a whole cylinder. A half hole or a slot end is not bored.
    pub full: bool,
}

/// What the operation asks, read from `Strategy::Bore`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoreSpec {
    pub internal: bool,
    /// Depth a turn (mm); `None`: [`DEFAULT_PITCH_SHARE`] of the tool's diameter.
    pub pitch: Option<f64>,
    pub finishing_passes: u32,
    pub spring_pass: bool,
    pub climb: bool,
    /// The tool's radial-width limit (mm, its preset's stepover); `None`: the stepover in use.
    /// A ring wider than this is cut and named ([`FindingKind::EngagementOverLimit`]).
    pub ae_limit: Option<f64>,
}

/// The default pitch for a tool: 10% of its diameter a turn.
pub fn default_pitch(tool_diameter: f64) -> f64 {
    solidcraft_cam_model::defaults::bore_pitch(tool_diameter)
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

fn positive(name: &'static str, v: f64) -> Result<f64, ToolpathError> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(ToolpathError::Parameter { name, value: v }) }
}

fn finite(name: &'static str, v: f64) -> Result<f64, ToolpathError> {
    if v.is_finite() { Ok(v) } else { Err(ToolpathError::Parameter { name, value: v }) }
}

/// The moves for boring `holes`, and a finding for each hole skipped or assumed.
pub fn bore(
    holes: &[BoreHole],
    spec: &BoreSpec,
    passes: &Passes,
    tool: &Tool,
    feeds: &Feeds,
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
    let top = finite("top", passes.top)?;
    let bottom = finite("bottom", passes.bottom)? + finite("axial stock to leave", passes.axial_stock_to_leave)?;
    if bottom >= top {
        return Err(ToolpathError::Parameter { name: "bottom (not below the top)", value: passes.bottom });
    }
    let stock = finite("radial stock to leave", passes.radial_stock_to_leave)?;
    let retract = finite("retract height", passes.retract_height)?.max(top);
    let clearance = finite("clearance height", passes.clearance_height)?.max(retract);
    let lead_r = finite("lead radius", passes.lead_radius)?.max(0.0);
    let step = if passes.stepover.is_finite() && passes.stepover > 0.0 { passes.stepover } else { r };
    let step = step.min(d - OVERLAP).max(OVERLAP);
    let ae_limit = match spec.ae_limit {
        Some(a) => positive("radial width limit", a)?,
        None => step,
    };
    let turns = ((top - bottom) / pitch - 1e-9).ceil().max(1.0);
    if turns > MAX_RINGS as f64 {
        return Err(ToolpathError::TooManyPasses);
    }
    let turns = turns as usize;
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
        // The holder must stay above the top.
        if tool.body_length > 0.0 && bottom + tool.body_length < top {
            findings.push(Finding { at: [hole.at.x, hole.at.y, top - tool.body_length], kind: FindingKind::Unreached });
            continue;
        }
        // Inside, the hole that is there now, used only when it reaches the bottom (above it the
        // centre is still metal) and is wide enough that every ring's edge stays at least
        // `r + MIN_ORBIT` out: a ring inside that would have no orbit and cut past the wall.
        let pilot = hole
            .start_diameter
            .map(|s| s / 2.0)
            .filter(|s| hole.start_bottom.is_none_or(|z| z.is_finite() && z <= bottom + 1e-9) && s.is_finite() && *s >= r + MIN_ORBIT);
        let edges = if spec.internal {
            let end = wall - stock;
            if end - r < MIN_ORBIT {
                findings.push(Finding { at: at3, kind: FindingKind::TooNarrow { needs: 2.0 * (r + stock + MIN_ORBIT) } });
                continue;
            }
            match pilot {
                // Open wide enough to orbit in: rings from the hole that is there.
                Some(open) if open < end => ring_edges(open, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?,
                Some(_) => vec![end],
                // From solid (or a pilot too small to orbit in, which the first ring swallows):
                // the first ring at half the tool's radius also cuts the centre.
                None => {
                    let first = 1.5 * r;
                    if first >= end {
                        vec![end]
                    } else {
                        [vec![first], ring_edges(first, end, step, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?].concat()
                    }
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
        // What is open before the first ring: the drilled hole (inside; one already as wide as
        // the ring leaves it nothing to cut, Verify Vera on #468), the stock's outline (outside),
        // or nothing (from solid: the first ring is a full-width cut).
        let mut open = if spec.internal { pilot } else { Some(hole.start_diameter.map_or(wall + stock, |s| (s / 2.0).max(wall + stock))) };
        for edge in &edges {
            // Only the stock the ring takes away counts: inside, from what is open out to its
            // edge; outside, from its edge out to what is open.
            let width = open.map_or(d, |o| (if spec.internal { edge - o } else { o - edge }).max(0.0));
            if width > ae_limit + 1e-9 {
                let rc = if spec.internal { edge - r } else { edge + r };
                findings.push(Finding {
                    at: [hole.at.x + rc, hole.at.y, top],
                    kind: FindingKind::EngagementOverLimit {
                        angle: ring_engagement(spec.internal, rc, r, open),
                        limit: (1.0 - ae_limit / r).clamp(-1.0, 1.0).det_acos(),
                        length: 2.0 * PI * rc * (turns + 1) as f64,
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
        path.section("bore", false);
        for edge in &edges {
            stop.check()?;
            let rc = if spec.internal { edge - r } else { edge + r };
            ring(&mut path, hole.at, spec.internal, rc, outer + r, lead_r, ccw, (top, bottom), turns, feeds.cutting, (retract, clearance));
        }
        if let Some(q) = path.pos() {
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
    c.clamp(-1.0, 1.0).det_acos()
}

/// One ring at orbit radius `rc` round `c`: lead arc in at `top`, `turns` helical turns down to
/// `bottom`, a flat circle there, lead arc out, and away. `outside_clear` is how far from the
/// centre the outside entry must be.
#[allow(clippy::too_many_arguments)]
fn ring(
    path: &mut Path,
    c: Vec2,
    internal: bool,
    rc: f64,
    outside_clear: f64,
    lead_r: f64,
    ccw: bool,
    (top, bottom): (f64, f64),
    turns: usize,
    feed: f64,
    (retract, clearance): (f64, f64),
) {
    let s = if ccw { 1.0 } else { -1.0 };
    let plunge = path.plunge_feed();
    // The lead arc: a quarter turn of radius rho tangent to the orbit at its +X point.
    let rho = if internal {
        if lead_r > 0.0 { lead_r.min(rc / 2.0) } else { rc / 2.0 }
    } else {
        lead_r.max(outside_clear + LEAD_CLEARANCE - rc).max(LEAD_CLEARANCE)
    };
    let arc_c = if internal { rc - rho } else { rc + rho };
    let lead_centre = Vec2::new(c.x + arc_c, c.y);
    let p_in = Vec2::new(c.x + arc_c, c.y - s * rho);
    let p_out = Vec2::new(c.x + arc_c, c.y + s * rho);
    let lead_ccw = if internal { ccw } else { !ccw };
    let lead_sweep = if lead_ccw { PI / 2.0 } else { -PI / 2.0 };
    match path.pos() {
        // Inside, between rings: back up the cleared centre to the top.
        Some(q) if internal && q[2] < retract - 1e-9 => path.line([c.x, c.y, top], plunge),
        _ if internal => path.retract_and_enter(c, top, retract, clearance),
        // Outside: down beside the boss, at the plunge feed.
        _ => path.retract_and_enter(p_in, top, retract, clearance),
    }
    path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |path| {
        if internal {
            path.line([p_in.x, p_in.y, top], feed);
        }
        path.seg(&Seg2::Arc { center: lead_centre, radius: rho, start: -s * PI / 2.0, sweep: lead_sweep }, top, top, feed);
    });
    // Down in half turns, then once round flat.
    let halves = 2 * turns;
    let drop = (top - bottom) / halves as f64;
    for i in 0..halves {
        let start = if i % 2 == 0 { 0.0 } else { PI };
        let z0 = top - drop * i as f64;
        let z1 = if i + 1 == halves { bottom } else { z0 - drop };
        // The helix down cuts the bore (not a ramp onto it).
        path.tagged(solidcraft_cam_model::MoveRole::Cut, |path| path.seg(&Seg2::Arc { center: c, radius: rc, start, sweep: s * PI }, z0, z1, feed));
    }
    for start in [0.0, PI] {
        path.seg(&Seg2::Arc { center: c, radius: rc, start, sweep: s * PI }, bottom, bottom, feed);
    }
    let a_out = if internal { 0.0 } else { PI };
    path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |path| {
        path.seg(&Seg2::Arc { center: lead_centre, radius: rho, start: a_out, sweep: lead_sweep }, bottom, bottom, feed);
        if internal {
            path.line([c.x, c.y, bottom], feed);
        } else {
            path.line([p_out.x, p_out.y, bottom], feed);
        }
    });
    if !internal {
        path.rapid([p_out.x, p_out.y, retract]);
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
    let mut path = Path::new(*feeds);
    let mut findings = Vec::new();
    for (wall, out) in walls {
        stop.check()?;
        let at = wall.outer.segs.first().map(|s| s.start()).unwrap_or_default();
        let at3 = [at.x, at.y, top];
        // The holder must stay above the top.
        if tool.body_length > 0.0 && bottom + tool.body_length < top {
            findings.push(Finding { at: [at.x, at.y, top - tool.body_length], kind: FindingKind::Unreached });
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
                    limit: (1.0 - ae_limit / r).clamp(-1.0, 1.0).det_acos(),
                    length: 0.0,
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
                path.line([start.x, start.y, top], feeds.plunge);
                // Down round the loop at the pitch a lap, then once round flat at the bottom.
                let rest = path.ramp_on_loop(&lp.segs, top, bottom, (pitch / len).det_atan());
                path.segs_at(&rest, bottom);
            }
        }
        if let Some(q) = path.pos() {
            path.rapid([q[0], q[1], retract.max(q[2])]);
        }
    }
    Ok((path.finish(clearance), findings))
}
