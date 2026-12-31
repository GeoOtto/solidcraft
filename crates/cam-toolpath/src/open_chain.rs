//! 2D contour along an open chain of picked edges (a front-only or back-only contour): the
//! tool runs along the chain on one side, offset by its radius and the stock to leave, from
//! past one free end to past the other, instead of round the whole loop the edges lie on.
//!
//! **Side.** The engine reads which side of the chain is air at the cut level (Verify Vera,
//! 2026-12-20: `Side::Outside` is the air side, `Side::Inside` the metal side, `Side::On` the
//! tool centre on the chain). It hands each chain over with the area whose boundary holds it
//! ([`OpenChain::area`]: the flat face's loop) and whether the tool runs outside that area.
//!
//! **Path.** The area is offset exactly by the tool radius plus stock (grown, or shrunk), and the
//! stretch of the offset boundary between the chain's two ends is kept: outside corners come
//! round on arcs, inside corners are trimmed, as round a closed loop. Past each free end the
//! path runs straight on, along its own end direction, until it clears the stock by the tool's
//! radius and [`OPEN_RUN_OUT`], where the tool goes down and comes up in air; a lead arc on the
//! air side starts and ends each pass when a lead radius is set. Where that is long (one short
//! edge picked on a long part) or the part stands in its way, the path curves off toward the air
//! and goes straight out from there; where the part stands in the way of both, that end stops at
//! the chain and says so.
//!
//! **Passes.** Each depth from the top down, the passes from the farthest out in to the last
//! (stepovers, then finishing passes), every one in the climb direction (the metal on the
//! tool's right with M03): the tool lifts at each pass's end and comes back to the next start.
//! Among fixtures each pass is cut where it is clear of `K(z)` and named where it is not.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveRole, Passes};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::clip;
use crate::contour::{self, MAX_PASSES, StockAt};
use crate::fixtures::{KeepOut, PART_TOUCH};
use crate::geom2::{TOL, restart_loop, split_full_circles};
use crate::grow::{curves_meet, ending_at, moved_right, seg_gap, starting_at, winding};
use crate::heavy::{Heavy, Standing};
use crate::offset::{self, offset_regions_until};
use crate::remaining::Remaining;
use crate::{Cutter, Feeds, Stop, ToolpathError, check_passes, depth_levels, probe};

/// How far past the stock (beyond the tool's radius) an open chain's pass runs out (mm).
pub const OPEN_RUN_OUT: f64 = 1.0;

/// The least lead radius worth an arc (mm).
const MIN_LEAD: f64 = 0.05;

/// Said where a pass that leaves the finished wall goes on or off it without its arc.
const NO_ARC_ON_THE_WALL: &str = "No room for a lead arc here without touching the part, so the tool goes straight on or off the wall: it can leave a mark there";

/// One open chain of a 2D contour.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenChain {
    /// The area whose boundary the chain runs along (the flat face's loop, enclosing).
    pub area: Region2,
    /// The picked edges, end to end, in the direction of `area`'s boundary (the area on the
    /// chain's left).
    pub chain: Vec<Seg2>,
    /// The tool runs outside `area` (true) or inside it (false). Ignored when `on`.
    pub outside_area: bool,
    /// The tool centre runs on the chain itself (`Side::On`).
    pub on: bool,
}

/// Where the path goes past each end, as the stock gives it.
#[derive(Clone, Copy, Debug)]
pub struct RunOut<'a> {
    /// The stock's box in the operation's plane (`None`: not known; the run-out is then the tool
    /// radius and [`OPEN_RUN_OUT`] past the end, with a note).
    pub stock: Option<crate::face::Rect>,
    /// The part's prisms the run-outs must stay off.
    pub part: &'a [&'a probe::Obstacle],
    /// Whether `part` has every body of the part: not with one that couldn't be read.
    pub whole_part: bool,
    /// The contour's floor: prisms whose top is above it stand in the way.
    pub floor: f64,
}

/// The side the tool runs on, as a normal off a chain running along `t`: the area is on the
/// chain's left.
fn side_of(oc: &OpenChain, t: Vec2) -> Vec2 {
    if oc.outside_area { Vec2::new(t.y, -t.x) } else { -Vec2::new(t.y, -t.x) }
}

/// The path `d` off the chain toward the tool's side (negative: over the part), from beside the
/// chain's start to beside its end, in the chain's direction.
fn beside<K: Regions>(kernel: &K, oc: &OpenChain, d: f64, stop: Stop) -> Result<Vec<Seg2>, ToolpathError> {
    let (Some(first), Some(last)) = (oc.chain.first(), oc.chain.last()) else {
        return Err(ToolpathError::NoGeometry);
    };
    let (Some(ts), Some(te)) = (first.start_tangent().normalized(), last.end_tangent().normalized()) else {
        return Err(ToolpathError::NoGeometry);
    };
    let side = |t: Vec2| side_of(oc, t);
    let segs = if oc.on || d.abs() <= TOL {
        oc.chain.clone()
    } else {
        let off = offset_regions_until(kernel, std::slice::from_ref(&oc.area), if oc.outside_area { d } else { -d }, stop)?;
        let s = first.start() + side(ts) * d;
        let e = last.end() + side(te) * d;
        let mid_seg = &oc.chain[oc.chain.len() / 2];
        let m = mid_seg.mid() + mid_seg.start_tangent().normalized().map_or(Vec2::new(0.0, 0.0), |t| side(t) * d);
        // The offset loop passing nearest the middle of the chain's offset.
        let mut best: Option<(&Loop2, f64)> = None;
        for lp in off.iter().flat_map(|r| r.loops()) {
            let dist = lp.segs.iter().map(|g| g.distance_to(m)).fold(f64::INFINITY, f64::min);
            if best.is_none_or(|(_, b)| dist < b) {
                best = Some((lp, dist));
            }
        }
        let Some((lp, gap)) = best else { return Err(ToolpathError::ToolDoesNotFit) };
        if gap > d.abs().max(1.0) {
            return Err(ToolpathError::ToolDoesNotFit);
        }
        between(lp, s, e, m)
    };
    if segs.is_empty() { Err(ToolpathError::NoGeometry) } else { Ok(segs) }
}

/// Said where a pass beside an open edge was worked out from the picked edges alone.
pub const PICKS_ALONE_NOTE: &str =
    "The pass beside this open edge was worked out from the picked edges alone: check it where it comes near the rest of the outline";

/// Said in red where such a pass comes nearer an edge that was not picked than it should.
pub const PICKS_ALONE_NEAR: &str =
    "The pass beside this open edge comes too near an edge that was not picked and may cut into it: pick that edge too, or use a smaller tool";

/// The point of `area`'s outline that `path` comes nearest, where that is nearer than `d`.
fn too_near(path: &[Seg2], area: &Region2, d: f64) -> Option<Vec2> {
    let outline = || area.loops().flat_map(|l| &l.segs);
    let pairs = path.iter().flat_map(|p| outline().map(move |s| (seg_gap(p, s), p, s)));
    let (gap, p, s) = pairs.min_by(|a, b| a.0.total_cmp(&b.0))?;
    (gap < d.abs() - PART_TOUCH).then(|| s.point_at(s.closest_param(p.mid())))
}

/// Whether `f` is about a pass worked out from the picks alone.
fn of_picks_alone(f: &Finding) -> bool {
    match &f.kind {
        FindingKind::Note { text, .. } => text == PICKS_ALONE_NOTE,
        FindingKind::PartNotKept { why, .. } => why == PICKS_ALONE_NEAR,
        _ => false,
    }
}

/// A pass with what was said while it was made; `None` where the tool has no room for it.
type Pass = Option<(ChainPath, Vec<Finding>)>;

/// What is said of one chain's passes. The run-out notes are the same on every pass: kept from the
/// first one cut. Those of a pass worked out from the picks alone are kept whichever pass it was,
/// each once, from the pass nearest the edge (Verify Vera, 2026-12-23).
fn said_of(roughs: &[Pass], finishes: &[Pass]) -> Vec<Finding> {
    let first = roughs.iter().flatten().next().map(|(_, said)| said.as_slice()).unwrap_or_default();
    let mut out: Vec<Finding> = first.iter().filter(|f| !of_picks_alone(f)).cloned().collect();
    let all = roughs.iter().chain(finishes).rev().flatten().flat_map(|(_, said)| said);
    for f in all.filter(|f| of_picks_alone(f)) {
        if !out.iter().any(|a| a.kind == f.kind) {
            out.push(f.clone());
        }
    }
    out
}

