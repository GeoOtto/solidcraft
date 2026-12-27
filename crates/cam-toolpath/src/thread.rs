//! Thread milling: a thread mill orbits each hole (or boss) on a helix, one lead per orbit, in
//! radial passes to full depth and axial steps up the thread. Plan:
//! `cam-plan/Plan - Thread milling (2026-12-06).md`.
//!
//! **Slots.** A thread of `n` starts, pitch `p` and lead `L = n p` is cut as turns. Seen at the
//! hole's +X side, a groove crest of some start passes every `p` up the hole; slot `j` is the turn
//! of the groove that starts there at height `base + j p` (start `j mod n`) and rises `L` over one
//! orbit. A tool whose teeth are spaced at `p`, its tip (lowest tooth crest) at `base + j0 p`,
//! sweeps slots `j0 .. j0 + t` in one orbit, each tooth its own slot, whatever the starts. So
//! every start above the bottom turn is cut by stepping `j0`. The thread is the slots `0 .. N`,
//! `N = ceil((top - base) / p)`.
//!
//! **The bottom turn of each start.** Start `s`'s groove also runs below its first slot: it is
//! at `base` a fraction `s / n` of a turn earlier, at the angle `-360° s / n` (right hand; `+` for
//! left). So the bottom pass of start `s` begins there, at `base`, and runs along the groove: a
//! one-tooth mill's helix for start `s` starts at its own angle, and a multi-tooth mill adds, after
//! its slot-0 step, one short pass per start `n - 1 .. 1` from that angle up to the slot's +X
//! point. In that order a tooth above the tip only meets groove already cut (by the slot-0 step
//! or by a later start's short pass), and every start is cut down to `base` all the way round.
//!
//! **Steps.** With `m` teeth per step (George: "you can't tell it to do multiple steps"), the
//! steps are `ceil(N / m)`, one orbit each, `m` slots apart, the last overlapping its neighbour
//! when `m` does not divide `N`. When the step uses fewer teeth than the tool has, the steps run
//! from the top down, so the teeth above the `m` in use only pass through grooves already cut (or
//! above the top) and each step cuts with `m` teeth. When it uses them all, the steps run the way
//! the orbits go (up for a climbing right-hand internal thread).
//!
//! **Single-profile mills** (one tooth) cut each start as one continuous helix, one lead a turn,
//! with one lead arc in and one out, instead of a step per turn.
//!
//! **Base.** The lead arcs go an eighth of a lead below the orbit they join (they follow the
//! helix as the tool's centre turns 45° about the hole), so the lowest slot starts that far above
//! `bottom`: no tooth goes below `bottom`.
//!
//! **Direction.** With M03, climb orbits counter-clockwise inside a hole and clockwise round a
//! boss; conventional reverses the orbit. A right-hand groove rises going counter-clockwise seen
//! from above, so a pass goes up when its orbit and the hand agree and down otherwise; the groove
//! keeps its hand either way.
//!
//! **Compensation at the control** (Wear and Inverse wear). Only the orbits that size the thread,
//! at full depth and the spring pass, carry G41/G42, each on its own: on along a level straight,
//! then the lead arc, the helix, the arc off, and off along the straight after it. Inside, the
//! straight is as long as the orbit's radius, which starts it no further from the hole's centre
//! than the lead arc starts. A note says how much wear the tightest lead arc has room for.
//!
//! **Feeds.** The path is the tool centre's; the cutting feed is the feed at the cutting edge, so
//! the posted feed is scaled by `(D - d) / D` inside and `(D + d) / D` outside (`D` the major
//! diameter, `d` the tool's). With [`ThreadFeed::ToolCenter`] the cutting feed is posted as given.
//! Either way a note on the operation names the feed at the other place, once for each size.

use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{CompSide, Finding, FindingKind, Move, MoveRole, ThreadDirection, ThreadFeed, ThreadHand, Tool, ToolKind, comp_notes};
use std::f64::consts::{PI, TAU};

/// How far a thread mill's profile angle may be from 60° when the depth is the 60° default.
pub const PROFILE_ANGLE_TOLERANCE_DEG: f64 = 0.5;

use crate::build::Path;
use crate::comp::LEAD_MIN;
use crate::{Feeds, Stop, ToolpathError};

