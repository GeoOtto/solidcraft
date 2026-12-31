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
//! stretch at the plunge feed. With [`Parallel::low_links`] they cross just over what lies between
//! where that is proved clear of the part ([`crate::hop`]).

use cad_geom::det::DetMath;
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
    /// Go from pass to pass just over the part where that is proved clear and quicker
    /// ([`crate::hop`]). The caller then looks at the stock and the fixtures ([`crate::hop::settle`]),
    /// which are not known here.
    pub low_links: bool,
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

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { kind, to, axis: AXIS, feed, role: MoveRole::Auto }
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

/// From where to where the pass `run` goes along the rows (`turn` lays them along X).
fn along(run: &[[f64; 3]], turn: &dyn Fn([f64; 2]) -> [f64; 2]) -> Option<(f64, f64)> {
    let xs = || run.iter().map(|p| turn([p[0], p[1]])[0]);
    Some((xs().min_by(f64::total_cmp)?, xs().max_by(f64::total_cmp)?))
}

/// What of `a` none of `cuts` covers.
fn left_of(a: (f64, f64), cuts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = vec![a];
    for &(lo, hi) in cuts {
        out = out.into_iter().flat_map(|(x0, x1)| [(x0, x1.min(lo)), (x0.max(hi), x1)]).filter(|(x0, x1)| x1 > x0).collect();
    }
    out
}

/// Halvings of the space between two rows in [`between_rows`].
const HALVINGS: usize = 6;

/// How long a stretch one row has and the next lacks must be for [`between_rows`], in stepovers. The
/// ridge beside an edge at an angle to the rows grows with 1/sin of it: under 3 stepovers, an edge at
/// more than 18 degrees, it is hardly taller than between any two rows, and not worth a pass.
const LONG_GAP: f64 = 3.0;