/// [`beside`] from the picked edges alone, for an outline whose offset the kernel refuses: each
/// moved `d` toward the tool's side, joined round an outside corner by an arc about it and cut back
/// to where they meet in an inside one. `None` where two do not meet, or the path would come nearer
/// any of the picked edges than `d`.
fn beside_alone(oc: &OpenChain, d: f64) -> Option<Vec<Seg2>> {
    let by = if oc.outside_area { d } else { -d };
    let mut out: Vec<Seg2> = Vec::new();
    let mut corner: Option<(Vec2, Vec2)> = None;
    for s in oc.chain.iter().filter(|s| s.length() > TOL) {
        let mut next = moved_right(s, by)?;
        let along = s.start_tangent().normalized()?;
        if let (Some((at, before)), Some(last)) = (corner, out.last().copied()) {
            let turn = before.cross(along).atan2(before.dot(along));
            if turn * by < 0.0 && last.end().dist(next.start()) > PART_TOUCH {
                let x = curves_meet(&last, &next).into_iter().min_by(|p, q| p.dist(at).total_cmp(&q.dist(at)))?;
                *out.last_mut()? = ending_at(&last, x)?;
                next = starting_at(&next, x)?;
            } else {
                if turn * by > 0.0 && turn.abs() > 1e-6 {
                    out.push(Seg2::Arc { center: at, radius: d.abs(), start: (last.end() - at).angle(), sweep: turn });
                }
                // Corners a hair apart are bridged straight.
                let from = out.last()?.end();
                if from.dist(next.start()) > TOL {
                    out.push(Seg2::Line { a: from, b: next.start() });
                }
            }
        }
        out.push(next);
        corner = Some((s.end(), s.end_tangent().normalized()?));
    }
    let clear = out.iter().all(|p| oc.chain.iter().all(|s| seg_gap(p, s) >= d.abs() - PART_TOUCH));
    (clear && !out.is_empty()).then_some(out)
}

/// The ends of `oc` where the outline goes on smoothly past the picked edges (inside one of its
/// segments, or into the next with no corner), start first: a tool stopping there leaves its own
/// round past the end.
pub fn smooth_ends(oc: &OpenChain) -> [Option<Vec2>; 2] {
    let (Some(first), Some(last)) = (oc.chain.first(), oc.chain.last()) else { return [None; 2] };
    let same = |a: Vec2, b: Vec2| match (a.normalized(), b.normalized()) {
        (Some(a), Some(b)) => a.dot(b) > 0.0 && a.cross(b).abs() < 1e-3,
        _ => false,
    };
    let meets = |a: Vec2, b: Vec2| a.dist(b) < 1e-6;
    let segs = || oc.area.loops().flat_map(|l| l.segs.iter());
    let (s, e) = (first.start(), last.end());
    let start = segs().find(|g| meets(g.end(), s)).is_none_or(|g| same(g.end_tangent(), first.start_tangent()));
    let end = segs().find(|g| meets(g.start(), e)).is_none_or(|g| same(last.end_tangent(), g.start_tangent()));
    [start.then_some(s), end.then_some(e)]
}

/// The path of a chamfer tool's centre along `oc`, `d` off it toward the air (negative: over the
/// part), in the climb direction: no run-out, since the tool cuts the edge right beside its
/// centre, so the first and last points finish the edge's ends.
pub fn edge_path<K: Regions>(kernel: &K, oc: &OpenChain, d: f64, stop: Stop) -> Result<Vec<Seg2>, ToolpathError> {
    let mut segs = beside(kernel, oc, d, stop)?;
    if d < -TOL {
        // Over the part the path stops short of a corner by `d`: carried straight on to beside
        // the edge's own end.
        let (p, q) = (segs[0].start(), segs[segs.len() - 1].end());
        let (first, last) = (oc.chain[0], oc.chain[oc.chain.len() - 1]);
        if let (Some(t0), Some(t1)) = (first.start_tangent().normalized(), last.end_tangent().normalized()) {
            let (s, e) = (first.start() + side_of(oc, t0) * d, last.end() + side_of(oc, t1) * d);
            let on = |from: Vec2, to: Vec2, t: Vec2| {
                let v = to - from;
                v.dot(t) > TOL && (v - t * v.dot(t)).length() < 1e-6
            };
            if on(s, p, t0) {
                segs.insert(0, Seg2::Line { a: s, b: p });
            }
            if on(q, e, t1) {
                segs.push(Seg2::Line { a: q, b: e });
            }
        }
    }
    // The metal on the right of the way the tool goes, as in [`chain_path`].
    let metal_on_left = !oc.on && oc.outside_area;
    Ok(split_full_circles(if metal_on_left { segs.iter().rev().map(|s| s.reversed()).collect() } else { segs }))
}

/// `path` ([`edge_path`]'s) stopped short of an inside corner, where the outline turns toward the
/// tool past a picked end: the centre stays `reach` (the tool's radius at the top face) off the next
/// edge, where `d` off it alone cut a nick as wide as the chamfer in that edge (Fusion comparison
/// part 9, 2026-12-24). An end is left as it is where stopping short takes more than `most` off it
/// (the outline hardly turns), or leaves nothing.
pub fn off_next_edge(oc: &OpenChain, mut path: Vec<Seg2>, reach: f64, most: f64) -> Vec<Seg2> {
    let (Some(first), Some(last)) = (oc.chain.first(), oc.chain.last()) else { return path };
    let meets = |a: Vec2, b: Vec2| a.dist(b) < 1e-6;
    let segs = || oc.area.loops().flat_map(|l| l.segs.iter());
    let before = segs().find(|g| meets(g.end(), first.start())).map(|g| (g, first.start(), first.start_tangent(), -g.end_tangent()));
    let after = segs().find(|g| meets(g.start(), last.end())).map(|g| (g, last.end(), last.end_tangent(), g.start_tangent()));
    for (next, corner, along, on) in [before, after].into_iter().flatten() {
        let (Some(along), Some(on)) = (along.normalized(), on.normalized()) else { continue };
        if on.dot(side_of(oc, along)) < 1e-3 {
            continue;
        }
        let (Some(a), Some(b)) = (path.first().map(|s| s.start()), path.last().map(|s| s.end())) else { return path };
        let at_start = a.dist(corner) < b.dist(corner);
        let end = if at_start { path.first() } else { path.last() };
        let Some(end) = end.copied() else { return path };
        // From the far end of the path's last piece (0) to its end by the corner (1).
        let at = |t: f64| end.point_at(if at_start { 1.0 - t } else { t });
        let clear = |t: f64| next.distance_to(at(t)) >= reach - TOL;
        if clear(1.0) || !clear(0.0) {
            continue;
        }
        let (mut good, mut bad) = (0.0, 1.0);
        for _ in 0..50 {
            let mid = (good + bad) / 2.0;
            if clear(mid) { good = mid } else { bad = mid }
        }
        if at(good).dist(at(1.0)) > most {
            continue;
        }
        let pieces = crate::adaptive::split_at_points(&end, &[at(good)]);
        let kept = if at_start { pieces.last() } else { pieces.first() };
        let place = if at_start { path.first_mut() } else { path.last_mut() };
        if let (Some(kept), Some(place)) = (kept, place) {
            *place = *kept;
        }
    }
    path
}