/// A hole to thread inside, or a boss to thread outside, in the frame's XY plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadHole {
    pub at: Vec2,
    /// Z of the hole's (or boss's) top face.
    pub top: f64,
    /// How deep the hole (or the boss) goes below `top`, mm.
    pub depth: f64,
    /// The hole's diameter (internal: the drilled minor diameter) or the boss's (external: the
    /// stock diameter), mm.
    pub diameter: f64,
}

/// What the operation asks, read from `Strategy::ThreadMill`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadSpec {
    pub internal: bool,
    pub pitch: f64,
    pub hand: ThreadHand,
    pub starts: u32,
    pub major_diameter: Option<f64>,
    pub thread_depth: Option<f64>,
    pub top: Option<f64>,
    pub bottom: Option<f64>,
    pub teeth_per_step: Option<u32>,
    pub radial_passes: u32,
    pub spring_pass: bool,
    pub direction: ThreadDirection,
    pub feed_at: ThreadFeed,
}

/// The default thread depth for a 60° profile: internal 5/8 H, external 17/24 H, H = 0.866 p.
pub const INTERNAL_DEPTH_PER_PITCH: f64 = 0.5413;
pub const EXTERNAL_DEPTH_PER_PITCH: f64 = 0.6134;

/// Room beyond the boss the external lead-in starts from (mm).
pub const LEAD_CLEARANCE: f64 = 0.5;

/// The shortest straight (mm, .020 in) a thread's compensation may come on over. The tool has far
/// less room in the drilled hole than a [`LEAD_MIN`] takes; under Wear the control moves the tool by
/// the wear alone, which this is well past.
pub const COMP_STRAIGHT_MIN: f64 = 0.508;

/// Most slots (pitches of thread) one hole may have.
pub const MAX_SLOTS: usize = 10_000;

/// The heights over a hole: absolute Z of the retract plane above each hole and the clearance
/// height between holes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadHeights {
    pub retract_above: f64,
    pub clearance: f64,
}

/// The thread mill's teeth, checked against the thread.
struct Teeth {
    count: u32,
}

fn teeth(tool: &Tool, pitch: f64) -> Result<Teeth, ToolpathError> {
    if tool.kind != ToolKind::ThreadMill {
        return Err(ToolpathError::NotAThreadMill { tool: tool.id.clone(), number: tool.number });
    }
    let count = tool.thread_teeth.unwrap_or(1);
    if count == 0 {
        return Err(ToolpathError::Parameter { name: "thread mill teeth", value: 0.0 });
    }
    if count > 1 {
        // A multi-tooth mill cuts its own pitch: on another thread it would cut a wrong thread.
        match tool.thread_pitch {
            Some(tp) if (tp - pitch).abs() <= 1e-6 => {}
            other => {
                return Err(ToolpathError::ToothPitch { tool: tool.id.clone(), number: tool.number, tooth_pitch: other.unwrap_or(0.0), pitch });
            }
        }
    }
    Ok(Teeth { count })
}

fn positive(name: &'static str, v: f64) -> Result<f64, ToolpathError> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(ToolpathError::Parameter { name, value: v }) }
}

/// Whether passes orbit counter-clockwise, and whether that orbit rises.
pub fn orbit(internal: bool, hand: ThreadHand, direction: ThreadDirection) -> (bool, bool) {
    let climb_ccw = internal;
    let ccw = match direction {
        ThreadDirection::Climb => climb_ccw,
        ThreadDirection::Conventional => !climb_ccw,
    };
    let up = ccw == (hand == ThreadHand::Right);
    (ccw, up)
}

/// The tip slots of the steps, bottom up: `ceil(slots / m)` of them, the first at 0 and the
/// last at `slots - m`.
pub fn step_slots_up(slots: usize, m: usize) -> Vec<usize> {
    let m = m.clamp(1, slots.max(1));
    let mut out: Vec<usize> = (0..slots).step_by(m).collect();
    if let Some(last) = out.last_mut() {
        *last = (*last).min(slots.saturating_sub(m));
    }
    out
}

/// The tip slots of the steps, top down: `ceil(slots / m)` of them, the last at 0.
pub fn step_slots(slots: usize, m: usize) -> Vec<usize> {
    let m = m.clamp(1, slots.max(1));
    let mut out = Vec::new();
    let mut j = slots.saturating_sub(m);
    loop {
        out.push(j);
        if j == 0 {
            break;
        }
        j = j.saturating_sub(m);
    }
    out
}

