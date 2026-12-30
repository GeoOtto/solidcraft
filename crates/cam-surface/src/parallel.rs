//! Parallel finishing: straight passes a stepover apart, at an angle, each followed over the part
//! with every move proved clear ([`crate::path::follow`]), inside a region the tool's centre may
//! cover.
//!
//! Which way a pass cuts (`CutDirection`): passes step towards +Y′ (Y turned by the angle), so the
//! material still to cut lies on the +Y′ side of each pass. With the spindle turning clockwise seen
//! from above, the cutter climbs when the material is on its right: the pass runs towards −X′.
//! Conventional runs towards +X′. Both runs alternately, and stays down between passes only where
//! the move across is proved clear.
//!
//! Links lift the tool straight up to the link height (a straight lift is always clear: every piece
//! of the tool is open upward, so the tool raised lies inside the tool's own upward sweep), cross at
//! a height above the whole part's bounds, and come down over the next pass's start, the last
//! stretch at the plunge feed.

use solidcraft_cam_model::{CutDirection, Finding, FindingKind, Move, MoveKind, MoveRole};

use crate::path::follow;
use crate::search::MoveCheck;
use crate::stack::{Part, Stack};
use crate::{Stop, SurfaceError, search::Surface};

/// Most passes one operation may make (memory bound).
pub const MAX_PASSES: usize = 100_000;

/// What a parallel finishing pass is asked for, in the toolpath's frame (mm, radians).
#[derive(Clone, Debug, PartialEq)]
pub struct Parallel {
    /// Distance between passes, measured flat (across the passes).
    pub stepover: f64,
    /// The passes' direction, counter-clockwise from +X seen from +Z.
    pub angle: f64,
    /// The tip never goes below this.
    pub floor: f64,
    /// How far the path may stand from the exact one, never into the part.
    pub tolerance: f64,
    /// The link height asked for: links cross at this, or above the whole part, whichever is
    /// higher.
    pub link_z: f64,
    /// Above a pass's start, the height the plunge feed starts from (a distance, positive).
    pub plunge_from: f64,
    pub direction: CutDirection,
    /// mm/min.
    pub feed: f64,
    pub plunge_feed: f64,
    /// Smooth each pass with lines and arcs within this tolerance (mm), every fitted move proved
    /// by [`crate::smooth::SurfaceGuard`]; `None` for no smoothing. The caller runs the strategy at
    /// the operation's tolerance minus this, so the smoothed path keeps the operation's.
    pub smoothing: Option<f64>,
}

/// The passes and what the strategy has to say about them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Planned {
    pub moves: Vec<Move>,
    pub findings: Vec<Finding>,
    /// How far apart in height (mm) contours down a wall were made, and where the first cuts. `None`
    /// where none were.
    pub stepped: Option<(f64, [f64; 3])>,
}

const AXIS: [f64; 3] = [0.0, 0.0, 1.0];
/// .001 in, mm.
const THOUSANDTH: f64 = 0.0254;

/// Said in red where the bottom height holds the tool's round end off the picked faces ({the bottom},
/// {how far off}, {the bottom that finishes them}).
pub const HELD_UP: &str = "The bottom height ({}) stops the ball or corner radius up to {} above the picked faces, so stock is left on them. A bottom height of {} finishes them";

/// How many chord sags a smoothed pass rides above the heights followed.
const LIFT_SAGS: f64 = 2.0;

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { kind, to, axis: AXIS, feed, role: Default::default() }
}