/// Where only places on the part are cut ([`crate::picked::only_some`]) and one of two rows has a
/// stretch the other lacks (a wall runs along them there), the last place between the two that
/// still touches along half of it: a pass each, with the first of the two rows and the row whose
/// stretch it is beside, its points going up the row. Without it up to a stepover beside the wall
/// kept a taller ridge than the rest.
/// `cut` is each row's place across and its stretches, `turned` the region, all with the rows
/// along X.
fn between_rows(
    part: &dyn Surface,
    stack: &Stack,
    turned: &[Vec<[f64; 2]>],
    cut: &[(f64, Vec<(f64, f64)>)],
    s: &Parallel,
    stop: Stop,
) -> Result<Vec<(usize, usize, Vec<[f64; 3]>)>, SurfaceError> {
    struct Gap {
        after: usize,
        beside: usize,
        from: f64,
        to: f64,
        x: (f64, f64),
        /// How far of the way is known to touch, and to touch no more.
        on: f64,
        off: f64,
        best: Vec<Vec<[f64; 3]>>,
    }
    let (cs, sn) = (s.angle.det_cos(), s.angle.det_sin());
    let turn = |p: [f64; 2]| [p[0] * cs + p[1] * sn, -p[0] * sn + p[1] * cs];
    let back = |q: [f64; 2]| [q[0] * cs - q[1] * sn, q[0] * sn + q[1] * cs];
    let mut gaps: Vec<Gap> = Vec::new();
    for (after, pair) in cut.windows(2).enumerate() {
        let [a, b] = pair else { continue };
        for (beside, (from, on), (to, other)) in [(after, a, b), (after + 1, b, a)] {
            let left = on.iter().flat_map(|&run| left_of(run, other)).filter(|(x0, x1)| x1 - x0 > LONG_GAP * s.stepover);
            gaps.extend(left.map(|x| Gap { after, beside, from: *from, to: *to, x, on: 0.0, off: 1.0, best: Vec::new() }));
        }
    }
    let flag = stop.flag();
    for _ in 0..if gaps.is_empty() { 0 } else { HALVINGS } {
        stop.check()?;
        // Every gap's next try at once: its lines, and which gap each is of.
        let mut lines = Vec::new();
        for (g, gap) in gaps.iter().enumerate() {
            let c = gap.from + 0.5 * (gap.on + gap.off) * (gap.to - gap.from);
            for (x0, x1) in stretches(turned, c) {
                let (x0, x1) = (x0.max(gap.x.0), x1.min(gap.x.1));
                if x1 - x0 > s.tolerance {
                    lines.push((g, back([x0, c]), back([x1, c])));
                }
            }
        }
        let passes = solidcraft_cam_par::try_map(lines.len(), |i| {
            let Some(&(_, a, b)) = lines.get(i) else { return Ok(Vec::new()) };
            Ok(follow(part, stack, a, b, s.floor, s.tolerance, Stop::quiet(flag))?.points)
        })?;
        let (runs, _) = crate::picked::only_picked_over(part, stack, passes, back([0.0, s.stepover]), s.floor, s.tolerance, stop)?;
        let mut found: Vec<Vec<Vec<[f64; 3]>>> = gaps.iter().map(|_| Vec::new()).collect();
        for (&(g, ..), runs) in lines.iter().zip(runs) {
            if let Some(found) = found.get_mut(g) {
                found.extend(runs.into_iter().filter(|run| run.len() > 1));
            }
        }
        for (gap, found) in gaps.iter_mut().zip(found) {
            let half = 0.5 * (gap.on + gap.off);
            let length: f64 = found.iter().filter_map(|run| along(run, &turn)).map(|(x0, x1)| x1 - x0).sum();
            if length >= 0.5 * (gap.x.1 - gap.x.0) {
                (gap.on, gap.best) = (half, found);
            } else {
                gap.off = half;
            }
        }
    }
    // One closer than a tenth of the spacing to its row takes nothing the row hasn't.
    Ok(gaps.into_iter().filter(|g| g.on > 0.1).flat_map(|g| g.best.into_iter().map(move |run| (g.after, g.beside, run))).collect())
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
    let (cs, sn) = (s.angle.det_cos(), s.angle.det_sin());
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
    // Which row each line is on, and every row's place across.
    let (mut on_row, mut rows) = (Vec::new(), Vec::new());
    let mut forward = true;
    for k in 0..=n {
        let c = (lo + spacing * k as f64).clamp(lo + nudge, hi - nudge);
        rows.push(c);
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
            on_row.push(k);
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
    // Only where the tool touches a face picked, if some were.
    let mut followed: Vec<_> = followed.into_iter().flatten().map(|(f, held)| (f, held, false)).collect();
    if crate::picked::only_some(part) {
        let passes = followed.iter_mut().map(|(f, ..)| std::mem::take(&mut f.points)).collect();
        let (runs, held_up) = crate::picked::only_picked_over(part, stack, passes, back([0.0, spacing]), s.floor, s.tolerance, stop)?;
        if let Some(h) = held_up {
            // Down to a whole thousandth of an inch, as lengths are shown: typed as read, it finishes.
            let lowest = (h.lowest / THOUSANDTH - 1e-6).floor() * THOUSANDTH;
            let lengths = vec![s.floor, s.floor - lowest, lowest];
            out.findings.push(Finding { at: h.at, kind: FindingKind::LeftUncut { why: HELD_UP.to_string(), lengths } });
        }
        // A pass held up off the picked faces the whole way has no stretch left: said all the same.
        for ((_, held, _), runs) in followed.iter_mut().zip(&runs) {
            if runs.is_empty() {
                out.findings.extend(held.take());
            }
        }
        // The row each stretch is on, and where along it.
        let mut cut: Vec<(f64, Vec<(f64, f64)>)> = rows.into_iter().map(|c| (c, Vec::new())).collect();
        for (&row, runs) in on_row.iter().zip(&runs) {
            if let Some((_, on)) = cut.get_mut(row) {
                on.extend(runs.iter().filter_map(|run| along(run, &turn)));
            }
        }
        let between = between_rows(part, stack, &turned, &cut, s, stop)?;
        let kept = followed.into_iter().zip(runs).zip(on_row).flat_map(|(((f, held, _), runs), row)| {
            // What was said of the pass is said once, with its first stretch.
            let mut said = Some((f, held));
            runs.into_iter().map(move |points| match said.take() {
                Some((f, held)) => (row, (crate::path::Followed { points, ..f }, held, false)),
                None => (row, (crate::path::Followed { points, ..Default::default() }, None, false)),
            })
        });
        // One between two rows is cut between them. Both ways, one on the side where the second row
        // ends comes after that row, so it is always beside where the tool is.
        let middle = |row: usize| {
            let on = cut.iter().skip(row).take(2).flat_map(|(_, on)| on);
            let (x0, x1) = on.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &(x0, x1)| (a.min(x0), b.max(x1)));
            0.5 * (x0 + x1)
        };
        let more = between.into_iter().map(|(row, beside, mut points)| {
            let up = row % 2 == 0;
            let at_the_first_ones_end = along(&points, &turn).is_none_or(|(x0, x1)| (0.5 * (x0 + x1) > middle(row)) == up);
            let (after, plus) = match s.direction {
                CutDirection::Climb => (row, false),
                CutDirection::Conventional => (row, true),
                CutDirection::Both => (if at_the_first_ones_end { row } else { row + 1 }, beside % 2 == 1),
            };
            if !plus {
                points.reverse();
            }
            (after, (crate::path::Followed { points, ..Default::default() }, None, true))
        });
        let mut all: Vec<_> = kept.chain(more).collect();
        all.sort_by_key(|(row, _)| *row);
        followed = all.into_iter().map(|(_, f)| f).collect();
    }
    // How far the way back from one between two rows, or to one, may stay down.
    let mut back_from = 0.0;
    for (mut f, held, between) in followed {
        stop.check()?;
        let (Some(&first), Some(&end)) = (f.points.first(), f.points.last()) else { continue };
        let apart = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).det_hypot(a[1] - b[1]);
        let (mut first, mut end) = (first, end);
        // Both ways, it starts at the end the tool is at.
        if between
            && s.direction == CutDirection::Both
            && let Some(at) = last
            && apart(at, end) < apart(at, first)
        {
            f.points.reverse();
            (first, end) = (end, first);
        }
        let long = if between { apart(first, end) } else { 0.0 };
        pass_starts.push(out.moves.len());
        link(part, stack, region, &mut out, last, first, (link_z, 2.0 * s.stepover + long.max(back_from)), s, stop)?;
        back_from = long;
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
        let smoothed = solidcraft_cam_smooth::smooth_spread(&out.moves, None, t, &guard, &|k| pass_starts.binary_search(&k).is_ok(), &cancelled)
            .map_err(|e| match e {
                solidcraft_cam_smooth::SmoothError::Cancelled => SurfaceError::Cancelled,
                solidcraft_cam_smooth::SmoothError::Tolerance(v) => SurfaceError::Parameter { name: "smoothing tolerance", value: v },
            })?;
        out.moves = smoothed.moves;
    }
    crate::verify::verify_rest(part, stack, Some(region), &out.moves, None, s.tolerance, &proved, stop)?;
    stop.report(1.0);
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