/// How fast the tool's centre moves for each unit its cutting edge does, cutting a thread of
/// `major` diameter at full depth with a tool of `tool` diameter.
pub fn centre_per_edge(internal: bool, major: f64, tool: f64) -> f64 {
    if internal { (major - tool) / major } else { (major + tool) / major }
}

/// The feed the program carries, the tool centre's, for a cutting feed `cutting` measured at
/// `feed_at` (see [`centre_per_edge`]). For the form too, so it shows what will be posted.
pub fn centre_feed(cutting: f64, feed_at: ThreadFeed, internal: bool, major: f64, tool: f64) -> f64 {
    match feed_at {
        ThreadFeed::CuttingEdge => cutting * centre_per_edge(internal, major, tool),
        ThreadFeed::ToolCenter => cutting,
    }
}

/// The note naming the feed the person did not type: the centre's when the feed is at the cutting
/// edge, the edge's when it is at the centre.
fn feed_note(cutting: f64, centre: f64, feed_at: ThreadFeed, per_edge: f64) -> FindingKind {
    match feed_at {
        ThreadFeed::CuttingEdge => {
            FindingKind::note("The tool's center feeds at {} a minute, so its cutting edge feeds at {} a minute", &[centre, cutting])
        }
        ThreadFeed::ToolCenter => FindingKind::note(
            "The tool's cutting edge feeds at {} a minute: the {} a minute asked for is at its center",
            &[centre / per_edge, cutting],
        ),
    }
}

/// The tooth-tip radius of radial pass `k` of `passes` (1-based), from `start` to `end`, with
/// equal chip area per pass (a V profile's area grows with the square of its depth).
pub fn pass_radius(start: f64, end: f64, k: u32, passes: u32) -> f64 {
    start + (end - start) * (f64::from(k) / f64::from(passes.max(1))).sqrt()
}

/// Compensation at the control (Wear or Inverse wear) for [`thread_mill`]'s holes.
#[derive(Clone, Copy, Debug)]
pub struct ThreadComp<'a> {
    /// The holes cut without it, a fixture being where their leads would go: each is named.
    pub without: &'a [ThreadHole],
}