/// The tool-centre path of one pass along `oc`, `d` (tool radius plus what the pass leaves) off
/// the chain, run out past both ends, in the climb direction. Findings name an end that could
/// not run out.
pub fn chain_path<K: Regions>(
    kernel: &K,
    oc: &OpenChain,
    d: f64,
    tool_radius: f64,
    run: &RunOut<'_>,
    stop: Stop,
    notes: &mut Vec<Finding>,
) -> Result<ChainPath, ToolpathError> {
    let side = |t: Vec2| side_of(oc, t);
    // On a floor (the air inside its outline) only the walls that stand over it are in the way: its
    // other edges are open, and the tool may hang out over them. Kept whole inside the outline, a
    // tool wider than a step had no pass along the step's wall, and one along a floor that narrows
    // stopped where it did. Without all of the part's walls the outline is what there is to keep to.
    let over_open_edges = || {
        let alone = if oc.on || oc.outside_area || d <= TOL || !run.whole_part || run.part.is_empty() { None } else { beside_alone(oc, d) };
        // What leans out over the floor itself, or stands on the picks, runs along them all the way: it
        // is no wall across them, and the outline's own pass goes under it just as much.
        let over_floor = |p: Vec2, metal: &Region2| oc.chain.iter().any(|s| s.distance_to(p) < 2.0 * READ_LOOSE) || overhangs(metal, &oc.area, p);
        alone.filter(|way| way.iter().all(|s| clear_of_part_but(s, d, run, &over_floor)))
    };
    let mut segs = match over_open_edges().map_or_else(|| beside(kernel, oc, d, stop), Ok) {
        // The rest of the outline stops the offset: the picked edges alone give the pass.
        Err(refused @ ToolpathError::Kernel(_)) => {
            stop.check()?;
            let Some(alone) = beside_alone(oc, d) else { return Err(refused) };
            let at = oc.chain.first().map(|s| s.start()).unwrap_or_default();
            notes.push(Finding { at: [at.x, at.y, run.floor], kind: FindingKind::note(PICKS_ALONE_NOTE, &[]) });
            // The outline's edges that were not picked: this path was never kept off them.
            if let Some(near) = too_near(&alone, &oc.area, d) {
                let body = run.part.first().map_or_else(String::new, |o| o.name.clone());
                notes.push(Finding { at: [near.x, near.y, run.floor], kind: FindingKind::PartNotKept { body, why: PICKS_ALONE_NEAR.to_string() } });
            }
            alone
        }
        made => made?,
    };
    // Run straight on past each end, along the path's own direction there.
    let (p0, p1) = (segs[0].start(), segs[segs.len() - 1].end());
    let (Some(d0), Some(d1)) = (segs[0].start_tangent().normalized(), segs[segs.len() - 1].end_tangent().normalized()) else {
        return Err(ToolpathError::NoGeometry);
    };
    let away = |t: Vec2| if oc.on { None } else { Some(side(t)) };
    let before = run_out(p0, -d0, away(d0), tool_radius, run, notes);
    let after = run_out(p1, d1, away(d1), tool_radius, run, notes);
    let mut stopped = [before.is_none(), after.is_none()];
    if let Some(out) = before {
        segs.splice(0..0, out.iter().rev().map(|s| s.reversed()));
    }
    segs.extend(after.into_iter().flatten());
    // Climb: the metal on the right of the way the tool goes. The tool's side is air, so it must
    // be on the left: the side normal at the start is the left of travel for the chain's
    // direction when the area is the metal (outside_area), so turn the path round then.
    let metal_on_left = if oc.on { false } else { oc.outside_area };
    if metal_on_left {
        segs = segs.iter().rev().map(|s| s.reversed()).collect();
        stopped.reverse();
    }
    Ok(ChainPath { segs: split_full_circles(segs), stopped, on: oc.on })
}

/// One pass's tool-centre path along an open chain.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainPath {
    pub segs: Vec<Seg2>,
    /// Whether the path's start and its end stop at the chain (the part stands in the way of the
    /// run-out) rather than out past the stock.
    pub stopped: [bool; 2],
    /// Whether the tool runs on the chain itself, with the part on both its sides.
    pub on: bool,
}

/// The stretch of `lp` from its point nearest `s` to its point nearest `e`, the way that passes
/// nearest `m`.
fn between(lp: &Loop2, s: Vec2, e: Vec2, m: Vec2) -> Vec<Seg2> {
    let near = |q: Vec2| {
        let mut best = (0, 0.0, f64::INFINITY);
        for (i, g) in lp.segs.iter().enumerate() {
            let t = g.closest_param(q);
            let dd = g.point_at(t).dist(q);
            if dd < best.2 {
                best = (i, t, dd);
            }
        }
        (best.0, best.1)
    };
    let (i, t) = near(s);
    let round = restart_loop(lp, i, t);
    // Positions along the restarted loop, from its start.
    let at = |q: Vec2| {
        let mut walked = 0.0;
        let mut best = (0.0, f64::INFINITY);
        for g in &round {
            let tt = g.closest_param(q);
            let dd = g.point_at(tt).dist(q);
            if dd < best.1 {
                best = (walked + tt * g.length(), dd);
            }
            walked += g.length();
        }
        best.0
    };
    let total: f64 = round.iter().map(|g| g.length()).sum();
    let (pe, pm) = (at(e), at(m));
    if pm <= pe || pe <= TOL || total - pe <= TOL {
        upto(&round, pe)
    } else {
        // The other way round: from the start back along the loop's end to `e`.
        after(&round, pe).iter().rev().map(|g| g.reversed()).collect()
    }
}

/// `segs` from their start up to `len` along them.
fn upto(segs: &[Seg2], len: f64) -> Vec<Seg2> {
    let mut out = Vec::new();
    let mut walked = 0.0;
    for g in segs {
        let l = g.length();
        if walked + l <= len + TOL {
            out.push(*g);
            walked += l;
            continue;
        }
        let t = ((len - walked) / l).clamp(0.0, 1.0);
        if t * l > TOL {
            out.push(g.part(0.0, t));
        }
        break;
    }
    out
}

/// `segs` from `len` along them to their end.
fn after(segs: &[Seg2], len: f64) -> Vec<Seg2> {
    let mut out = Vec::new();
    let mut walked = 0.0;
    for g in segs {
        let l = g.length();
        if walked + l <= len + TOL {
            walked += l;
            continue;
        }
        let t = ((len - walked) / l).clamp(0.0, 1.0);
        out.push(if t * l > TOL { g.part(t, 1.0) } else { *g });
        walked += l;
    }
    out
}

/// How far from `p` along the unit direction `t` the tool centre goes until the tool is clear of
/// the stock's box by [`OPEN_RUN_OUT`]: at least that much.
fn clear_after(p: Vec2, t: Vec2, tool_radius: f64, stock: Option<crate::face::Rect>) -> f64 {
    let out = tool_radius + OPEN_RUN_OUT;
    let Some(([x0, y0], [x1, y1])) = stock else { return out };
    let mut reach = f64::INFINITY;
    for (at, along, lo, hi) in [(p.x, t.x, x0 - out, x1 + out), (p.y, t.y, y0 - out, y1 + out)] {
        if at <= lo || at >= hi {
            return OPEN_RUN_OUT;
        }
        if along.abs() > 1e-9 {
            reach = reach.min(((if along > 0.0 { hi } else { lo }) - at) / along);
        }
    }
    if reach.is_finite() { reach.max(OPEN_RUN_OUT) } else { out }
}