/// The stretches of the line `y′ = c` (in the turned frame) inside `region` (loops of the tool
/// centre's region in the turned frame, even-odd), as `x′` intervals.
pub(crate) fn stretches(region: &[Vec<[f64; 2]>], c: f64) -> Vec<(f64, f64)> {
    let mut xs = Vec::new();
    for lp in region {
        for k in 0..lp.len() {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            // Half-open in y, so a vertex on the line is counted once.
            if (a[1] <= c) != (b[1] <= c) {
                let t = (c - a[1]) / (b[1] - a[1]);
                xs.push(a[0] + (b[0] - a[0]) * t);
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs.as_chunks::<2>().0.iter().map(|w| (w[0], w[1])).collect()
}

/// Parallel passes over `part` with `stack`, inside `region` (closed loops the tool's centre may be
/// in, in the toolpath frame's XY: outer loops counter-clockwise, holes clockwise).
pub fn parallel(part: &dyn Surface, stack: &Stack, region: &[Vec<[f64; 2]>], s: &Parallel, stop: Stop) -> Result<Planned, SurfaceError> {
    for (name, v) in [
        ("stepover", s.stepover),
        ("angle", s.angle),
        ("floor", s.floor),
        ("tolerance", s.tolerance),
        ("link height", s.link_z),
        ("plunge height", s.plunge_from),
        ("feed", s.feed),
        ("plunge feed", s.plunge_feed),
    ] {
        if !v.is_finite() {
            return Err(SurfaceError::Parameter { name, value: v });
        }
    }
    if !(s.stepover > 0.0) {
        return Err(SurfaceError::Parameter { name: "stepover", value: s.stepover });
    }
    if !(s.tolerance > 0.0) {
        return Err(SurfaceError::Parameter { name: "tolerance", value: s.tolerance });
    }
    if s.plunge_from < 0.0 || s.feed <= 0.0 || s.plunge_feed <= 0.0 {
        return Err(SurfaceError::Parameter { name: "feed or plunge height", value: s.feed.min(s.plunge_feed).min(s.plunge_from) });
    }
    crate::region::check_region(region)?;
    let (cs, sn) = (s.angle.cos(), s.angle.sin());
    let turn = |p: [f64; 2]| [p[0] * cs + p[1] * sn, -p[0] * sn + p[1] * cs];
    let back = |q: [f64; 2]| [q[0] * cs - q[1] * sn, q[0] * sn + q[1] * cs];
    let turned: Vec<Vec<[f64; 2]>> = region.iter().map(|lp| lp.iter().map(|&p| turn(p)).collect()).collect();
    let Some((lo, hi)) =
        turned.iter().flatten().fold(None, |acc: Option<(f64, f64)>, p| Some(acc.map_or((p[1], p[1]), |(a, b)| (a.min(p[1]), b.max(p[1])))))
    else {
        return Ok(Planned::default());
    };
    let count = ((hi - lo) / s.stepover).ceil();
    if !(count < MAX_PASSES as f64) {
        return Err(SurfaceError::Parameter { name: "stepover (too many passes)", value: s.stepover });
    }
    let n = count.max(1.0) as usize;
    let spacing = (hi - lo) / n as f64;
    // The lines on the region's lowest and highest points would only touch it: nudge them in.
    let nudge = 1e-9 * (1.0 + lo.abs().max(hi.abs()));
    // Above the whole part, with room for the grown flutes' bottom below the tip.
    let link_z = part.bounds().map_or(s.link_z, |b| (b.max[2] + stack.below_tip() + s.tolerance).max(s.link_z));
    let flutes = stack.only(Part::Flutes);

    if let Some(t) = s.smoothing
        && !(t.is_finite() && t > 0.0 && t <= solidcraft_cam_smooth::MAX_TOLERANCE)
    {
        return Err(SurfaceError::Parameter { name: "smoothing tolerance", value: t });
    }
    // The passes' lines, in cutting order.
    let mut lines: Vec<([f64; 2], [f64; 2])> = Vec::new();
    let mut forward = true;
    for k in 0..=n {
        let c = (lo + spacing * k as f64).clamp(lo + nudge, hi - nudge);
        let mut runs = stretches(&turned, c);
        let towards_plus = match s.direction {
            CutDirection::Climb => false,
            CutDirection::Conventional => true,
            CutDirection::Both => forward,
        };
        if !towards_plus {
            runs.reverse();
        }
        for (x0, x1) in runs {
            if x1 - x0 <= s.tolerance {
                continue;
            }
            lines.push(if towards_plus { (back([x0, c]), back([x1, c])) } else { (back([x1, c]), back([x0, c])) });
        }
        forward = !forward;
    }
    // Each line followed over the part: a line's heights depend on nothing but the line, so the
    // lines are followed on every core at once and joined afterwards in their order.
    stop.check()?;
    stop.report(0.0);
    let flag = stop.flag();
    let total = lines.len().max(1) as f64;
    let followed = solidcraft_cam_par::try_map_watched(
        lines.len(),
        |i| {
            let stop = Stop::quiet(flag);
            let Some(&(a, b)) = lines.get(i) else { return Ok(None) };
            let f = follow(part, stack, a, b, s.floor, s.tolerance, stop)?;
            let held = held(part, &flutes, &f.held, s, stop)?;
            Ok(Some((f, held)))
        },
        &mut |started| stop.report(0.9 * started as f64 / total),
    )?;
    let mut out = Planned::default();
    // Where each pass's cutting moves start: smoothing never joins two passes, or a pass and its link.
    let mut pass_starts = Vec::new();
    let mut last: Option<[f64; 3]> = None;
    // With smoothing, each pass rides `lift` above the heights followed: the arc proof lowers the
    // tool by its chords' sag and widens it as much, so a pass sitting exactly on the part would
    // refuse nearly every arc. On a slope at angle a the widened, lowered tool reaches s(sin a +
    // cos a) into the face along its normal and a raise h moves it out by h cos a, so h must be
    // at least s(1 + tan a): twice the sag clears slopes up to 45 degrees (Verify Vera).
    // The bound, for an op tolerance T (Verify Vera's ruling: a distance along the surface's
    // normal, as every other smoothing reads it): the follow is within T/2 above the drop (so
    // within T/2 along the normal), the lift is T/4 straight up (at most T/4 along the normal),
    // and the fit, with the rest of the smoothing tolerance, is within T/4 in 3D of the raised
    // points. So every smoothed point is within T of the drop path in 3D, and the arc proof and
    // the verify keep it from ever going below the part.
    let lift = s.smoothing.map_or(0.0, |t| (LIFT_SAGS * crate::smooth::SAG_SHARE * s.tolerance).min(0.5 * t));
    // Only where the tool touches a face picked, if some were.
    let mut followed: Vec<_> = followed.into_iter().flatten().collect();
    if crate::picked::only_some(part) {
        let passes = followed.iter_mut().map(|(f, _)| std::mem::take(&mut f.points)).collect();
        let (runs, held_up) = crate::picked::only_picked_over(part, stack, passes, back([0.0, spacing]), s.floor, s.tolerance, stop)?;
        if let Some(h) = held_up {
            // Down to a whole thousandth of an inch, as lengths are shown: typed as read, it finishes.
            let lowest = (h.lowest / THOUSANDTH - 1e-6).floor() * THOUSANDTH;
            let lengths = vec![s.floor, s.floor - lowest, lowest];
            out.findings.push(Finding { at: h.at, kind: FindingKind::LeftUncut { why: HELD_UP.to_string(), lengths } });
        }
        // A pass held up off the picked faces the whole way has no stretch left: said all the same.
        for ((_, held), runs) in followed.iter_mut().zip(&runs) {
            if runs.is_empty() {
                out.findings.extend(held.take());
            }
        }
        followed = followed
            .into_iter()
            .zip(runs)
            .flat_map(|((f, held), runs)| {
                // What was said of the pass is said once, with its first stretch.
                let mut said = Some((f, held));
                runs.into_iter().map(move |points| match said.take() {
                    Some((f, held)) => (crate::path::Followed { points, ..f }, held),
                    None => (crate::path::Followed { points, ..Default::default() }, None),
                })
            })
            .collect();
    }
    for (mut f, held) in followed {
        stop.check()?;
        if lift > 0.0 {
            for p in &mut f.points {
                p[2] += lift;
            }
        }
        let (Some(&first), Some(&end)) = (f.points.first(), f.points.last()) else { continue };
        pass_starts.push(out.moves.len());
        link(part, stack, region, &mut out, last, first, link_z, s, stop)?;
        pass_starts.push(out.moves.len());
        for &p in &f.points[1..] {
            out.moves.push(mv(MoveKind::Linear, p, s.feed));
        }
        last = Some(end);
        // One per pass: the first place its height could not be settled (left high, never low).
        if let Some(&p) = f.unsettled.first() {
            out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
        }
        if let Some(found) = held {
            out.findings.push(found);
        }
    }
    if let Some(end) = last {
        out.moves.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    let proved = crate::smooth::Proved::at(s.tolerance);
    if let Some(t) = s.smoothing {
        // Each pass is a run of its own, fitted apart from the others on every core at once.
        let guard = crate::smooth::SharedGuard { part, stack, region: Some(region), proved: &proved, flag };
        let cancelled = || Stop::quiet(flag).check().is_err();
        let smoothed =
            solidcraft_cam_smooth::smooth_spread(&out.moves, None, t - lift, &guard, &|k| pass_starts.binary_search(&k).is_ok(), &cancelled)
                .map_err(|e| match e {
                    solidcraft_cam_smooth::SmoothError::Cancelled => SurfaceError::Cancelled,
                    solidcraft_cam_smooth::SmoothError::Tolerance(v) => SurfaceError::Parameter { name: "smoothing tolerance", value: v },
                })?;
        out.moves = smoothed.moves;
    }
    crate::verify::verify_rest(part, stack, Some(region), &out.moves, None, s.tolerance, &proved, stop)?;
    stop.report(1.0);
    out.findings = crate::steep::held_once(std::mem::take(&mut out.findings));
    Ok(out)
}

/// Whether the segment from `a` to `b` stays in the region: it crosses no loop's line and its
/// middle is inside (even-odd).
pub(crate) fn inside(region: &[Vec<[f64; 2]>], a: [f64; 2], b: [f64; 2]) -> bool {
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0]);
    let mut odd = false;
    let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    for lp in region {
        for k in 0..lp.len() {
            let (c, d) = (lp[k], lp[(k + 1) % lp.len()]);
            let (d1, d2) = (cross(a, b, c), cross(a, b, d));
            let (d3, d4) = (cross(c, d, a), cross(c, d, b));
            // The ends of a link lie on the region's edge, so only a crossing strictly between them
            // counts; the chord's own ends touching the edge do not.
            let strictly = |u: f64, v: f64| (u > 0.0 && v < 0.0) || (u < 0.0 && v > 0.0);
            if strictly(d1, d2) && strictly(d3, d4) {
                return false;
            }
            if (c[1] <= m[1]) != (d[1] <= m[1]) && m[0] < c[0] + (d[0] - c[0]) * (m[1] - c[1]) / (d[1] - c[1]) {
                odd = !odd;
            }
        }
    }
    odd
}

/// From the last pass's end to the next pass's start: down along a proved-clear feed, straight or
/// over the part, when the two are close (both ways), else up, across above the part and down.
#[allow(clippy::too_many_arguments)]
fn link(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    out: &mut Planned,
    last: Option<[f64; 3]>,
    to: [f64; 3],
    link_z: f64,
    s: &Parallel,
    stop: Stop,
) -> Result<(), SurfaceError> {
    if let Some(end) = last
        && s.direction == CutDirection::Both
    {
        let far = (to[0] - end[0]).hypot(to[1] - end[1]);
        let near = far <= 2.0 * s.stepover;
        if near && inside(region, [end[0], end[1]], [to[0], to[1]]) && part.check_move(stack, end, to, 0.25 * s.tolerance, stop)? == MoveCheck::Clear
        {
            out.moves.push(mv(MoveKind::Linear, to, s.feed));
            return Ok(());
        }
        // Straight across cuts the corner of a hollow, and a row ends far from the next beside an
        // edge at a slant to them: over the part instead, every move proved.
        let reach = stack.pieces.first().map_or(0.0, |p| p.radius);
        if (near || far <= reach)
            && crate::steep::within(region, end, to)
            && let Some(mut over) = crate::steep::over_part(part, stack, [end, to], s.floor, s.stepover, s.tolerance, stop)?
        {
            over.push(to);
            let (mut at, mut clear) = (end, true);
            for &p in &over {
                if part.check_move(stack, at, p, 0.25 * s.tolerance, stop)? != MoveCheck::Clear {
                    clear = false;
                    break;
                }
                at = p;
            }
            if clear {
                out.moves.extend(over.into_iter().map(|p| mv(MoveKind::Linear, p, s.feed)));
                return Ok(());
            }
        }
    }
    // Just over what lies between where that is clear, else over everything.
    let low = match last {
        Some(end) => crate::steep::low_hop(part, stack, end, to, link_z, s.feed, s.tolerance, stop)?,
        None => None,
    };
    let (link_z, role) = low.map_or((link_z, MoveRole::default()), |h| (h, MoveRole::Link));
    let mut rapid = |to: [f64; 3]| out.moves.push(Move { role, ..mv(MoveKind::Rapid, to, 0.0) });
    if let Some(end) = last {
        rapid([end[0], end[1], link_z]);
    }
    rapid([to[0], to[1], link_z]);
    let from = to[2] + s.plunge_from;
    if from < link_z {
        rapid([to[0], to[1], from]);
    }
    out.moves.push(mv(MoveKind::Linear, to, s.plunge_feed));
    Ok(())
}

/// One finding for a pass's points the shank or holder held up: where the flutes alone would have
/// gone furthest below.
pub(crate) fn held(part: &dyn Surface, flutes: &Stack, points: &[[f64; 3]], s: &Parallel, stop: Stop) -> Result<Option<Finding>, SurfaceError> {
    let mut worst: Option<([f64; 3], f64)> = None;
    for &p in points {
        let d = part.drop(flutes, p[0], p[1], 0.5 * s.tolerance, stop)?;
        let lift = p[2] - d.z.map_or(s.floor, |z| z.max(s.floor));
        // With faces picked, only what keeps the flutes off one of them is theirs to name.
        if lift > s.tolerance
            && worst.is_none_or(|w| lift > w.1)
            && crate::picked::on_picked(part, flutes, [p[0], p[1], p[2] - lift], s.tolerance, stop)?
        {
            worst = Some((p, lift));
        }
    }
    Ok(worst.map(|(at, lift)| Finding { at, kind: FindingKind::HolderLimited { lift } }))
}