/// The moves for threading `holes`, and a finding for each hole skipped.
pub fn thread_mill(
    holes: &[ThreadHole],
    spec: &ThreadSpec,
    tool: &Tool,
    feeds: &Feeds,
    heights: ThreadHeights,
    comp: Option<ThreadComp<'_>>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    if holes.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let p = positive("thread pitch", spec.pitch)?;
    if spec.starts == 0 {
        return Err(ToolpathError::Parameter { name: "thread starts", value: 0.0 });
    }
    if spec.radial_passes == 0 {
        return Err(ToolpathError::Parameter { name: "radial passes", value: 0.0 });
    }
    let teeth = teeth(tool, p)?;
    let m = match spec.teeth_per_step {
        Some(0) => return Err(ToolpathError::Parameter { name: "teeth per step", value: 0.0 }),
        Some(m) if m > teeth.count => return Err(ToolpathError::Parameter { name: "teeth per step (more than the tool has)", value: f64::from(m) }),
        Some(m) => m,
        None => teeth.count,
    };
    let lead = p * f64::from(spec.starts);
    let n_starts = spec.starts as usize;
    // A right-hand groove rises counter-clockwise; a left-hand one clockwise.
    let g = if spec.hand == ThreadHand::Right { 1.0 } else { -1.0 };
    let tool_r = positive("tool diameter", tool.diameter)? / 2.0;
    let depth = match spec.thread_depth {
        Some(d) => positive("thread depth", d)?,
        None if spec.internal => INTERNAL_DEPTH_PER_PITCH * p,
        None => EXTERNAL_DEPTH_PER_PITCH * p,
    };
    // The default depths are a 60° thread's: a mill of another angle would cut a wrong thread.
    if spec.thread_depth.is_none()
        && let Some(a) = tool.profile_angle
        && !((a - PI / 3.0).abs() <= PROFILE_ANGLE_TOLERANCE_DEG.to_radians())
    {
        return Err(ToolpathError::ProfileAngle { tool: tool.id.clone(), number: tool.number, degrees: a.to_degrees() });
    }
    if let Some(d) = spec.major_diameter {
        positive("major diameter", d)?;
    }
    for (name, v) in [("retract height above the hole", heights.retract_above), ("clearance height", heights.clearance)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v });
        }
    }
    positive("retract height above the hole", heights.retract_above)?;
    let (ccw, up) = orbit(spec.internal, spec.hand, spec.direction);
    let mut path = Path::new(*feeds);
    let mut findings = Vec::new();
    let mut said_feeds = Vec::new();
    // The tightest lead arc run under compensation, and the thread it is in.
    let (mut wear_room, mut wear_at) = (f64::INFINITY, [0.0; 3]);
    // A mill whose record gives no teeth is cut as if it had one, which is safe but slow: said, so
    // a count lost on the way in is seen (comparison part 5, 2026-12-22).
    if tool.thread_teeth.is_none()
        && let Some(h) = holes.first()
    {
        let text = "The tool does not say how many teeth it has, so it cuts one thread a turn. If it has more, set its teeth to cut in fewer turns";
        findings.push(Finding { at: [h.at.x, h.at.y, spec.top.unwrap_or(h.top)], kind: FindingKind::note(text, &[]) });
    }
    for hole in holes {
        stop.check()?;
        let hole_r = positive("hole diameter", hole.diameter)? / 2.0;
        let top = spec.top.unwrap_or(hole.top);
        let bottom = spec.bottom.unwrap_or(hole.top - hole.depth);
        if !(top.is_finite() && bottom.is_finite() && bottom < top) {
            return Err(ToolpathError::Parameter { name: "thread bottom (not below its top)", value: bottom });
        }
        // Tooth-tip radii: from the hole wall (or the boss) to full depth.
        let (r_start, r_end, major_r) = if spec.internal {
            let major_r = spec.major_diameter.map_or(hole_r + depth, |d| d / 2.0);
            // The default major takes the hole as modelled at the tap drill. A hole modelled at
            // the thread's own size would be cut oversize by twice the depth: said on the hole
            // (Verify Vera on #437).
            if spec.major_diameter.is_none() {
                let text = "Thread major diameter {} assumed: it takes the hole as modelled at the tap drill size. If the hole is modelled at the thread size, set the major diameter";
                findings.push(Finding { at: [hole.at.x, hole.at.y, top], kind: FindingKind::note(text, &[2.0 * major_r]) });
            }
            (hole_r, major_r, major_r)
        } else {
            let major_r = spec.major_diameter.map_or(hole_r, |d| d / 2.0);
            (hole_r, major_r - depth, major_r)
        };
        if spec.internal && r_end <= r_start {
            return Err(ToolpathError::Parameter { name: "major diameter (not above the hole's)", value: 2.0 * r_end });
        }
        if !spec.internal && (r_end >= r_start || r_end <= 0.0) {
            return Err(ToolpathError::Parameter { name: "thread minor diameter (not inside the boss)", value: 2.0 * r_end });
        }
        let centre_at = [hole.at.x, hole.at.y, top];
        // Inside, the tool must go down the drilled hole.
        if spec.internal && tool_r >= hole_r - 1e-3 {
            findings.push(Finding { at: centre_at, kind: FindingKind::TooNarrow { needs: 2.0 * tool_r + 2e-3 } });
            continue;
        }
        let base = bottom + lead / 8.0;
        let slots_f = ((top - base) / p - 1e-9).ceil();
        if slots_f < 1.0 {
            return Err(ToolpathError::Parameter { name: "thread length (under an eighth of a lead)", value: top - bottom });
        }
        if slots_f > MAX_SLOTS as f64 {
            return Err(ToolpathError::TooManyPasses);
        }
        let slots = slots_f as usize;
        let lowest_tip = bottom;
        // The holder face must stay above the hole's top.
        if tool.body_length > 0.0 && lowest_tip + tool.body_length < hole.top {
            findings.push(Finding { at: [hole.at.x, hole.at.y, hole.top - tool.body_length], kind: FindingKind::Unreached });
            continue;
        }
        let final_r = if spec.internal { r_end - tool_r } else { r_end + tool_r };
        if spec.internal
            && let Some(needs) = neck_needs(tool, final_r, lowest_tip, hole.top)
            && needs > 2.0 * hole_r
        {
            findings.push(Finding { at: centre_at, kind: FindingKind::TooNarrow { needs } });
            continue;
        }
        let per_edge = centre_per_edge(spec.internal, 2.0 * major_r, 2.0 * tool_r);
        let feed = centre_feed(feeds.cutting, spec.feed_at, spec.internal, 2.0 * major_r, 2.0 * tool_r);
        // Once for each size of thread: holes of one size share it.
        if !said_feeds.iter().any(|f: &f64| (f - per_edge).abs() <= 1e-9) {
            said_feeds.push(per_edge);
            findings.push(Finding { at: centre_at, kind: feed_note(feeds.cutting, feed, spec.feed_at, per_edge) });
        }
        let mut radii: Vec<f64> = (1..=spec.radial_passes).map(|k| pass_radius(r_start, r_end, k, spec.radial_passes)).collect();
        if spec.spring_pass {
            radii.push(r_end);
        }
        let lead_arc = lead_arc(spec.internal, 2.0 * hole_r, final_r, tool_r);
        // Never shorter than the lead arc: wear past what there is room for is then always more
        // than an arc the tool runs inside of, which the control alarms on.
        let straight = if spec.internal { final_r } else { lead_arc.max(LEAD_MIN) };
        let comped = comp.is_some_and(|c| straight >= COMP_STRAIGHT_MIN && !c.without.contains(hole));
        if comp.is_some() && !comped {
            findings.push(Finding { at: centre_at, kind: FindingKind::note(comp_notes::NO_ROOM, &[]) });
        }
        if comped && lead_arc < wear_room {
            (wear_room, wear_at) = (lead_arc, centre_at);
        }
        let side = if spec.direction == ThreadDirection::Climb { CompSide::Left } else { CompSide::Right };
        // The passes that size the thread: the last radial one, and its spring pass.
        let sizing = spec.radial_passes as usize - 1;
        let retract = hole.top + heights.retract_above;
        let clearance = heights.clearance.max(retract);
        path.section("thread", false);
        let orbit_sign = if ccw { 1.0 } else { -1.0 };
        let mut highest_tip = f64::NEG_INFINITY;
        let mut last_exit: Option<f64> = None;
        for run in runs(slots, n_starts, teeth.count as usize, m as usize, up) {
            // Along the groove from its low end (`back` n-ths of a turn before the slot's +X
            // point) for `turns` whole turns more.
            let frac = run.turns as f64 + run.back as f64 / n_starts as f64;
            let z_low = base + (run.slot as f64 - run.back as f64) * p;
            let rise = frac * lead;
            let a_low = -g * TAU * run.back as f64 / n_starts as f64;
            let (z_from, z_to, a0) = if up { (z_low, z_low + rise, a_low) } else { (z_low + rise, z_low, a_low + g * TAU * frac) };
            let sweep = orbit_sign * TAU * frac;
            for (pass, tip_r) in radii.iter().enumerate() {
                stop.check()?;
                let r = if spec.internal { tip_r - tool_r } else { tip_r + tool_r };
                // Outside, a pass that starts at another angle than the last one ended goes
                // round the boss over the retract plane.
                let direct = spec.internal || last_exit.is_some_and(|e| same_angle(e, a0));
                let comp = (comped && pass >= sizing).then_some((side, straight));
                let high =
                    helix(&mut path, hole, spec.internal, r, tool_r, (a0, sweep), (z_from, z_to), lead, feed, (retract, clearance), direct, comp);
                highest_tip = highest_tip.max(high);
                last_exit = Some(a0 + sweep);
            }
        }
        // The teeth above the tip cut too: with material above the thread's top, say how high.
        let crest = highest_tip + f64::from(teeth.count - 1) * p;
        if top < hole.top - 1e-9 && crest > top + 1e-6 {
            findings.push(Finding {
                at: [hole.at.x, hole.at.y, crest.min(hole.top)],
                kind: FindingKind::note(
                    "The cutter's upper teeth cut {} above the thread's top here, into material left above it",
                    &[crest.min(hole.top) - top],
                ),
            });
        }
        if let Some(q) = path.pos() {
            path.rapid([q[0], q[1], retract.max(q[2])]);
        }
    }
    if wear_room.is_finite() {
        findings.push(Finding { at: wear_at, kind: FindingKind::note(comp_notes::WEAR_ROOM, &[wear_room]) });
    }
    let clearance = heights.clearance;
    Ok((path.finish(clearance), findings))
}