/// The way out from an end `p` of the pass, whose direction there is `t`: straight on until clear
/// of the stock by the tool radius and [`OPEN_RUN_OUT`]. Where that is more than twice as long as
/// curving off a tool radius (and [`OPEN_RUN_OUT`]) toward the air (`away`, square to `t`) and going straight out from
/// there (one short edge picked in the middle of a long part), or the part stands in its way,
/// that shorter way is taken. `None` with a note where the part stands in the way of both.
fn run_out(p: Vec2, t: Vec2, away: Option<Vec2>, tool_radius: f64, run: &RunOut<'_>, notes: &mut Vec<Finding>) -> Option<Vec<Seg2>> {
    let hair = 10.0 * offset::BOOLEAN_TOLERANCE;
    // The tool's sweep, kept a hair off its start (where the pass meets the part's edge it
    // follows).
    let clear = |way: &[Seg2]| -> bool {
        for (i, s) in way.iter().enumerate() {
            let l = s.length();
            let s = if i == 0 && l > 2.0 * hair { s.part(hair / l, 1.0) } else { *s };
            if !clear_of_part(&s, tool_radius, run) {
                return false;
            }
        }
        true
    };
    let reach = clear_after(p, t, tool_radius, run.stock);
    let straight = vec![Seg2::Line { a: p, b: p + t * reach }];
    let curved = away.filter(|_| run.stock.is_some() && tool_radius > TOL).map(|n| {
        // A little more than the tool's radius, so the tool's inner side sweeps an arc of its own.
        let r = tool_radius + OPEN_RUN_OUT;
        let turn = if t.x * n.y - t.y * n.x > 0.0 { 1.0 } else { -1.0 };
        let arc = Seg2::Arc { center: p + n * r, radius: r, start: (-n).angle(), sweep: turn * std::f64::consts::FRAC_PI_2 };
        let q = arc.end();
        let on = clear_after(q, n, tool_radius, run.stock);
        (vec![arc, Seg2::Line { a: q, b: q + n * on }], r * std::f64::consts::FRAC_PI_2 + on)
    });
    if let Some((way, length)) = &curved
        && 2.0 * length < reach
        && clear(way)
    {
        return Some(way.clone());
    }
    // Going straight on, the tool only gets farther from what stands behind the end: a wall that
    // leans out over the pass along the picks is no part standing past them.
    let behind = |q: Vec2, _: &Region2| (q - p).dot(t) <= READ_LOOSE;
    if clear(&straight) || straight.iter().all(|s| clear_of_part_but(s, tool_radius, run, &behind)) {
        return Some(straight);
    }
    if let Some((way, _)) = curved
        && clear(&way)
    {
        return Some(way);
    }
    notes.push(Finding {
        at: [p.x, p.y, run.floor],
        kind: FindingKind::note(
            "The part stands past this end of the open contour, so the pass starts or ends here instead of running out past the stock",
            &[],
        ),
    });
    None
}

/// Whether the tool sweeping along `seg` stays off every part prism above the floor. Measured
/// from its path to the prisms' outlines, one at a time: a prism's regions may overlap one another
/// (a face's box over the section beside it), which the booleans refuse (George's bar, 2026-12-23).
/// A floor no more than [`PART_TOUCH`] over the bottom height is what the pass runs on, not a wall:
/// an imported height is rounded, and .000005 mm under a slot's floor ended the pass at both ends.
fn clear_of_part(seg: &Seg2, tool_radius: f64, run: &RunOut<'_>) -> bool {
    let reach = (tool_radius - PART_TOUCH).max(TOL);
    let near = near(seg, reach);
    let mut regions = run.part.iter().filter(|o| o.top > run.floor + PART_TOUCH).flat_map(|o| &o.regions);
    !regions.any(|r| r.loops().flat_map(|l| &l.segs).any(|s| near(s) && seg_gap(seg, s) < reach) || stands_in(r, seg.start()))
}

/// Whether a side's box comes within `reach` of `seg`'s: only such a side can come that near it.
fn near(seg: &Seg2, reach: f64) -> impl Fn(&Seg2) -> bool {
    let b = seg.bounds();
    let (low, high) = (b.min - Vec2::new(reach, reach), b.max + Vec2::new(reach, reach));
    move |s| {
        let o = s.bounds();
        o.min.x <= high.x && o.max.x >= low.x && o.min.y <= high.y && o.max.y >= low.y
    }
}

/// How far (mm) a slanted or imported wall's own box may stick out past the wall.
const READ_LOOSE: f64 = 5.0 * PART_TOUCH;

/// How finely a side of the part is looked at where only some of it counts (mm), and, where that
/// changes along it, down to how short a piece.
const PIECE: [f64; 2] = [0.25, 0.1 * PART_TOUCH];

/// [`clear_of_part`], but for the places on the part's sides that `not` says don't count.
fn clear_of_part_but(seg: &Seg2, tool_radius: f64, run: &RunOut<'_>, not: &dyn Fn(Vec2, &Region2) -> bool) -> bool {
    let reach = (tool_radius - PART_TOUCH).max(TOL);
    let in_the_way = |r: &Region2, side: &Seg2| {
        let mut pieces = vec![*side];
        while let Some(piece) = pieces.pop() {
            if seg_gap(seg, &piece) >= reach {
                continue;
            }
            let long = piece.length();
            if long <= PIECE[0] && [piece.start(), piece.mid(), piece.end()].into_iter().all(|p| not(p, r)) {
                continue;
            }
            if long <= PIECE[1] {
                return true;
            }
            pieces.extend([piece.part(0.5, 1.0), piece.part(0.0, 0.5)]);
        }
        false
    };
    let near = near(seg, reach);
    let mut regions = run.part.iter().filter(|o| o.top > run.floor + PART_TOUCH).flat_map(|o| &o.regions);
    !regions.any(|r| r.loops().flat_map(|l| &l.segs).any(|s| near(s) && in_the_way(r, s)) || stands_in(r, seg.start()))
}

/// Whether the metal of `metal` about `p`, a point on its outline, all stands over `floor`: a wall
/// leaning out over it, not one that rises beside it. A floor's outline goes round what stands on it.
fn overhangs(metal: &Region2, floor: &Region2, p: Vec2) -> bool {
    let near = 2.0 * READ_LOOSE;
    (0..8).all(|k| {
        let a = f64::from(k) * std::f64::consts::FRAC_PI_4 + 0.1;
        let q = p + Vec2::new(a.cos(), a.sin()) * near;
        // The metal last: it is the whole part's outline, the floor one pocket's.
        stands_in(floor, q) || floor.loops().flat_map(|l| &l.segs).any(|s| s.distance_to(q) < READ_LOOSE) || !stands_in(metal, q)
    })
}

/// Whether `p`, off the outline of `region`, is in its material.
pub(crate) fn stands_in(region: &Region2, p: Vec2) -> bool {
    winding(&region.outer, p) != 0 && region.holes.iter().all(|h| winding(h, p) == 0)
}

/// The lead arcs on the air side into the start and out of the end of `segs`, radius `rho`: the air is
/// on the left of travel, or on the right where the pass is run `back`.
fn leads(segs: &[Seg2], rho: f64, back: bool) -> Option<(Seg2, Seg2)> {
    if back {
        let (lead_in, lead_out) = leads(&turned_round(segs), rho, false)?;
        return Some((lead_out.reversed(), lead_in.reversed()));
    }
    let (first, last) = (segs.first()?, segs.last()?);
    let d0 = first.start_tangent().normalized()?;
    let d1 = last.end_tangent().normalized()?;
    let (p0, p1) = (first.start(), last.end());
    let lead_in = Seg2::Arc { center: p0 + d0.perp() * rho, radius: rho, start: (-d0).angle(), sweep: std::f64::consts::FRAC_PI_2 };
    let lead_out = Seg2::Arc { center: p1 + d1.perp() * rho, radius: rho, start: (-d1.perp()).angle(), sweep: std::f64::consts::FRAC_PI_2 };
    Some((lead_in, lead_out))
}