/// From the last pass's end to the next pass's start: down along a proved-clear feed move when the
/// two are close (both ways, within `down_to` across), else up, across above the part and down.
#[allow(clippy::too_many_arguments)]
fn link(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    out: &mut Planned,
    last: Option<[f64; 3]>,
    to: [f64; 3],
    (link_z, down_to): (f64, f64),
    s: &Parallel,
    stop: Stop,
) -> Result<(), SurfaceError> {
    if let Some(end) = last {
        let near = (to[0] - end[0]).det_hypot(to[1] - end[1]) <= down_to;
        if near
            && s.direction == CutDirection::Both
            && inside(region, [end[0], end[1]], [to[0], to[1]])
            && part.check_move(stack, end, to, 0.25 * s.tolerance, stop)? == MoveCheck::Clear
        {
            out.moves.push(mv(MoveKind::Linear, to, s.feed));
            return Ok(());
        }
        if s.low_links
            && let Some(h) = crate::hop::low_hop(part, stack, end, to, link_z, s.feed, s.tolerance, stop)?
        {
            out.moves.extend(crate::hop::way(end, to, h, s.plunge_from, MoveRole::Link));
            out.moves.push(mv(MoveKind::Linear, to, s.plunge_feed));
            return Ok(());
        }
        out.moves.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    out.moves.push(mv(MoveKind::Rapid, [to[0], to[1], link_z], 0.0));
    let from = to[2] + s.plunge_from;
    if from < link_z {
        out.moves.push(mv(MoveKind::Rapid, [to[0], to[1], from], 0.0));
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