/// One pass along the groove: the tip's slot, how many n-ths of a turn before the slot's +X
/// point it starts (at `base + (slot - back) p`), and the whole turns it goes on from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub slot: usize,
    pub back: usize,
    pub turns: usize,
}

/// Whether two angles (radians) are the same direction.
fn same_angle(a: f64, b: f64) -> bool {
    let d = (a - b).rem_euclid(TAU);
    d < 1e-9 || TAU - d < 1e-9
}

/// The runs of a thread of `slots` slots and `starts` starts, in cutting order. A one-tooth mill
/// cuts each start in one run from `base`; a multi-tooth mill one turn a step, the slot-0 step
/// followed by each other start's bottom piece, starts `n - 1` down to 1.
pub fn runs(slots: usize, starts: usize, teeth: usize, m: usize, up: bool) -> Vec<Run> {
    let starts = starts.max(1);
    if teeth <= 1 {
        return (0..starts).map(|s| Run { slot: s, back: s, turns: slots.saturating_sub(s).div_ceil(starts) }).collect();
    }
    let steps = if m < teeth {
        step_slots(slots, m)
    } else if up {
        step_slots_up(slots, m)
    } else {
        let mut v = step_slots_up(slots, m);
        v.reverse();
        v
    };
    let mut out = Vec::new();
    for j in steps {
        out.push(Run { slot: j, back: 0, turns: 1 });
        if j == 0 {
            out.extend((1..starts).rev().map(|s| Run { slot: s, back: s, turns: 0 }));
        }
    }
    out
}