/// Whether the tool runs along `s` at `z` through air alone: past the stock's box by its radius, or
/// where it may come down at rapid all along (`beside`).
fn in_air(
    s: &Seg2,
    z: f64,
    radius: f64,
    run: &RunOut<'_>,
    beside: Option<&dyn Fn(Vec2, f64) -> Result<bool, ToolpathError>>,
) -> Result<bool, ToolpathError> {
    let steps = (s.length() / (0.25 * radius)).ceil().clamp(1.0, 64.0) as usize;
    let at = |i: usize| s.point_at(i as f64 / steps as f64);
    if let Some((lo, hi)) = run.stock
        && (0..=steps).map(at).all(|p| (lo[0] - p.x).max(p.x - hi[0]).max(lo[1] - p.y).max(p.y - hi[1]) >= radius - TOL)
    {
        return Ok(true);
    }
    let Some(beside) = beside else { return Ok(false) };
    for i in 0..=steps {
        if !beside(at(i), z)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Said where the tool comes down or goes up through a wall that leans out over the pass.
const UNDER_WALL: &str =
    "The part leans out over this end of the open contour, with no room beside it: the tool comes down or goes up through it here";

/// The way from an end `p` of a pass (whose direction there is `along`) straight off the wall to where
/// the tool can come down and go up beside the part: none needed where it already can. An error where
/// there is no such place within the tool's diameter.
fn beside_the_wall(p: Vec2, along: Vec2, back: bool, radius: f64, run: &RunOut<'_>) -> Result<Option<Seg2>, ()> {
    let clear = |q: Vec2| clear_of_part(&Seg2::Line { a: q, b: q }, radius, run);
    if clear(p) {
        return Ok(None);
    }
    let Some(along) = along.normalized() else { return Err(()) };
    let off = if back { -along.perp() } else { along.perp() };
    let step = 0.05 * radius;
    let place = (1..=40).map(|k| p + off * (f64::from(k) * step)).find(|q| clear(*q)).ok_or(())?;
    Ok(Some(Seg2::Line { a: p, b: place }))
}

/// `segs` run the other way.
fn turned_round(segs: &[Seg2]) -> Vec<Seg2> {
    segs.iter().rev().map(|s| s.reversed()).collect()
}

/// Said where a roughing or finishing pass away from an open edge had no room and the ones nearer the
/// edge are cut without it.
pub const PASS_LEFT_OUT_NOTE: &str =
    "The tool has no room for a pass farther off this edge, so it was left out: the next pass cuts its stock too, a heavier bite";

/// How much of a roughing pass is cut.
#[derive(Clone, Copy)]
enum Cut {
    /// All of it: the pass that makes the wall.
    Whole,
    /// Where stock stands; `more` when another roughing pass comes after it.
    ToStock { more: bool },
}

/// Steps (mm) a pass is lengthened by to start where the tool may come down at rapid, and the most
/// of them.
const START_STEP: f64 = 0.254;
const START_STEPS: u32 = 50;

/// `segs` begun further out on its own first straight line, by as little as lets the tool, with its
/// lead of `lead`, come down at rapid (`beside`), where the stretch added is `clear`. As it is where
/// it need not be, or can't.
fn started_out(
    segs: &[Seg2],
    lead: f64,
    beside: &dyn Fn(Vec2) -> Result<bool, ToolpathError>,
    clear: &dyn Fn(&[Seg2]) -> Result<bool, ToolpathError>,
) -> Result<Vec<Seg2>, ToolpathError> {
    let whole = || segs.to_vec();
    let Some(Seg2::Line { a, b }) = segs.first().copied() else { return Ok(whole()) };
    let Some(along) = (b - a).normalized() else { return Ok(whole()) };
    // Where the lead arc begins, from where the pass does.
    let lead = if lead > MIN_LEAD { along.perp() * lead - along * lead } else { Vec2::new(0.0, 0.0) };
    for k in 0..=START_STEPS {
        let from = a - along * (f64::from(k) * START_STEP);
        if !beside(from + lead)? {
            continue;
        }
        let added = Seg2::Line { a: from, b: a };
        if k == 0 || !clear(&[added])? {
            break;
        }
        let mut out = whole();
        if let Some(first) = out.first_mut() {
            *first = Seg2::Line { a: from, b };
        }
        return Ok(out);
    }
    Ok(whole())
}

/// Contour passes along every open chain of `chains`: `stepovers` roughing passes `stepover`
/// apart, at every depth of `passes`, then `finish_passes` `finish_stepover` apart, at the full depth
/// or as few even depths as the tool's `flutes` (mm; `None`: not known) reach, the tool
/// lifting between passes. Among fixtures (`keep`) each pass is cut where it is clear of them.
/// A pass away from an edge that the tool has no room for is left out with a note; an edge it does
/// not fit beside at all is left out in red; no moves where that is all of them.
///
/// With `remaining`, the stock before the operation, roughing passes that step in toward the edge
/// are cut only where it stands, as a closed contour's are
/// ([`contour::contour_passes_around`]), unless `full_passes`; the pass that makes the wall stays
/// whole. One that cuts a lot wider than its stepover is said ([`crate::heavy`]).
///
/// `beside` says whether the tool may come down at rapid over a place to a height
/// ([`crate::open_air::open_beside`]): a pass that starts on a straight line starts far enough out
/// for that where the way is clear.
///
/// With [`Feeds::both_ways`] every other roughing pass is run back the way the one before came, climb
/// and conventional in turn, and the tool stays down between two passes where it is clear of stock,
/// part and fixtures all the way over. The finishing passes all climb.
#[allow(clippy::too_many_arguments)]
pub fn open_chain_passes<K: Regions>(
    kernel: &K,
    chains: &[OpenChain],
    cutter: Cutter,
    passes: &Passes,
    stepovers: u32,
    finish_passes: u32,
    finish_stepover: f64,
    flutes: Option<f64>,
    run: &RunOut<'_>,
    keep: Option<&KeepOut>,
    remaining: Option<&dyn Remaining>,
    laps: impl Into<contour::Laps>,
    beside: Option<&dyn Fn(Vec2, f64) -> Result<bool, ToolpathError>>,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let contour::Laps { full_passes, repeat_finish } = laps.into();
    // One roughing pass is not trimmed: only what steps in toward the edge.
    let mut remaining = remaining.filter(|_| stepovers > 1);
    check_passes(passes)?;
    if chains.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if !(1..=MAX_PASSES).contains(&stepovers) || finish_passes > MAX_PASSES {
        return Err(ToolpathError::TooManyPasses);
    }
    if stepovers > 1 && !(passes.stepover.is_finite() && passes.stepover > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepover", value: passes.stepover });
    }
    if !(finish_stepover.is_finite() && finish_stepover >= 0.0) || (finish_passes > 1 && finish_stepover <= 0.0) {
        return Err(ToolpathError::Parameter { name: "finishing stepover", value: finish_stepover });
    }
    let stock = passes.radial_stock_to_leave;
    if cutter.radius + stock <= 0.0 {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: stock });
    }
    let finish_band = f64::from(finish_passes) * finish_stepover;
    // Stock each pass leaves, outermost first: roughing at every depth, finishing at the last (or as the flutes reach).
    let rough: Vec<f64> = (0..stepovers).rev().map(|k| stock + finish_band + f64::from(k) * passes.stepover).collect();
    let mut finish: Vec<f64> = (0..finish_passes).rev().map(|j| stock + f64::from(j) * finish_stepover).collect();
    if repeat_finish {
        finish.push(stock);
    }
    let levels = depth_levels(passes)?;
    let mut clock = solidcraft_cam_surface::stage_times::Clock::new("open contour");
    let mut notes = Vec::new();
    let mut rough_paths = Vec::new();
    let mut finish_paths = Vec::new();
    for oc in chains {
        if oc.on {
            // No side to step toward: one pass on the edge (Verify Vera on #577).
            if (stepovers > 1 || finish_passes > 0)
                && let Some(p) = oc.chain.first().map(|s| s.start())
            {
                notes.push(Finding {
                    at: [p.x, p.y, passes.bottom],
                    kind: FindingKind::note(
                        "One pass on the edge: the extra roughing and finishing passes have no side to step toward and were left out",
                        &[],
                    ),
                });
            }
            let on = chain_path(kernel, oc, 0.0, cutter.radius, run, stop, &mut notes)?;
            finish_paths.extend(repeat_finish.then(|| on.clone()));
            rough_paths.push((on, Cut::Whole));
            continue;
        }
        // Each pass with its run-out notes; `None` where the tool has no room for it.
        let along = |left: &f64| {
            let mut said = Vec::new();
            match chain_path(kernel, oc, cutter.radius + left, cutter.radius, run, stop, &mut said) {
                Ok(cp) => Ok(Some((cp, said))),
                Err(ToolpathError::ToolDoesNotFit) => Ok(None),
                Err(e) => Err(e),
            }
        };
        let mut roughs = rough.iter().map(along).collect::<Result<Vec<_>, _>>()?;
        let finishes = finish.iter().map(along).collect::<Result<Vec<_>, _>>()?;
        let p = oc.chain.first().map(|s| s.start()).unwrap_or_default();
        // The pass on the edge itself has no room: the edge is said, and the rest still cut.
        if finishes.last().or(roughs.last()).is_none_or(Option::is_none) {
            let why = "A picked edge was left out: the tool does not fit beside it".to_string();
            notes.push(Finding { at: [p.x, p.y, passes.bottom], kind: FindingKind::PickLeftOut { pick: String::new(), why } });
            continue;
        }
        if roughs.iter().chain(&finishes).any(Option::is_none) {
            notes.push(Finding { at: [p.x, p.y, passes.bottom], kind: FindingKind::note(PASS_LEFT_OUT_NOTE, &[]) });
        }
        // With no roughing pass left, the first finishing pass that fits goes down every depth, so
        // the finish never takes the whole depth at once.
        if roughs.iter().all(Option::is_none) {
            roughs = finishes.iter().find(|c| c.is_some()).cloned().into_iter().collect();
        }
        notes.extend(said_of(&roughs, &finishes));
        let count = roughs.iter().flatten().count();
        let to_finish = finishes.iter().any(Option::is_some);
        rough_paths.extend(roughs.into_iter().flatten().enumerate().map(|(k, (cp, _))| {
            let how = if k + 1 < count {
                Cut::ToStock { more: true }
            } else if to_finish {
                Cut::ToStock { more: false }
            } else {
                Cut::Whole
            };
            (cp, how)
        }));
        finish_paths.extend(finishes.into_iter().flatten().map(|(cp, _)| cp));
    }
    if rough_paths.is_empty() {
        return Ok((Vec::new(), notes));
    }
    clock.lap("the passes along the edges and their run-outs");
    let fence_at = |z: f64| stop.check().and_then(|()| keep.map(|k| k.at(kernel, z)).transpose());
    let fences = levels.iter().map(|&z| fence_at(z)).collect::<Result<Vec<_>, _>>()?;
    // The finishing passes, at as few even depths as the flutes reach.
    let finish_levels = if finish_paths.is_empty() { Vec::new() } else { crate::flute_levels(passes, flutes, cutter.corner)? };
    let finish_fences = finish_levels.iter().map(|&z| fence_at(z)).collect::<Result<Vec<_>, _>>()?;
    clock.lap("what is in the way, at every depth");
    let mut path = Path::new(*feeds);
    let mut findings = notes;
    let last = levels.len();
    let lead = passes.lead_radius;
    // Where a pass comes straight down into stock beside the part (its start was stopped), and
    // lead arcs left out because they would meet the part: each named once.
    let mut plunged: Vec<(Vec2, f64)> = Vec::new();
    let mut leads_dropped: Vec<(Vec2, bool)> = Vec::new();
    // Whether the pass being cut leaves the wall as it is to be.
    let on_the_wall = std::cell::Cell::new(finish_paths.is_empty() && passes.radial_stock_to_leave <= TOL);
    let mut under_wall: Option<(Vec2, f64)> = None;
    // One pass, and what of it was cut: every stretch, or those over `stock`.
    let mut cut = |path: &mut Path,
                   cp: &ChainPath,
                   z: f64,
                   fence: Option<&Vec<(String, Vec<Region2>)>>,
                   stock: Option<clip::InStock<'_>>,
                   record: bool,
                   back: bool|
     -> Result<Vec<Vec<Seg2>>, ToolpathError> {
        stop.check()?;
        let turned = back.then(|| ChainPath { segs: turned_round(&cp.segs), stopped: [cp.stopped[1], cp.stopped[0]], on: cp.on });
        let cp = turned.as_ref().unwrap_or(cp);
        let segs = &cp.segs[..];
        let mut ran = Vec::new();
        let runs: Vec<clip::Run> = match (stock, fence) {
            (Some(stock), f) => clip::runs_in_stock(kernel, segs, false, f.map_or(&[], |f| f), stock, stop)?,
            (None, Some(f)) if !f.is_empty() => clip::runs(kernel, segs, false, f, stop)?,
            _ => vec![clip::Run { segs: segs.to_vec(), from: 0.0, dropped: None, air: false, blocked_from: None }],
        };
        // A stretch cut out of the stock's air starts clear of it: straight down, then along the
        // pass, which goes on past the stock at its other end.
        let air_before: Vec<bool> = (0..runs.len()).map(|k| k > 0 && runs[k - 1].air).collect();
        let air_after: Vec<bool> = (0..runs.len()).map(|k| runs.get(k + 1).is_some_and(|r| r.air)).collect();
        for ((mut r, off_stock), into_air) in runs.into_iter().zip(air_before).zip(air_after) {
            if r.air {
                continue;
            }
            match &r.dropped {
                Some(fixture) => {
                    if record && let Some(p) = r.segs.first().map(|s| s.start()) {
                        findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::FixtureBlocked { fixture: fixture.clone(), length: r.len() } });
                    }
                }
                None => {
                    if let Some(beside) = beside {
                        let clear = |added: &[Seg2]| {
                            let part = added.iter().all(|s| clear_of_part(s, cutter.radius, run));
                            Ok(part && fence.map_or(Ok(true), |f| clip::clear_of(kernel, added, f, stop))?)
                        };
                        r.segs = started_out(&r.segs, if off_stock { 0.0 } else { lead }, &|p| beside(p, z), &clear)?;
                    }
                    let arcs = if lead > MIN_LEAD { leads(&r.segs, lead, back) } else { None };
                    // A lead arc beside the part (where a run-out was stopped) is left out.
                    let mut keep_arc = |arc: Seg2| -> Option<Seg2> {
                        if clear_of_part(&arc, cutter.radius, run) {
                            return Some(arc);
                        }
                        let p = arc.start();
                        match leads_dropped.iter_mut().find(|(q, _)| q.dist(p) < 1e-6) {
                            Some((_, wall)) => *wall |= on_the_wall.get(),
                            None => leads_dropped.push((p, on_the_wall.get())),
                        }
                        None
                    };
                    let (lead_in, lead_out) = match arcs {
                        Some((a, b)) => (if off_stock { None } else { keep_arc(a) }, if into_air { None } else { keep_arc(b) }),
                        None => (None, None),
                    };
                    let mut all = Vec::with_capacity(r.segs.len() + 2);
                    all.extend(lead_in);
                    all.extend(r.segs.iter().copied());
                    all.extend(lead_out);
                    // Under a wall that leans out over the pass, it comes down and goes up beside the wall.
                    if !cp.on {
                        if let Some(first) = all.first().copied() {
                            match beside_the_wall(first.start(), first.start_tangent(), back, cutter.radius, run) {
                                Ok(way) => all.splice(0..0, way.map(|s| s.reversed())).for_each(drop),
                                Err(()) => under_wall = under_wall.or(Some((first.start(), z))),
                            }
                        }
                        if let Some(last) = all.last().copied() {
                            match beside_the_wall(last.end(), last.end_tangent(), back, cutter.radius, run) {
                                Ok(way) => all.extend(way),
                                Err(()) => under_wall = under_wall.or(Some((last.end(), z))),
                            }
                        }
                    }
                    let Some(start) = all.first().map(|s| s.start()) else { continue };
                    // Straight down into stock no pass has cleared: named at its point and depth.
                    if cp.stopped[0]
                        && lead_in.is_none()
                        && segs.first().zip(r.segs.first()).is_some_and(|(s, t)| s.start().dist(t.start()) < 1e-6)
                        && !plunged.iter().any(|(q, _)| q.dist(start) < 1e-6)
                    {
                        plunged.push((start, z));
                    }
                    // On to the next pass with the tool down: over at the depth it is at, then down.
                    let from = path.pos().filter(|q| feeds.both_ways && q[2] >= z - TOL);
                    let over = from.map(|q| Seg2::Line { a: Vec2::new(q[0], q[1]), b: start });
                    let stays_down = match &over {
                        Some(s) if s.length() <= 2.0 * cutter.radius + 2.0 * lead => {
                            clear_of_part(s, cutter.radius, run)
                                && fence.map_or(Ok(true), |f| clip::clear_of(kernel, &[*s], f, stop))?
                                && in_air(s, z, cutter.radius, run, beside)?
                        }
                        _ => false,
                    };
                    if let (true, Some(q)) = (stays_down, from) {
                        path.tagged(MoveRole::Link, |p| p.line([start.x, start.y, q[2]], feeds.cutting));
                        path.line([start.x, start.y, z], feeds.plunge);
                    } else {
                        path.retract_and_enter(start, passes.top, passes.retract_height, passes.clearance_height);
                        path.line([start.x, start.y, z], feeds.plunge);
                    }
                    path.segs_at(&all, z);
                    ran.push(r.segs);
                }
            }
        }
        Ok(ran)
    };
    let mut heavy = Heavy::new(stepovers, passes.stepover, cutter.radius, remaining.map_or(0.0, contour::skin_of));
    let mut unread = None;
    let mut roughing = 0;
    // Whether there is stock to read and none of it at any depth, for any pass.
    let mut in_air = remaining.is_some() && rough_paths.iter().any(|(_, how)| matches!(how, Cut::ToStock { .. })) && !full_passes;
    let mut z_above = passes.top;
    for (i, (&z, fence)) in levels.iter().zip(&fences).enumerate() {
        path.section(&format!("depth {}", i + 1), i + 1 == last && finish_paths.is_empty());
        // The stock from this depth up to the one above: what stood higher went at the depths
        // above, whose passes are the same.
        let band_top = if i == 0 { remaining.and_then(Remaining::top).map_or(z_above, |t| t.max(z_above)) } else { z_above };
        let read = |r: &dyn Remaining| StockAt::read(kernel, r, (z, band_top.max(z)), cutter.radius, !finish_paths.is_empty(), stop);
        let at_depth = match remaining.map(read).transpose() {
            Ok(at_depth) => at_depth,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            Err(why) => {
                remaining = None;
                unread = Some(contour::stock_unread(&why));
                None
            }
        };
        let mut standing = at_depth.as_ref().map(|s| Standing::new(kernel, &s.section, cutter.radius, z));
        // Feeding across a gap this long takes no longer than the feed back down to depth.
        let short = (passes.top - z).max(0.0) * feeds.cutting / feeds.plunge;
        for (cp, how) in &rough_paths {
            let stock = match how {
                Cut::ToStock { more } if !full_passes => at_depth.as_ref().map(|s| s.for_pass(*more, short)),
                _ => None,
            };
            let trimmed = stock.is_some();
            let back = feeds.both_ways && roughing % 2 == 1;
            let ran = cut(&mut path, cp, z, fence.as_ref(), stock, i + 1 == last, back)?;
            roughing += 1;
            in_air &= !trimmed || ran.is_empty();
            if let Some(standing) = standing.as_mut() {
                standing.cut(&ran, &mut heavy, stop)?;
            }
        }
        if in_air {
            // The passes cut whole, stock or none.
            let whole = rough_paths.iter().filter(|(_, how)| !matches!(how, Cut::ToStock { .. })).map(|(cp, _)| cp).chain(&finish_paths);
            let runs = whole.map(|cp| (cp.segs.as_slice(), false));
            in_air = at_depth.as_ref().map_or(Ok(false), |s| s.misses(kernel, runs, stop))?;
        }
        z_above = z;
    }
    if !finish_paths.is_empty() {
        path.section("finish", true);
        on_the_wall.set(true);
        for cp in &finish_paths {
            for (i, (&z, fence)) in finish_levels.iter().zip(&finish_fences).enumerate() {
                cut(&mut path, cp, z, fence.as_ref(), None, i + 1 == finish_levels.len(), false)?;
            }
        }
    }
    clock.lap("the passes cut, with their leads and ways between");
    clock.report();
    if let Some((cp, _)) = rough_paths.first() {
        let p = cp.segs.first().map(|s| s.start()).unwrap_or_default();
        let without = in_air.then(|| contour::ALL_IN_AIR.to_string());
        for text in unread.into_iter().chain(without) {
            findings.push(Finding { at: [p.x, p.y, passes.bottom], kind: FindingKind::note(text, &[]) });
        }
    }
    findings.extend(heavy.finding());
    for (p, z) in plunged {
        let text = if cutter.centre_cutting == Some(false) {
            "Goes straight down into stock at this end of the open contour, beside the part that stops its run-out, with a tool that does not cut at its centre: check the entry"
        } else {
            "Goes straight down into stock at this end of the open contour: the part stands past it, so there is no room to come in from the air"
        };
        findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[]) });
    }
    if let Some((p, z)) = under_wall {
        findings.push(Finding {
            at: [p.x, p.y, z],
            kind: FindingKind::PartNotKept { body: run.part.first().map_or_else(String::new, |o| o.name.clone()), why: UNDER_WALL.to_string() },
        });
    }
    for (p, wall) in leads_dropped {
        let text = if wall { NO_ARC_ON_THE_WALL } else { "No lead arc on a roughing pass here: it would meet the part" };
        findings.push(Finding { at: [p.x, p.y, passes.bottom], kind: FindingKind::note(text, &[]) });
    }
    Ok((path.finish(passes.clearance_height), findings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_kernel::backend::Solidcore;

    #[test]
    fn a_pass_from_the_picks_alone_is_the_one_the_outline_gives() {
        // An L: along it from either side, round its outside corners
        // and into its inside one, the picked edges alone give what the whole outline's offset does.
        let pts = [(0.0, 0.0), (60.0, 0.0), (60.0, 20.0), (25.0, 20.0), (25.0, 50.0), (0.0, 50.0)].map(|(x, y)| Vec2::new(x, y));
        let area = Region2 { outer: Loop2::polygon(&pts), holes: Vec::new() };
        let chain = area.outer.segs[1..5].to_vec();
        for (outside_area, d) in [(true, 5.0), (true, 9.0), (false, 5.0)] {
            let oc = OpenChain { area: area.clone(), chain: chain.clone(), outside_area, on: false };
            let whole = beside(&Solidcore, &oc, d, Stop::NEVER).unwrap();
            let alone = beside_alone(&oc, d).unwrap();
            // The ends differ where the outline turns on past the picks; between them they agree.
            let len = |s: &[Seg2]| s.iter().map(|g| g.length()).sum::<f64>();
            assert!(alone.windows(2).all(|w| w[0].end().dist(w[1].start()) < 1e-6), "{alone:?}");
            for g in &whole {
                for t in [0.0, 0.3, 0.5, 0.8, 1.0] {
                    let p = g.point_at(t);
                    let off = alone.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                    assert!(off < 1e-6, "{p:?} is {off} off, outside {outside_area}, {d}");
                }
            }
            assert!(len(&alone) >= len(&whole) - 1e-6);
        }
        // A tool wider than the inside corner's arm is refused, never run into the other edge.
        let oc = OpenChain { area, chain, outside_area: false, on: false };
        assert!(beside_alone(&oc, 40.0).is_none());
    }

    /// One wall of a slot `width` wide and 30 deep into a 100 x 60 block, picked alone.
    fn slot_edge(width: f64) -> OpenChain {
        let pts = [(0.0, 0.0), (40.0, 0.0), (40.0, 30.0), (40.0 + width, 30.0), (40.0 + width, 0.0), (100.0, 0.0), (100.0, 60.0), (0.0, 60.0)];
        let area = Region2 { outer: Loop2::polygon(&pts.map(|(x, y)| Vec2::new(x, y))), holes: Vec::new() };
        OpenChain { chain: vec![area.outer.segs[1]], area, outside_area: true, on: false }
    }

    #[test]
    fn a_pass_from_the_picks_alone_is_measured_against_the_edges_not_picked() {
        // A 10 mm tool beside one wall of a slot. Down half the wall of one 8 wide it runs into the
        // wall across; 12 wide it clears that one, but down the whole wall not the slot's end.
        let near = |oc: &OpenChain| too_near(&beside_alone(oc, 5.0).unwrap(), &oc.area, 5.0);
        let half = |oc: OpenChain| OpenChain { chain: vec![oc.chain[0].part(0.0, 0.5)], ..oc };
        assert!((near(&half(slot_edge(8.0))).unwrap().x - 48.0).abs() < 1e-6);
        assert_eq!(near(&half(slot_edge(12.0))), None);
        assert!((near(&slot_edge(12.0)).unwrap().y - 30.0).abs() < 1e-6);
        let narrow = slot_edge(8.0);
        let side = OpenChain { chain: vec![narrow.area.outer.segs[6]], ..narrow };
        assert_eq!(near(&side), None);
        // Said though only the finishing pass came from the picks alone, once, in red.
        let at = |kind: FindingKind| Finding { at: [0.0; 3], kind };
        let pass = |said: Vec<Finding>| Some((ChainPath { segs: Vec::new(), stopped: [false; 2], on: false }, said));
        let (run_out, alone) = (at(FindingKind::note("a run-out", &[])), at(FindingKind::note(PICKS_ALONE_NOTE, &[])));
        let red = at(FindingKind::PartNotKept { body: String::new(), why: PICKS_ALONE_NEAR.to_string() });
        assert!(red.kind.holds_post());
        let roughs = [None, pass(vec![run_out.clone()]), pass(vec![run_out.clone()])];
        let finishes = [pass(vec![alone.clone(), red.clone()]), pass(vec![alone.clone(), red.clone(), run_out.clone()])];
        let said = said_of(&roughs, &finishes);
        assert_eq!(said.len(), 3, "{said:?}");
        assert!([&run_out, &alone, &red].iter().all(|f| said.contains(f)), "{said:?}");
    }

    #[test]
    fn a_pass_along_a_steps_wall_hangs_over_its_open_edge() {
        let at = |x: f64, y: f64| Vec2::new(x, y);
        let block = |name: &str, pts: &[(f64, f64)]| probe::Obstacle {
            name: name.into(),
            kind: probe::ObstacleKind::Part,
            regions: vec![Region2 { outer: Loop2::polygon(&pts.iter().map(|(x, y)| at(*x, *y)).collect::<Vec<_>>()), holes: Vec::new() }],
            bottom: 0.0,
            top: 9.0,
        };
        // A step's floor at Z0, 7 deep up to x 50 and 19 from there on, its wall behind it at y 0.
        let floor = [(0.0, 0.0), (0.0, -7.0), (50.0, -7.0), (50.0, -19.0), (90.0, -19.0), (90.0, 0.0)];
        let area = Region2 { outer: Loop2::polygon(&floor.map(|(x, y)| at(x, y))), holes: Vec::new() };
        let oc = OpenChain { chain: vec![area.outer.segs[5]], area, outside_area: false, on: false };
        let wall = block("wall", &[(0.0, 0.0), (90.0, 0.0), (90.0, 30.0), (0.0, 30.0)]);
        let across = block("across", &[(0.0, -15.0), (45.0, -15.0), (45.0, -7.0), (0.0, -7.0)]);
        let stock = Some(([0.0, -19.0], [90.0, 30.0]));
        let mut notes = Vec::new();
        // A 12 mm tool, wider than the narrow end, along the whole wall and out past both ends.
        let run = RunOut { stock, part: &[&wall], whole_part: true, floor: 0.0 };
        let cp = chain_path(&Solidcore, &oc, 6.0, 6.0, &run, Stop::NEVER, &mut notes).unwrap();
        let xs: Vec<f64> = cp.segs.iter().flat_map(|s| [s.start().x, s.end().x]).collect();
        assert!(xs.iter().any(|x| *x < -6.0) && xs.iter().any(|x| *x > 96.0), "{:?}", cp.segs);
        assert!(cp.segs.iter().all(|s| (s.start().y + 6.0).abs() < 1e-9 && (s.end().y + 6.0).abs() < 1e-9), "{:?}", cp.segs);
        assert!(notes.is_empty(), "{notes:?}");
        // With another body of the part unread nobody knows what stands over the open edges: the pass
        // keeps to the whole outline, as it does with no walls at all.
        let to_outline = |run: &RunOut| chain_path(&Solidcore, &oc, 6.0, 6.0, run, Stop::NEVER, &mut Vec::new()).map(|cp| cp.segs);
        let unread = to_outline(&RunOut { whole_part: false, ..run });
        assert_eq!(unread, to_outline(&RunOut { part: &[], ..run }));
        assert_ne!(unread, Ok(cp.segs));
        // The narrow end alone, and a second wall across it: no room there, and none is made up.
        let narrow =
            Region2 { outer: Loop2::polygon(&[(0.0, 0.0), (0.0, -7.0), (45.0, -7.0), (45.0, 0.0)].map(|(x, y)| at(x, y))), holes: Vec::new() };
        let oc = OpenChain { chain: vec![narrow.outer.segs[3]], area: narrow, outside_area: false, on: false };
        assert!(chain_path(&Solidcore, &oc, 6.0, 6.0, &run, Stop::NEVER, &mut notes).is_ok());
        let slot = RunOut { stock, part: &[&wall, &across], whole_part: true, floor: 0.0 };
        assert_eq!(chain_path(&Solidcore, &oc, 6.0, 6.0, &slot, Stop::NEVER, &mut notes), Err(ToolpathError::ToolDoesNotFit));
    }

    /// A wall leaning out over the floor beside a pass: a hair, as an imported one does, or as far as a
    /// dovetail's lip. The pass along its foot is run out past both of the floor's open ends.
    #[test]
    fn a_wall_leaning_out_over_the_pass_does_not_stop_it_short() {
        let floor = [(0.0, 0.0), (0.0, -30.0), (90.0, -30.0), (90.0, 0.0)].map(|(x, y)| Vec2::new(x, y));
        let area = Region2 { outer: Loop2::polygon(&floor), holes: Vec::new() };
        let oc = OpenChain { chain: vec![area.outer.segs[3]], area, outside_area: false, on: false };
        // Its box read a hair long at the ends too.
        let block = |y0: f64, y1: f64, e: f64| Region2 {
            outer: Loop2::polygon(&[(-e, y0), (90.0 + e, y0), (90.0 + e, y1), (-e, y1)].map(|(x, y)| Vec2::new(x, y))),
            holes: Vec::new(),
        };
        let stock = Some(([-1.0, -31.0], [91.0, 31.0]));
        for lean in [0.0, 0.012, 0.05, 0.3, 3.0] {
            // As one slab of the wall, and as the sloped face's own box beside the section behind it.
            for regions in [vec![block(-lean, 30.0, 0.0)], vec![block(0.0, 30.0, 0.0), block(-lean, 1.0, 0.02)]] {
                let wall = probe::Obstacle { name: "wall".into(), kind: probe::ObstacleKind::Part, regions, bottom: 0.0, top: 9.0 };
                let run = RunOut { stock, part: &[&wall], whole_part: true, floor: 0.0 };
                let mut notes = Vec::new();
                let cp = chain_path(&Solidcore, &oc, 6.0, 6.0, &run, Stop::NEVER, &mut notes).unwrap();
                let xs = || cp.segs.iter().flat_map(|s| [s.start().x, s.end().x]);
                assert!(xs().any(|x| x < -6.9) && xs().any(|x| x > 96.9) && notes.is_empty(), "{lean}: {:?} {notes:?}", cp.segs);
                assert!(cp.segs.iter().all(|s| (s.start().y + 6.0).abs() < 1e-9 && (s.end().y + 6.0).abs() < 1e-9), "{lean}: {:?}", cp.segs);
                // A real wall across one end still stops it there.
                let end = [(90.0, -30.0), (95.0, -30.0), (95.0, 30.0), (90.0, 30.0)].map(|(x, y)| Vec2::new(x, y));
                let end = Region2 { outer: Loop2::polygon(&end), holes: Vec::new() };
                let across = probe::Obstacle { name: "across".into(), regions: vec![end], ..wall.clone() };
                let cp = chain_path(&Solidcore, &oc, 6.0, 6.0, &RunOut { part: &[&wall, &across], ..run }, Stop::NEVER, &mut notes).unwrap();
                let xs = || cp.segs.iter().flat_map(|s| [s.start().x, s.end().x]);
                assert!(xs().all(|x| x < 84.0 + 1e-6) && !notes.is_empty(), "{lean}: {:?} {notes:?}", cp.segs);
            }
        }
    }

    #[test]
    fn picks_a_hair_apart_still_give_a_whole_pass() {
        let at = |x: f64, y: f64| Vec2::new(x, y);
        let chain = vec![Seg2::Line { a: at(0.0, 0.0), b: at(50.0, 0.0) }, Seg2::Line { a: at(50.004, 0.003), b: at(90.0, 0.003) }];
        let oc = OpenChain { area: Region2 { outer: Loop2 { segs: chain.clone() }, holes: Vec::new() }, chain, outside_area: true, on: false };
        let path = beside_alone(&oc, 5.0).unwrap();
        assert!(path.windows(2).all(|w| w[0].end().dist(w[1].start()) < 1e-6), "{path:?}");
        assert!(path.iter().all(|s| oc.chain.iter().all(|c| seg_gap(s, c) > 4.98)), "{path:?}");
    }
}
