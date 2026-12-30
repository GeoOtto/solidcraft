//! Trace: the tool's centre runs along chosen edges or curves of the work plane, with no side
//! offset, at every depth level. Plan: `cam-plan/Plan - Bore and Trace (2026-12-06).md`.
//!
//! **Chains.** The picked curves come in any order and either way round; they are joined end to
//! end where their ends are within [`JOIN_TOL`] (a gap is bridged with a straight line), into
//! open and closed chains.
//!
//! **Depths.** Each chain is cut at each depth from the top down by the stepdown, staying down
//! between levels: an open chain runs there and back, a closed one runs round. A ramp angle
//! ramps along the chain into each level (back and forth along an open chain as often as it is
//! too short for the ramp, round a closed one); without one, it plunges at the plunge feed.
//! This is the slot's linking ([`crate::slot`]), with the closed case added.
//!
//! **Chamfer.** With a chamfer, the last level is where a pointed tool's tip is `width / tan a`
//! below the top (`a` half the tip angle: [`crate::chamfer::chamfer_geometry`], the formula
//! Chamfer2d uses; less half a flat at the tip), so the cone meets the top face `width` from the edge. A trace has no side
//! shift, so a tip offset would cut a chamfer of another width than the one asked: a nonzero tip
//! offset is refused by name.
//!
//! **Axial offset.** Moves the last level down by that much (up when negative).
//!
//! **Gouging.** A trace cuts where it is told. With the tool's centre on a part edge, Post's
//! gouge check names it every time (George's warn-and-post rule); that is expected.
//!
//! **Free-form curves.** Lines and arcs only: a spline is fitted to arcs before it comes here
//! (the shared fit, within half the operation's tolerance), and refused here as
//! [`ToolpathError::FreeForm`].

use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, Passes, Tool};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::chamfer::{chamfer_geometry, tip_flat};
use crate::clip;
use crate::fixtures::KeepOut;
use crate::geom2::split_full_circles;
use crate::slot::{along_chain, check_chain};
use crate::{Feeds, Stop, ToolpathError, check_passes, depth_levels};

/// Ends this close (mm) are joined into one chain.
pub const JOIN_TOL: f64 = 0.01;

/// A gap smaller than this (mm) is closed without a bridging line.
const SAME: f64 = 1e-9;

/// One chain of curves end to end; `closed` when it ends where it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub segs: Vec<Seg2>,
    pub closed: bool,
}

/// What the operation asks, read from `Strategy::Trace`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TraceSpec {
    /// Extra depth on the last level (mm; negative raises it).
    pub axial_offset: f64,
    /// `(width, tip_offset)` (mm): the chamfer a pointed tool cuts along the curves. The tip
    /// offset must be 0 on a trace.
    pub chamfer: Option<(f64, f64)>,
}

/// Joins `curves` (each one picked edge or curve: segments end to end) into chains, in pick
/// order where they can be: each chain grows from the first unused curve at both ends.
pub fn join_chains(curves: &[Vec<Seg2>]) -> Vec<Chain> {
    let pieces: Vec<&Vec<Seg2>> = curves.iter().filter(|c| !c.is_empty()).collect();
    let mut used = vec![false; pieces.len()];
    let mut out = Vec::new();
    for first in 0..pieces.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut segs: Vec<Seg2> = pieces[first].clone();
        // Grow at the end, then at the start, until nothing more joins.
        while let (Some(head), Some(tail)) = (segs.first().map(|s| s.start()), segs.last().map(|s| s.end())) {
            if head.dist(tail) <= JOIN_TOL && (segs.len() > 1 || segs.first().is_some_and(is_full_circle)) {
                break;
            }
            let Some((i, at_end, flip)) = nearest(&pieces, &used, head, tail) else { break };
            used[i] = true;
            let piece: Vec<Seg2> = if flip { pieces[i].iter().rev().map(|s| s.reversed()).collect() } else { pieces[i].clone() };
            if at_end {
                bridge(&mut segs, piece.first().map(|s| s.start()));
                segs.extend(piece);
            } else {
                let mut joined = piece;
                bridge(&mut joined, Some(head));
                joined.extend(segs);
                segs = joined;
            }
        }
        let closed = match (segs.first().map(|s| s.start()), segs.last().map(|s| s.end())) {
            (Some(h), Some(t)) => {
                let closes = h.dist(t) <= JOIN_TOL && (segs.len() > 1 || segs.first().is_some_and(is_full_circle));
                if closes {
                    bridge(&mut segs, Some(h));
                }
                closes
            }
            _ => false,
        };
        out.push(Chain { segs, closed });
    }
    out
}