/// The hole diameter the neck and shank need at the deepest orbit, where they are below the
/// hole's top; `None` when only the flutes go into the hole.
fn neck_needs(tool: &Tool, orbit_r: f64, lowest_tip: f64, hole_top: f64) -> Option<f64> {
    let neck_r = tool.neck_diameter.unwrap_or(tool.shaft_diameter).max(0.0) / 2.0;
    let shank_r = tool.shaft_diameter.max(0.0) / 2.0;
    let mut needs: Option<f64> = None;
    if lowest_tip + tool.flute_length < hole_top {
        needs = Some(2.0 * (orbit_r + neck_r));
    }
    if tool.shoulder_length > tool.flute_length && lowest_tip + tool.shoulder_length < hole_top {
        needs = Some(needs.unwrap_or(0.0).max(2.0 * (orbit_r + shank_r)));
    }
    needs
}

/// The radius of the lead arcs on to and off an orbit of radius `r`, of a hole or a boss of
/// `diameter` cut by a tool of radius `tool_r`.
fn lead_arc(internal: bool, diameter: f64, r: f64, tool_r: f64) -> f64 {
    if internal { r / 2.0 } else { (diameter / 2.0 + LEAD_CLEARANCE + tool_r - r).max(r / 2.0).max(LEAD_CLEARANCE) }
}

/// One pass: in to the orbit on a lead arc, round the hole from the angle `a0` by `sweep`
/// (radians, counter-clockwise positive; in arcs of at most half a turn) from `z_from` to `z_to`,
/// out on a lead arc. Inside: down the hole's centre and back to it. Outside: from and back to
/// points clear of the boss. With `comp`, compensation on this side comes on over a straight of
/// this length into the lead arc, and goes off over one out of it. `direct`: already below the retract plane on this pass's side.
/// Returns the highest Z the tip reaches.
#[allow(clippy::too_many_arguments)]
fn helix(
    path: &mut Path,
    hole: &ThreadHole,
    internal: bool,
    r: f64,
    tool_r: f64,
    (a0, sweep): (f64, f64),
    (z_from, z_to): (f64, f64),
    lead: f64,
    feed: f64,
    (retract, clearance): (f64, f64),
    direct: bool,
    comp: Option<(CompSide, f64)>,
) -> f64 {
    let c = hole.at;
    let s = if sweep >= 0.0 { 1.0 } else { -1.0 };
    let a1 = a0 + sweep;
    // A point given in the frame where the orbit's start (or end) is on +X.
    let at = |a: f64, x: f64, y: f64| Vec2::new(c.x + x * a.cos() - y * a.sin(), c.y + x * a.sin() + y * a.cos());
    let rise = z_to - z_from;
    // The lead arc: a quarter turn of radius rho tangent to the orbit where it starts (ends).
    let rho = lead_arc(internal, hole.diameter, r, tool_r);
    let arc_c = if internal { r - rho } else { r + rho };
    // How far the tool centre turns about the hole along a lead arc: its share of the rise.
    let turn = (rho / arc_c).atan();
    let z_lead = rise.signum() * lead * turn / TAU;
    // Entry point (behind the start along the motion) and exit point (ahead of the end).
    let p_in = at(a0, arc_c, -s * rho);
    let p_out = at(a1, arc_c, s * rho);
    // Where the straights the compensation goes on and off over start and end, in line with the arcs.
    let far = |straight: f64| if internal { arc_c - straight } else { arc_c + straight };
    let (from, to) = comp.map_or((p_in, p_out), |(_, l)| (at(a0, far(l), -s * rho), at(a1, far(l), s * rho)));
    let (z_in, z_out) = (z_from - z_lead, z_to + z_lead);
    let plunge = path.plunge_feed();
    if internal {
        path_enter(path, c, z_in, retract, clearance, plunge, true);
        path.tagged(MoveRole::LeadIn, |path| path.line([from.x, from.y, z_in], feed));
    } else {
        path_enter(path, from, z_in, retract, clearance, plunge, direct);
    }
    if let Some((side, _)) = comp {
        path.tagged(MoveRole::LeadIn, |path| {
            path.compensation(Some(side));
            path.line([p_in.x, p_in.y, z_in], feed);
        });
    }
    // Inside, the arc turns with the orbit about its own centre; outside, against it.
    let lead_ccw = if internal { s > 0.0 } else { s < 0.0 };
    let lead_sweep = if lead_ccw { PI / 2.0 } else { -PI / 2.0 };
    path.tagged(MoveRole::LeadIn, |path| {
        path.seg(&Seg2::Arc { center: at(a0, arc_c, 0.0), radius: rho, start: a0 - s * PI / 2.0, sweep: lead_sweep }, z_in, z_from, feed)
    });
    let arcs = ((sweep.abs() / PI) - 1e-9).ceil().max(1.0) as usize;
    let per = sweep / arcs as f64;
    for i in 0..arcs {
        let z0 = z_from + rise * i as f64 / arcs as f64;
        let z1 = if i + 1 == arcs { z_to } else { z_from + rise * (i + 1) as f64 / arcs as f64 };
        // The helix cuts the thread (not a ramp).
        path.tagged(MoveRole::Cut, |path| path.seg(&Seg2::Arc { center: c, radius: r, start: a0 + per * i as f64, sweep: per }, z0, z1, feed));
    }
    let a_out = if internal { a1 } else { a1 + PI };
    path.tagged(MoveRole::LeadOut, |path| {
        path.seg(&Seg2::Arc { center: at(a1, arc_c, 0.0), radius: rho, start: a_out, sweep: lead_sweep }, z_to, z_out, feed);
        if comp.is_some() {
            path.compensation(None);
        }
        if comp.is_some() || !internal {
            // Outside: beside the exit, clear of the boss, for the next pass.
            path.line([to.x, to.y, z_out], feed);
        }
        if internal {
            path.line([c.x, c.y, z_out], feed);
        }
    });
    z_in.max(z_out).max(z_from).max(z_to)
}

/// To `p` at `z`: down the open space from the retract plane, or, already below it at `p`'s
/// side, straight along.
fn path_enter(path: &mut Path, p: Vec2, z: f64, retract: f64, clearance: f64, plunge: f64, direct: bool) {
    match path.pos() {
        Some(q) if direct && q[2] < retract - 1e-9 => {
            // Between passes of one hole: inside, at the centre; outside, beside the entry.
            path.line([p.x, p.y, q[2]], plunge);
            path.line([p.x, p.y, z], plunge);
        }
        _ => path.retract_and_enter(p, z, retract, clearance),
    }
}