/// The unused piece nearest to joining the chain: `(index, joins at the chain's end, reversed)`.
fn nearest(pieces: &[&Vec<Seg2>], used: &[bool], head: Vec2, tail: Vec2) -> Option<(usize, bool, bool)> {
    let mut best: Option<(f64, usize, bool, bool)> = None;
    for (i, p) in pieces.iter().enumerate() {
        if used[i] {
            continue;
        }
        let (Some(s), Some(e)) = (p.first().map(|s| s.start()), p.last().map(|s| s.end())) else { continue };
        for (gap, at_end, flip) in
            [(tail.dist(s), true, false), (tail.dist(e), true, true), (head.dist(e), false, false), (head.dist(s), false, true)]
        {
            if gap <= JOIN_TOL && best.is_none_or(|b| gap < b.0) {
                best = Some((gap, i, at_end, flip));
            }
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

/// Ends `segs` at `to` with a short straight line when it ends farther than [`SAME`] from it.
fn bridge(segs: &mut Vec<Seg2>, to: Option<Vec2>) {
    let (Some(from), Some(to)) = (segs.last().map(|s| s.end()), to) else { return };
    if from.dist(to) > SAME {
        segs.push(Seg2::Line { a: from, b: to });
    }
}

fn is_full_circle(s: &Seg2) -> bool {
    matches!(*s, Seg2::Arc { sweep, .. } if sweep.abs() >= std::f64::consts::TAU - 1e-9)
}

/// Trace moves along `curves` (joined into chains), and the findings (none of its own: a trace
/// cuts where it is told).
pub fn trace(
    curves: &[Vec<Seg2>],
    spec: &TraceSpec,
    passes: &Passes,
    tool: &Tool,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let (chains, at, levels) = prepare(curves, spec, passes, tool)?;
    let mut path = Path::new(*feeds);
    for chain in &chains {
        stop.check()?;
        along_chain(&mut path, &chain.segs, chain.closed, &levels, &at, feeds, true, stop)?;
    }
    Ok((path.finish(passes.clearance_height), Vec::new()))
}

/// [`trace`] among fixtures (cam-plan "Plan - Fixture keep-out", path following, as
/// [`crate::slot::slot_around`] does it): with `passes` lifted over the fixtures by the caller,
/// each chain is cut at each depth where it stays out of `keep`'s `K(z)`; a stretch that would
/// enter one is left out, the tool lifting at the keep-out's edge and coming back down past it,
/// and named by one [`FindingKind::FixtureBlocked`] with its length at the last depth. A trace
/// clear of every fixture is exactly [`trace`].
#[allow(clippy::too_many_arguments)]
pub fn trace_around<K: Regions>(
    kernel: &K,
    curves: &[Vec<Seg2>],
    spec: &TraceSpec,
    passes: &Passes,
    tool: &Tool,
    keep: &KeepOut,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let (chains, at, levels) = prepare(curves, spec, passes, tool)?;
    let fence_at = |z: f64| stop.check().and_then(|()| keep.at(kernel, z));
    let fences = levels.iter().map(|&z| fence_at(z)).collect::<Result<Vec<_>, _>>()?;
    let mut clear = true;
    for chain in &chains {
        for fence in fences.iter().filter(|f| !f.is_empty()) {
            clear &= clip::clear_of(kernel, &chain.segs, fence, stop)?;
        }
    }
    if clear {
        return trace(curves, spec, passes, tool, feeds, stop);
    }
    let mut path = Path::new(*feeds);
    let mut findings = Vec::new();
    for chain in &chains {
        let segs = split_full_circles(chain.segs.clone());
        let mut z_above = at.top;
        for (i, (&z, fence)) in levels.iter().zip(&fences).enumerate() {
            stop.check()?;
            path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
            for r in clip::runs(kernel, &segs, chain.closed, fence, stop)? {
                match &r.dropped {
                    Some(fixture) => {
                        if i + 1 == levels.len()
                            && let Some(p) = r.segs.first().map(|s| s.start())
                        {
                            let kind = FindingKind::FixtureBlocked { fixture: fixture.clone(), length: r.len() };
                            findings.push(Finding { at: [p.x, p.y, z], kind });
                        }
                    }
                    None => {
                        let from_above = Passes { top: z_above, ..at.clone() };
                        along_chain(&mut path, &r.segs, false, &[z], &from_above, feeds, false, stop)?;
                    }
                }
            }
            z_above = z;
        }
    }
    Ok((path.finish(passes.clearance_height), findings))
}

/// The chains of `curves`, the passes with the trace's own bottom, and its depth levels.
fn prepare(curves: &[Vec<Seg2>], spec: &TraceSpec, passes: &Passes, tool: &Tool) -> Result<(Vec<Chain>, Passes, Vec<f64>), ToolpathError> {
    check_passes(passes)?;
    let chains = join_chains(curves);
    if chains.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    for chain in &chains {
        check_chain(&chain.segs)?;
    }
    let (at, levels) = levels(spec, passes, tool)?;
    Ok((chains, at, levels))
}

/// The passes with the trace's own bottom, and its depth levels.
pub(crate) fn levels(spec: &TraceSpec, passes: &Passes, tool: &Tool) -> Result<(Passes, Vec<f64>), ToolpathError> {
    if !spec.axial_offset.is_finite() {
        return Err(ToolpathError::Parameter { name: "axial offset", value: spec.axial_offset });
    }
    let bottom = match spec.chamfer {
        Some((width, tip_offset)) => {
            if tip_offset != 0.0 {
                // The axis stays on the edge: an offset tip would cut a chamfer `tip_offset *
                // tan a` wider than asked.
                return Err(ToolpathError::Parameter { name: "chamfer tip offset (a trace has none)", value: tip_offset });
            }
            let Some(tip) = tool.tip_angle else {
                return Err(ToolpathError::Parameter { name: "tool tip angle (none, for a chamfer)", value: f64::NAN });
            };
            // On the edge the flat cuts its own radius of the width.
            let flat = tip_flat(tool);
            if flat >= width {
                return Err(ToolpathError::Parameter { name: "chamfer width (not over half the flat at the tool's tip)", value: width });
            }
            let (depth, _) = chamfer_geometry(width - flat, tip_offset, tip / 2.0, tool.diameter / 2.0, flat)?;
            passes.top - depth
        }
        None => passes.bottom,
    } - spec.axial_offset;
    let at = Passes { bottom, ..passes.clone() };
    let levels = depth_levels(&at)?;
    Ok((at, levels))
}
