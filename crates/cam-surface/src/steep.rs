//! Steep and shallow finishing (plan `cam-plan/Plan - 3D steep and shallow (2026-12-06).md`):
//! contours at heights a stepdown apart where the part is steeper than a slope, parallel passes a
//! stepover apart on the rest, every move proved clear as it is made.
//!
//! **The split.** The boundary's box is cut into square cells. A cell's slope is read from the
//! exact tip heights (`search::drop`) at its corners: the largest height change over its edges and
//! diagonals, per unit of length. A cell is shallow when that is at most `tan(slope)`, else steep.
//! Every cell is one or the other, so the shallow cells and the steep cells together hold the
//! whole boundary, whatever the slopes read: that is the coverage argument. The split only decides
//! which kind of pass goes where, never whether a move is safe: a slope misread (a ridge inside a
//! cell its corners miss) costs finish, never a gouge. For any rigid tool the slope of the tip
//! height at a smooth contact is the face's slope there; contacts on an edge are not covered by
//! that. Each side is grown by the overlap (at least two cells), so the passes of the two kinds
//! meet with room to spare.
//!
//! **Steep passes.** At each height, the loops of `waterline::level` (inside the set where the
//! tool, widened by half the tolerance, may stand) are pushed out to the part: each point is moved
//! along the loop's outward normal by bisection on [`search::fits`] (the tool widened by half the
//! tolerance) until it is clear, and a tenth of the tolerance further is not (an unsure answer
//! counts as not clear). So each point is clear by construction, and within the tolerance of the
//! contour along its normal. A point with nothing to touch within reach is not a contact and is
//! left out (contact only). Each move between neighbours is proved with [`search::check_move`]
//! with the plain tool; a move that is not proved, or that bows off the pushed contour by more
//! than a fifth of the tolerance in the middle, is halved with a new pushed
//! point, and a stretch that still can't be proved ends the pass there and is named. Only the
//! stretches in the steep cells (grown) and inside the boundary are kept.
//!
//! **Shallow passes.** As [`crate::parallel`]: straight lines followed over the part, kept only in
//! the shallow cells (grown) and where the tool touches the part (the tip above the floor).
//!
//! **Links** lift straight up to the link height, cross and come down over the next start, the
//! last stretch at the plunge feed, as parallel's do; steep passes never stay down between pieces.
//! Each pass with its link is checked by [`crate::verify::verify`] before it is kept; one that
//! fails is left out and named, so the rest of the toolpath is still made (George, 2026-12-06).

use solidcraft_cam_model::{CutDirection, Finding, FindingKind, Move, MoveKind};

use crate::band::{self, EdgeBand};
use crate::parallel::{self, Parallel, Planned};
use crate::path::{follow, widened};
use crate::search::{self, Fit, MoveCheck};
use crate::stack::{Part, Stack};
use crate::{Part3d, Stop, SurfaceError};

/// Most cells the split may read (memory and time bound); a coarser cell is taken to fit.
pub const MAX_SPLIT_CELLS: usize = 250_000;
/// The finest and coarsest split cell, mm.
const MIN_CELL: f64 = 0.25;
const MAX_CELL: f64 = 2.0;
/// Most halvings of one contour move.
const MAX_SPLIT: u32 = 12;

/// What a steep and shallow finish is asked for, in the toolpath's frame (mm, radians).
#[derive(Clone, Debug, PartialEq)]
pub struct SteepShallow {
    /// Steeper than this (from flat) is steep.
    pub slope: f64,
    /// Height between contours on the steep part.
    pub stepdown: f64,
    /// Distance between the parallel passes on the shallow part, measured flat.
    pub stepover: f64,
    /// How far each kind of pass reaches into the other's part (at least two split cells are
    /// used).
    pub overlap: f64,
    /// The parallel passes' direction, counter-clockwise from +X.
    pub shallow_angle: f64,
    /// No contour above this.
    pub top: f64,
    /// The tip never goes below this.
    pub floor: f64,
    /// How far the path may stand from the exact one, never into the part.
    pub tolerance: f64,
    /// Links cross at this, or above the whole part, whichever is higher.
    pub link_z: f64,
    /// Above a pass's start, the height the plunge feed starts from (a distance).
    pub plunge_from: f64,
    pub direction: CutDirection,
    pub feed: f64,
    pub plunge_feed: f64,
    /// Smooth each pass with lines and arcs within this (mm), as parallel does; the caller runs
    /// the strategy at the operation's tolerance minus this.
    pub smoothing: Option<f64>,
    /// A band along the steep edges finished first with passes that follow them ([`crate::band`],
    /// George's "Blend"); `None`: parallel passes only.
    pub edge_band: Option<EdgeBand>,
}

const AXIS: [f64; 3] = [0.0, 0.0, 1.0];

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { kind, to, axis: AXIS, feed }
}

/// The split: which cells are steep, grown by the overlap both ways.
pub(crate) struct Split {
    pub(crate) origin: [f64; 2],
    pub(crate) cell: f64,
    pub(crate) n: usize,
    pub(crate) m: usize,
    /// Per cell (`i * m + j`): shallow (else steep).
    pub(crate) shallow: Vec<bool>,
    /// The shallow cells grown by the overlap, and the steep ones.
    shallow_grown: Vec<bool>,
    steep_grown: Vec<bool>,
    /// Lowest and highest tip height at the corners of the steep cells.
    steep_z: Option<(f64, f64)>,
}

impl Split {
    #[cfg(test)]
    pub(crate) fn for_tests(origin: [f64; 2], cell: f64, n: usize, m: usize, shallow: Vec<bool>) -> Self {
        let steep: Vec<bool> = shallow.iter().map(|&b| !b).collect();
        Split { origin, cell, n, m, shallow_grown: shallow.clone(), shallow, steep_grown: steep, steep_z: None }
    }
    pub(crate) fn index_of(&self, p: [f64; 2]) -> Option<usize> {
        self.index(p)
    }
    fn index(&self, p: [f64; 2]) -> Option<usize> {
        let i = ((p[0] - self.origin[0]) / self.cell).floor();
        let j = ((p[1] - self.origin[1]) / self.cell).floor();
        if !(i >= 0.0 && j >= 0.0 && (i as usize) < self.n && (j as usize) < self.m) {
            return None;
        }
        Some(i as usize * self.m + j as usize)
    }
    fn steep_at(&self, p: [f64; 2]) -> bool {
        self.index(p).is_some_and(|k| self.steep_grown[k])
    }
    pub(crate) fn shallow_at(&self, p: [f64; 2]) -> bool {
        self.index(p).is_some_and(|k| self.shallow_grown[k])
    }
}

/// Every cell within `reach` of a marked one (the gap between the cells' nearest points).
fn grow(marked: &[bool], n: usize, m: usize, cell: f64, reach: f64) -> Vec<bool> {
    let k = (reach / cell).ceil() as i64 + 1;
    let mut out = vec![false; marked.len()];
    for i in 0..n {
        for j in 0..m {
            if !marked[i * m + j] {
                continue;
            }
            for di in -k..=k {
                for dj in -k..=k {
                    let gap = cell * ((di.abs() - 1).max(0) as f64).hypot((dj.abs() - 1).max(0) as f64);
                    if gap > reach {
                        continue;
                    }
                    let (a, b) = (i as i64 + di, j as i64 + dj);
                    if a >= 0 && b >= 0 && (a as usize) < n && (b as usize) < m {
                        out[a as usize * m + b as usize] = true;
                    }
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn split(part: &Part3d, stack: &Stack, min: [f64; 2], max: [f64; 2], s: &SteepShallow, stop: Stop) -> Result<Split, SurfaceError> {
    let (w, h) = (max[0] - min[0], max[1] - min[1]);
    let mut cell = (0.5 * s.stepover).clamp(MIN_CELL, MAX_CELL);
    while (w / cell).ceil() * (h / cell).ceil() > MAX_SPLIT_CELLS as f64 {
        cell *= 1.5;
    }
    let n = ((w / cell).ceil() as usize).max(1);
    let m = ((h / cell).ceil() as usize).max(1);
    let tan = s.slope.tan();
    // A height error of `dtol` at each end moves a slope over a cell by at most 2 dtol / cell.
    let dtol = (0.05 * cell * tan.min(1.0)).max(s.tolerance);
    // The height at every grid corner, a row of corners per piece of work: each is a drop that
    // depends on nothing but its place, so the rows are worked out on every core at once.
    stop.check()?;
    let flag = stop.flag();
    let rows = solidcraft_cam_par::try_map_watched(
        n + 1,
        |i| {
            let stop = Stop::quiet(flag);
            stop.check()?;
            (0..=m)
                .map(|j| {
                    let d = search::drop(part, stack, min[0] + i as f64 * cell, min[1] + j as f64 * cell, dtol, stop)?;
                    Ok(d.z.map_or(s.floor, |z| z.max(s.floor)))
                })
                .collect::<Result<Vec<f64>, SurfaceError>>()
        },
        &mut |started| stop.report(0.1 * started as f64 / (n + 1) as f64),
    )?;
    let height = |i: usize, j: usize| -> Result<f64, SurfaceError> {
        rows.get(i).and_then(|r| r.get(j)).copied().ok_or(SurfaceError::Parameter { name: "slope grid", value: cell })
    };
    let mut shallow = vec![false; n * m];
    let mut steep_z: Option<(f64, f64)> = None;
    let diag = cell * std::f64::consts::SQRT_2;
    for i in 0..n {
        for j in 0..m {
            let c = [height(i, j)?, height(i + 1, j)?, height(i + 1, j + 1)?, height(i, j + 1)?];
            let edges = (0..4).map(|k| (c[k] - c[(k + 1) % 4]).abs() / cell).fold(0.0f64, f64::max);
            let diags = ((c[0] - c[2]).abs() / diag).max((c[1] - c[3]).abs() / diag);
            if edges.max(diags) <= tan {
                shallow[i * m + j] = true;
            } else {
                let (lo, hi) = c.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &z| (a.min(z), b.max(z)));
                steep_z = Some(steep_z.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        }
    }
    let reach = s.overlap.max(2.0 * cell);
    let steep: Vec<bool> = shallow.iter().map(|&b| !b).collect();
    let shallow_grown = grow(&shallow, n, m, cell, reach);
    let steep_grown = grow(&steep, n, m, cell, reach);
    Ok(Split { origin: min, cell, n, m, shallow, shallow_grown, steep_grown, steep_z })
}

/// Steep and shallow passes over `part` with `stack`, inside `region` (closed loops the tool's
/// centre may be in, in the toolpath frame's XY: outer loops counter-clockwise, holes clockwise).
pub fn steep_shallow(part: &Part3d, stack: &Stack, region: &[Vec<[f64; 2]>], s: &SteepShallow, stop: Stop) -> Result<Planned, SurfaceError> {
    for (name, v) in [
        ("slope", s.slope),
        ("stepdown", s.stepdown),
        ("stepover", s.stepover),
        ("overlap", s.overlap),
        ("angle", s.shallow_angle),
        ("top", s.top),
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
    if !(s.slope > 0.0 && s.slope < std::f64::consts::FRAC_PI_2) {
        return Err(SurfaceError::Parameter { name: "slope (between flat and upright)", value: s.slope });
    }
    for (name, v) in
        [("stepdown", s.stepdown), ("stepover", s.stepover), ("tolerance", s.tolerance), ("feed", s.feed), ("plunge feed", s.plunge_feed)]
    {
        if !(v > 0.0) {
            return Err(SurfaceError::Parameter { name, value: v });
        }
    }
    if s.overlap < 0.0 || s.plunge_from < 0.0 {
        return Err(SurfaceError::Parameter { name: "overlap or plunge height", value: s.overlap.min(s.plunge_from) });
    }
    if let Some(t) = s.smoothing
        && !(t.is_finite() && t > 0.0 && t <= solidcraft_cam_smooth::MAX_TOLERANCE)
    {
        return Err(SurfaceError::Parameter { name: "smoothing tolerance", value: t });
    }
    crate::region::check_region(region)?;
    let Some((min, max)) = extent(region) else { return Ok(Planned::default()) };
    let link_z = part.bounds().map_or(s.link_z, |b| (b.max[2] + stack.below_tip() + s.tolerance).max(s.link_z));

    let sp = split(part, stack, min, max, s, stop)?;
    let mut out = Planned::default();
    let mut at: Option<[f64; 3]> = None;
    let from = out.moves.len();
    steep_passes(part, stack, region, &sp, s, link_z, &mut out, &mut at, stop)?;
    named(&mut out, from, "Steep contours");
    shallow_passes(part, stack, region, &sp, s, link_z, &mut out, &mut at, stop)?;
    if let Some(end) = at
        && end[2] < link_z
    {
        out.moves.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    stop.report(1.0);
    Ok(out)
}

/// The box of the region's loops.
fn extent(region: &[Vec<[f64; 2]>]) -> Option<([f64; 2], [f64; 2])> {
    region.iter().flatten().fold(None, |acc, p| {
        Some(acc.map_or((*p, *p), |(lo, hi): ([f64; 2], [f64; 2])| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])))
    })
}

/// A pass and its link, smoothed if asked and checked, then kept; or left out and named.
#[allow(clippy::too_many_arguments)]
fn keep(
    part: &Part3d,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    s: &SteepShallow,
    mut section: Vec<Move>,
    cut_from: usize,
    check: &[f64],
    out: &mut Planned,
    at: &mut Option<[f64; 3]>,
    stop: Stop,
) -> Result<(), SurfaceError> {
    if section.is_empty() {
        return Ok(());
    }
    if let Some(t) = s.smoothing {
        let guard = crate::smooth::SurfaceGuard { part, stack, region: Some(region), tolerance: check.first().copied().unwrap_or(s.tolerance), stop };
        let cancelled = || stop.check().is_err();
        let smoothed = solidcraft_cam_smooth::smooth(&section, *at, t, &guard, &|k| k == cut_from, &cancelled).map_err(|e| match e {
            solidcraft_cam_smooth::SmoothError::Cancelled => SurfaceError::Cancelled,
            solidcraft_cam_smooth::SmoothError::Tolerance(v) => SurfaceError::Parameter { name: "smoothing tolerance", value: v },
        })?;
        section = smoothed.moves;
    }
    // The last check, at each resolution in turn (a proof at any of them is a proof).
    let mut failed = None;
    for &t in check {
        match crate::verify::verify(part, stack, Some(region), &section, *at, t, stop) {
            Ok(()) => {
                *at = section.last().map(|m| m.to).or(*at);
                out.moves.extend(section);
                return Ok(());
            }
            Err(SurfaceError::Unsafe { x, y, z, .. }) => failed = Some([x, y, z]),
            Err(e) => return Err(e),
        }
    }
    if let Some(p) = failed {
        out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
    }
    Ok(())
}

/// Up from where the tool is, across at the link height and down over `to`, the last stretch at
/// the plunge feed.
fn link(at: Option<[f64; 3]>, to: [f64; 3], link_z: f64, s: &SteepShallow, section: &mut Vec<Move>) {
    if let Some(end) = at
        && end[2] < link_z
    {
        section.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    section.push(mv(MoveKind::Rapid, [to[0], to[1], link_z], 0.0));
    let from = to[2] + s.plunge_from;
    if from < link_z {
        section.push(mv(MoveKind::Rapid, [to[0], to[1], from], 0.0));
    }
    section.push(mv(MoveKind::Linear, to, s.plunge_feed));
}

/// A contour point: where it is, its outward normal (towards the part), and whether it touches.
#[derive(Clone, Copy, Debug)]
struct Pushed {
    p: [f64; 2],
    n: [f64; 2],
}

/// Pushes `p` along `n` (unit) to the edge of where `wide` may stand at `z`: a clear point with a
/// point `step` further out not clear. The edge is looked for from `guess` out (or back), doubling,
/// then halved down to `step`. `None` when nothing is touched within `reach` out, or no clear
/// point within `reach` back.
#[allow(clippy::too_many_arguments)]
fn push(
    part: &Part3d,
    wide: &Stack,
    p: [f64; 2],
    n: [f64; 2],
    z: f64,
    guess: f64,
    reach: f64,
    step: f64,
    tol: f64,
    stop: Stop,
) -> Result<Option<[f64; 2]>, SurfaceError> {
    let at = |t: f64| [p[0] + t * n[0], p[1] + t * n[1]];
    let clear = |t: f64| -> Result<bool, SurfaceError> {
        let q = at(t);
        Ok(search::fits(part, wide, q[0], q[1], z, tol, stop)? == Fit::Proved)
    };
    let guess = guess.clamp(step, reach);
    let (mut lo, mut hi);
    if clear(0.0)? {
        // Out until not clear.
        lo = 0.0;
        let mut t = guess;
        loop {
            if !clear(t)? {
                hi = t;
                break;
            }
            lo = t;
            if t >= reach {
                return Ok(None);
            }
            t = (2.0 * t).min(reach);
        }
    } else {
        // Back until clear.
        hi = 0.0;
        let mut t = guess;
        loop {
            if clear(-t)? {
                lo = -t;
                break;
            }
            hi = -t;
            if t >= reach {
                return Ok(None);
            }
            t = (2.0 * t).min(reach);
        }
    }
    while hi - lo > step {
        let mid = 0.5 * (lo + hi);
        if clear(mid)? {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(Some(at(lo)))
}

/// The outward normal of a loop (the allowed side on its left) at each point.
fn normals(lp: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let k = lp.len();
    (0..k)
        .map(|i| {
            let (a, b, c) = (lp[(i + k - 1) % k], lp[i], lp[(i + 1) % k]);
            let right = |u: [f64; 2], v: [f64; 2]| {
                let (dx, dy) = (v[0] - u[0], v[1] - u[1]);
                let l = dx.hypot(dy);
                if l > 0.0 { [dy / l, -dx / l] } else { [0.0, 0.0] }
            };
            let (r1, r2) = (right(a, b), right(b, c));
            let s = [r1[0] + r2[0], r1[1] + r2[1]];
            let l = s[0].hypot(s[1]);
            if l > 0.0 { [s[0] / l, s[1] / l] } else { r1 }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn steep_passes(
    part: &Part3d,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    sp: &Split,
    s: &SteepShallow,
    link_z: f64,
    out: &mut Planned,
    at: &mut Option<[f64; 3]>,
    stop: Stop,
) -> Result<(), SurfaceError> {
    let Some((zlo, zhi)) = sp.steep_z else { return Ok(()) };
    let zhi = zhi.min(s.top);
    let zlo = zlo.max(s.floor);
    if !(zhi > zlo) {
        return Ok(());
    }
    // Heights a stepdown apart at most, from one below the top (the top itself only touches an
    // edge) down to the bottom of the steep part.
    let count = ((zhi - zlo) / s.stepdown).ceil().max(1.0);
    if !(count < parallel::MAX_PASSES as f64) {
        return Err(SurfaceError::Parameter { name: "stepdown (too many contours)", value: s.stepdown });
    }
    let count = count as usize;
    let dz = (zhi - zlo) / count as f64;
    // The box of the steep cells, a cell round.
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for i in 0..sp.n {
        for j in 0..sp.m {
            if sp.steep_grown[i * sp.m + j] {
                let c = [sp.origin[0] + i as f64 * sp.cell, sp.origin[1] + j as f64 * sp.cell];
                lo = [lo[0].min(c[0] - sp.cell), lo[1].min(c[1] - sp.cell)];
                hi = [hi[0].max(c[0] + 2.0 * sp.cell), hi[1].max(c[1] + 2.0 * sp.cell)];
            }
        }
    }
    // The tolerance shared out: the tool widened by `room` while pushing (so a move between
    // neighbours has room to be proved), each push stopping within `step`, each answer near the
    // contour read to `step` in height (at most `step` across, where the part is steeper than the
    // slope), and a chord standing off the part by at most `sag`: 0.5 + 0.1 + 0.1 + 0.2 of it.
    // The larger the room, the cheaper each move's proof (the tool hugs the part less closely).
    let room = 0.5 * s.tolerance;
    let step = 0.1 * s.tolerance;
    let sag = 0.2 * s.tolerance;
    let fits_tol = step * s.slope.tan().min(1.0);
    // Widened by `room` across, the tool stands `room sin(φ)` off a contact whose normal is `φ`
    // from upright, and on the steep part φ is at least the slope: moves are proved to half that.
    let resolve = 0.5 * room * s.slope.sin();
    // Pushed out with the tool widened by half the tolerance, so a move between neighbours has
    // room to be proved with the plain tool.
    let wide = widened(stack, room);
    let flutes = widened(&stack.only(Part::Flutes), room);
    let reach = 2.0 * sp.cell * std::f64::consts::SQRT_2 + s.tolerance;
    let inside = |p: [f64; 2]| crate::region::holds(region, p, p, 1e-9);
    // Within a level the work is spread over the cores (`solidcraft_cam_par`): the level's cells,
    // then each outline point's push, then each stretch between neighbours, are worked out apart
    // and put together in their order. (Whole levels at once would wait on the one or two levels
    // that take far longer than the rest.)
    let flag = stop.flag();
    let mut forward = true;
    for k in 1..=count {
        stop.check()?;
        stop.report(0.1 + 0.5 * k as f64 / count as f64);
        let z = zhi - dz * k as f64;
        let level = crate::waterline::level(part, &wide, z, lo, hi, sp.cell, s.tolerance, stop)?;
        if let Some(&p) = level.unsettled.first() {
            out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
        }
        let mut pieces: Vec<Vec<Pushed>> = Vec::new();
        for lp in &level.loops {
            if lp.len() < 3 {
                continue;
            }
            let ns = normals(lp);
            let pts: Vec<Option<Pushed>> = solidcraft_cam_par::try_map(lp.len(), |i| {
                let (Some(p), Some(n)) = (lp.get(i), ns.get(i)) else { return Ok(None) };
                Ok(match push(part, &wide, *p, *n, z, 0.5 * sp.cell, reach, step, fits_tol, Stop::quiet(flag))? {
                    Some(q) if sp.steep_at(q) && inside(q) => Some(Pushed { p: q, n: *n }),
                    _ => None,
                })
            })?;
            // Runs of kept points, joined round the loop when the whole loop is kept.
            let all = pts.iter().all(Option::is_some);
            let mut run: Vec<Pushed> = Vec::new();
            let start = if all { 0 } else { pts.iter().position(Option::is_none).unwrap_or(0) };
            for i in 0..pts.len() {
                match pts[(start + i) % pts.len()] {
                    Some(q) => run.push(q),
                    None => {
                        if run.len() >= 2 {
                            pieces.push(std::mem::take(&mut run));
                        } else {
                            run.clear();
                        }
                    }
                }
            }
            if all && let Some(&first) = run.first() {
                run.push(first);
            }
            if run.len() >= 2 {
                pieces.push(run);
            }
        }
        // Proved moves between neighbours; a piece is cut where a move can't be proved. Each
        // stretch between two neighbours is worked out apart: the points it ends at, in order,
        // with the places it could not be proved (`Err`: the pass ends at the point before and
        // starts again at the next).
        let mut proved: Vec<Vec<[f64; 3]>> = Vec::new();
        for piece in pieces {
            let Some(first) = piece.first() else { continue };
            let stretches = solidcraft_cam_par::try_map(piece.len() - 1, |i| {
                let stop = Stop::quiet(flag);
                let mut steps: Vec<Result<[f64; 3], ([f64; 3], [f64; 3])>> = Vec::new();
                let (Some(&w0), Some(&w1)) = (piece.get(i), piece.get(i + 1)) else { return Ok(steps) };
                let mut work = vec![(w0, w1, 0u32)];
                while let Some((a, b, depth)) = work.pop() {
                    let (pa, pb) = ([a.p[0], a.p[1], z], [b.p[0], b.p[1], z]);
                    let len = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
                    // Proved at the coarser resolution where the contact is upright, else at the
                    // finer one a sloped contact needs.
                    let ok = crate::region::holds(region, a.p, b.p, 1e-9)
                        && (search::check_move(part, stack, pa, pb, 0.5 * room, stop)? == MoveCheck::Clear
                            || search::check_move(part, stack, pa, pb, resolve, stop)? == MoveCheck::Clear);
                    let mid = || -> Result<Option<Pushed>, SurfaceError> {
                        let m = [0.5 * (a.p[0] + b.p[0]), 0.5 * (a.p[1] + b.p[1])];
                        let (dx, dy) = (b.p[0] - a.p[0], b.p[1] - a.p[1]);
                        let n = if len > 0.0 { [dy / len, -dx / len] } else { a.n };
                        Ok(push(part, &wide, m, n, z, 0.05 * len, reach, step, fits_tol, stop)?.map(|q| Pushed { p: q, n }))
                    };
                    if ok {
                        // Clear, but on a hollow wall the chord can stand off it: halve it too.
                        if depth < MAX_SPLIT
                            && len > s.tolerance
                            && let Some(m) = mid()?
                            && (m.p[0] - 0.5 * (a.p[0] + b.p[0])).hypot(m.p[1] - 0.5 * (a.p[1] + b.p[1])) > sag
                            && sp.steep_at(m.p)
                            && inside(m.p)
                        {
                            work.push((m, b, depth + 1));
                            work.push((a, m, depth + 1));
                            continue;
                        }
                        steps.push(Ok(pb));
                        continue;
                    }
                    if depth < MAX_SPLIT
                        && len > s.tolerance
                        && let Some(m) = mid()?
                        && inside(m.p)
                    {
                        work.push((m, b, depth + 1));
                        work.push((a, m, depth + 1));
                        continue;
                    }
                    // Not proved: the pass ends here, named, and starts again at `b`.
                    steps.push(Err((pa, pb)));
                }
                Ok(steps)
            })?;
            let mut cur: Vec<[f64; 3]> = vec![[first.p[0], first.p[1], z]];
            for step in stretches.into_iter().flatten() {
                match step {
                    Ok(pb) => cur.push(pb),
                    Err((pa, pb)) => {
                        out.findings.push(Finding { at: pa, kind: FindingKind::Unreached });
                        if cur.len() >= 2 {
                            proved.push(std::mem::take(&mut cur));
                        }
                        cur = vec![pb];
                    }
                }
            }
            if cur.len() >= 2 {
                proved.push(cur);
            }
        }
        // Holder or shank held a piece off the wall: named once per piece (read before the
        // pieces are turned for the cut direction, while the part is on their right).
        let held = solidcraft_cam_par::try_map(proved.len(), |i| match proved.get(i) {
            Some(piece) => held_off(part, &flutes, piece, s, Stop::quiet(flag)),
            None => Ok(None),
        })?;
        out.findings.extend(held.into_iter().flatten());
        // Nearest first from where the tool is.
        let towards = match s.direction {
            CutDirection::Climb => true,
            CutDirection::Conventional => false,
            CutDirection::Both => forward,
        };
        forward = !forward;
        let mut left: Vec<Vec<[f64; 3]>> = proved
            .into_iter()
            .map(|mut p| {
                if !towards {
                    p.reverse();
                }
                p.dedup();
                p
            })
            .filter(|p| p.len() >= 2)
            .collect();
        while !left.is_empty() {
            let from = at.unwrap_or([0.0, 0.0, link_z]);
            let (best, _) = left
                .iter()
                .enumerate()
                .map(|(i, p)| (i, (p[0][0] - from[0]).hypot(p[0][1] - from[1])))
                .fold((0, f64::INFINITY), |acc, x| if x.1 < acc.1 { x } else { acc });
            let piece = left.swap_remove(best);
            let mut section = Vec::new();
            link(*at, piece[0], link_z, s, &mut section);
            let cut_from = section.len();
            for &p in &piece[1..] {
                section.push(mv(MoveKind::Linear, p, s.feed));
            }
            keep(part, stack, region, s, section, cut_from, &[2.0 * room, 4.0 * resolve], out, at, stop)?;
        }
    }
    Ok(())
}

/// Where the flutes alone (widened as the pushed points were) could stand further towards the
/// part than a piece does: the holder or shank held it off. The first such point, with how far.
fn held_off(part: &Part3d, flutes: &Stack, piece: &[[f64; 3]], s: &SteepShallow, stop: Stop) -> Result<Option<Finding>, SurfaceError> {
    for w in piece.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.hypot(dy);
        if l <= 0.0 {
            continue;
        }
        let n = [dy / l, -dx / l];
        let mut d = s.tolerance;
        let mut held = 0.0;
        while d < 64.0 {
            let q = [a[0] + d * n[0], a[1] + d * n[1]];
            if search::fits(part, flutes, q[0], q[1], a[2], s.tolerance, stop)? != Fit::Proved {
                break;
            }
            held = d;
            d *= 2.0;
        }
        if held > 0.0 {
            return Ok(Some(Finding { at: a, kind: FindingKind::HolderLimited { lift: held } }));
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn shallow_passes(
    part: &Part3d,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    sp: &Split,
    s: &SteepShallow,
    link_z: f64,
    out: &mut Planned,
    at: &mut Option<[f64; 3]>,
    stop: Stop,
) -> Result<(), SurfaceError> {
    if !sp.shallow.iter().any(|&b| b) {
        return Ok(());
    }
    let (cs, sn) = (s.shallow_angle.cos(), s.shallow_angle.sin());
    let turn = |p: [f64; 2]| [p[0] * cs + p[1] * sn, -p[0] * sn + p[1] * cs];
    let back = |q: [f64; 2]| [q[0] * cs - q[1] * sn, q[0] * sn + q[1] * cs];
    let turned: Vec<Vec<[f64; 2]>> = region.iter().map(|lp| lp.iter().map(|&p| turn(p)).collect()).collect();
    let Some((lo, hi)) =
        turned.iter().flatten().fold(None, |acc: Option<(f64, f64)>, p| Some(acc.map_or((p[1], p[1]), |(a, b)| (a.min(p[1]), b.max(p[1])))))
    else {
        return Ok(());
    };
    let count = ((hi - lo) / s.stepover).ceil();
    if !(count < parallel::MAX_PASSES as f64) {
        return Err(SurfaceError::Parameter { name: "stepover (too many passes)", value: s.stepover });
    }
    let n = count.max(1.0) as usize;
    let spacing = (hi - lo) / n as f64;
    let nudge = 1e-9 * (1.0 + lo.abs().max(hi.abs()));
    let flutes = stack.only(Part::Flutes);
    // The edge band, when asked: its runs first, and parallel passes only where they are the
    // nearest cover ([`band::Band::parallel_at`]).
    let climb = !matches!(s.direction, CutDirection::Conventional);
    // The tip height's slope at a point over the steep slope's, from four exact drops a small
    // step apart (central differences); nothing under the tool reads as the floor, as the split.
    let tan = s.slope.tan();
    let steepness = |p: [f64; 2], stop: Stop| -> Result<f64, SurfaceError> {
        let h = EDGE_STEP;
        let dtol = 0.05 * s.tolerance;
        let z =
            |x: f64, y: f64| -> Result<f64, SurfaceError> { Ok(search::drop(part, stack, x, y, dtol, stop)?.z.map_or(s.floor, |z| z.max(s.floor))) };
        let gx = (z(p[0] + h, p[1])? - z(p[0] - h, p[1])?) / (2.0 * h);
        let gy = (z(p[0], p[1] + h)? - z(p[0], p[1] - h)?) / (2.0 * h);
        Ok(gx.hypot(gy) / tan)
    };
    let edge = match &s.edge_band {
        Some(e) if e.width > 0.0 => match band::plan(region, sp, e, s.stepover, s.tolerance, climb, Some(&steepness), stop)? {
            band::Planned::Band(b) => Some(b),
            band::Planned::TooCoarse => {
                // Never silent: no band was made, so the passes are all parallel.
                if let Some(k) = sp.shallow.iter().position(|&b| b) {
                    let c = [sp.origin[0] + ((k / sp.m) as f64 + 0.5) * sp.cell, sp.origin[1] + ((k % sp.m) as f64 + 0.5) * sp.cell];
                    out.findings.push(Finding { at: [c[0], c[1], s.floor], kind: FindingKind::Other });
                }
                None
            }
        },
        _ => None,
    };
    let along = back([1.0, 0.0]);
    // The mask is read every quarter cell along a line: its runs end within that of the grown
    // shallow part's edge, well inside the overlap of at least two cells.
    let sample = 0.25 * sp.cell;
    let ps = Parallel {
        stepover: s.stepover,
        angle: s.shallow_angle,
        floor: s.floor,
        tolerance: s.tolerance,
        link_z,
        plunge_from: s.plunge_from,
        direction: s.direction,
        feed: s.feed,
        plunge_feed: s.plunge_feed,
        smoothing: None,
    };
    // The passes' lines, in cutting order.
    let mut lines: Vec<([f64; 2], [f64; 2])> = Vec::new();
    let mut forward = true;
    for k in 0..=n {
        let c = (lo + spacing * k as f64).clamp(lo + nudge, hi - nudge);
        let towards_plus = match s.direction {
            CutDirection::Climb => false,
            CutDirection::Conventional => true,
            CutDirection::Both => forward,
        };
        forward = !forward;
        let mut runs: Vec<(f64, f64)> = Vec::new();
        for (x0, x1) in parallel::stretches(&turned, c) {
            let steps = ((x1 - x0) / sample).ceil().max(1.0) as usize;
            let mut open: Option<f64> = None;
            for i in 0..=steps {
                let x = x0 + (x1 - x0) * i as f64 / steps as f64;
                let q = back([x, c]);
                let inn = sp.shallow_at(q) && edge.as_ref().is_none_or(|b| b.parallel_at(q, along, s.stepover));
                match (inn, open) {
                    (true, None) => open = Some(x),
                    (false, Some(a)) => {
                        runs.push((a, x));
                        open = None;
                    }
                    _ => {}
                }
            }
            if let Some(a) = open {
                runs.push((a, x1));
            }
        }
        if !towards_plus {
            runs.reverse();
        }
        for (x0, x1) in runs {
            if x1 - x0 <= s.tolerance {
                continue;
            }
            lines.push(if towards_plus { (back([x0, c]), back([x1, c])) } else { (back([x1, c]), back([x0, c])) });
        }
    }
    // George: no micro moves. Short parallel pieces go where every spot they cover is covered by
    // another pass too.
    if let Some(b) = &edge {
        lines = without_micro_moves(lines, b, region, sp, s.stepover, s.tolerance);
    }
    // The band's runs, each followed over the part piece by piece on every core at once, cut in
    // their order before the parallel passes.
    if let Some(b) = &edge {
        stop.check()?;
        let flag = stop.flag();
        let total = b.runs.len().max(1) as f64;
        let followed = solidcraft_cam_par::try_map_watched(
            b.runs.len(),
            |i| {
                let stop = Stop::quiet(flag);
                let Some(run) = b.runs.get(i) else { return Ok(None) };
                let mut all = crate::path::Followed::default();
                for w in run.windows(2) {
                    let f = follow(part, stack, w[0], w[1], s.floor, s.tolerance, stop)?;
                    let skip = usize::from(all.points.last().is_some_and(|l| f.points.first() == Some(l)));
                    all.points.extend(f.points.into_iter().skip(skip));
                    all.unsettled.extend(f.unsettled);
                    all.held.extend(f.held);
                }
                let held = parallel::held(part, &flutes, &all.held, &ps, stop)?;
                Ok(Some((all, held)))
            },
            &mut |started| stop.report(0.6 + 0.1 * started as f64 / total),
        )?;
        let from = out.moves.len();
        for (f, held) in followed.into_iter().flatten() {
            stop.check()?;
            cut_followed(part, stack, region, s, link_z, &f, held, out, at, stop)?;
        }
        named(out, from, "Blend passes");
    }
    // Each line followed over the part on every core at once (a line's heights depend on nothing
    // but the line), then joined in their order.
    stop.check()?;
    let flag = stop.flag();
    let total = lines.len().max(1) as f64;
    let followed = solidcraft_cam_par::try_map_watched(
        lines.len(),
        |i| {
            let stop = Stop::quiet(flag);
            let Some(&(a, b)) = lines.get(i) else { return Ok(None) };
            let f = follow(part, stack, a, b, s.floor, s.tolerance, stop)?;
            let held = parallel::held(part, &flutes, &f.held, &ps, stop)?;
            Ok(Some((f, held)))
        },
        &mut |started| stop.report(0.7 + 0.2 * started as f64 / total),
    )?;
    let from = out.moves.len();
    for (f, held) in followed.into_iter().flatten() {
        stop.check()?;
        cut_followed(part, stack, region, s, link_z, &f, held, out, at, stop)?;
    }
    named(out, from, "Parallel passes");
    // The safety net: every shallow cell's middle within half a stepover of a pass (a run or a
    // kept line), away from the boundary; a miss is named, never silent.
    if let Some(b) = &edge {
        let mut all = band::SegIndex::new(sp.origin, [sp.origin[0] + sp.n as f64 * sp.cell, sp.origin[1] + sp.m as f64 * sp.cell], s.stepover);
        for run in &b.runs {
            all.add(run, 0);
        }
        for &(a, b2) in &lines {
            all.add(&[a, b2], 0);
        }
        let reach = 0.5 * s.stepover + s.tolerance + 0.25 * sp.cell;
        let mut missed: Vec<[f64; 2]> = Vec::new();
        for k in 0..sp.n * sp.m {
            if !sp.shallow[k] {
                continue;
            }
            let c = [sp.origin[0] + ((k / sp.m) as f64 + 0.5) * sp.cell, sp.origin[1] + ((k % sp.m) as f64 + 0.5) * sp.cell];
            // Within half a stepover of the boundary the parallel passes run to it as they always
            // have (a corner of the boundary sits between two of them): not the band's to check.
            let to_edge = region
                .iter()
                .flat_map(|lp| (0..lp.len()).map(move |k| band::to_segment(c, lp[k], lp[(k + 1) % lp.len()])))
                .fold(f64::INFINITY, f64::min);
            if !parallel::inside(region, c, c) || to_edge < 0.5 * s.stepover || all.near(c, reach, &|_| false).is_finite() {
                continue;
            }
            if missed.len() < MAX_GAP_FINDINGS && missed.iter().all(|m| (m[0] - c[0]).hypot(m[1] - c[1]) > 2.0 * s.stepover) {
                missed.push(c);
                let d = search::drop(part, stack, c[0], c[1], s.tolerance, stop)?;
                out.findings.push(Finding { at: [c[0], c[1], d.z.map_or(s.floor, |z| z.max(s.floor))], kind: FindingKind::Unreached });
            }
        }
    }
    Ok(())
}

/// The step (mm) of the differences that read the part's slope where the band's edge is placed:
/// with drops within a twentieth of the tolerance, the slope reads within `tol / (20 h)`.
const EDGE_STEP: f64 = 0.05;

/// Most gaps the band's coverage check names (each at least two stepovers from the others).
const MAX_GAP_FINDINGS: usize = 50;

/// Names the moves from `from` on, when there are any, with a section marker (for the post's
/// comments, the setup sheet and the pictures), standing where the tool was.
fn named(out: &mut Planned, from: usize, name: &str) {
    if out.moves.len() <= from {
        return;
    }
    let to = if from > 0 { out.moves[from - 1].to } else { out.moves[from].to };
    out.moves.insert(from, Move { kind: MoveKind::Section { name: name.to_owned(), finishing: true }, to, axis: AXIS, feed: 0.0 });
}

/// A followed pass cut where it touches: the stretches where the tip is above the floor (on the
/// floor, or with nothing under the tool, it touches nothing), each linked and kept.
#[allow(clippy::too_many_arguments)]
fn cut_followed(
    part: &Part3d,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    s: &SteepShallow,
    link_z: f64,
    f: &crate::path::Followed,
    held: Option<Finding>,
    out: &mut Planned,
    at: &mut Option<[f64; 3]>,
    stop: Stop,
) -> Result<(), SurfaceError> {
    if let Some(&p) = f.unsettled.first() {
        out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
    }
    if let Some(found) = held {
        out.findings.push(found);
    }
    let mut run: Vec<[f64; 3]> = Vec::new();
    let flush = |run: &mut Vec<[f64; 3]>, out: &mut Planned, at: &mut Option<[f64; 3]>| -> Result<(), SurfaceError> {
        if run.len() >= 2 {
            let mut section = Vec::new();
            link(*at, run[0], link_z, s, &mut section);
            let cut_from = section.len();
            for &p in &run[1..] {
                section.push(mv(MoveKind::Linear, p, s.feed));
            }
            keep(part, stack, region, s, section, cut_from, &[s.tolerance], out, at, stop)?;
        }
        run.clear();
        Ok(())
    };
    for &p in &f.points {
        if p[2] > s.floor {
            run.push(p);
        } else {
            flush(&mut run, out, at)?;
        }
    }
    flush(&mut run, out, at)
}

/// The parallel pieces without the short ones (under the band's `min_run`) whose ground other
/// passes cover: taken out shortest first, each only when every spot of the shallow area within
/// half a stepover of it is within that of another pass (a run or a kept piece).
fn without_micro_moves(
    lines: Vec<([f64; 2], [f64; 2])>,
    b: &band::Band,
    region: &[Vec<[f64; 2]>],
    sp: &Split,
    w: f64,
    tol: f64,
) -> Vec<([f64; 2], [f64; 2])> {
    let len = |l: &([f64; 2], [f64; 2])| (l.1[0] - l.0[0]).hypot(l.1[1] - l.0[1]);
    let mut short: Vec<usize> = (0..lines.len()).filter(|&k| len(&lines[k]) < b.min_run).collect();
    if short.is_empty() {
        return lines;
    }
    short.sort_by(|&x, &y| len(&lines[x]).total_cmp(&len(&lines[y])));
    let runs = b.runs.len() as u32;
    let max = [sp.origin[0] + sp.n as f64 * sp.cell, sp.origin[1] + sp.m as f64 * sp.cell];
    let mut index = band::SegIndex::new(sp.origin, max, w);
    for (k, run) in b.runs.iter().enumerate() {
        index.add(run, k as u32);
    }
    for (k, l) in lines.iter().enumerate() {
        index.add(&[l.0, l.1], runs + k as u32);
    }
    let half = 0.5 * w;
    let mut gone = vec![false; lines.len()];
    for k in short {
        let (a, c) = lines[k];
        let id = runs + k as u32;
        // Spots on a lattice of the band's cell round the piece.
        let (lo, hi) = ([a[0].min(c[0]) - half, a[1].min(c[1]) - half], [a[0].max(c[0]) + half, a[1].max(c[1]) + half]);
        let (ni, nj) = (((hi[0] - lo[0]) / b.cell).ceil() as usize, ((hi[1] - lo[1]) / b.cell).ceil() as usize);
        let others = |owner: u32| owner == id || (owner >= runs && gone[(owner - runs) as usize]);
        let spot_ok = |p: [f64; 2]| {
            band::to_segment(p, a, c) > half || !sp.shallow_at(p) || !parallel::inside(region, p, p) || index.near(p, half + tol, &others).is_finite()
        };
        // The lattice, and the shallow cells' middles the last check reads.
        let lattice = (0..=ni).all(|i| (0..=nj).all(|j| spot_ok([lo[0] + i as f64 * b.cell, lo[1] + j as f64 * b.cell])));
        let cells = || {
            let i0 = ((lo[0] - sp.origin[0]) / sp.cell).floor().max(0.0) as usize;
            let j0 = ((lo[1] - sp.origin[1]) / sp.cell).floor().max(0.0) as usize;
            let i1 = (((hi[0] - sp.origin[0]) / sp.cell).ceil().max(0.0) as usize).min(sp.n);
            let j1 = (((hi[1] - sp.origin[1]) / sp.cell).ceil().max(0.0) as usize).min(sp.m);
            (i0..i1).all(|i| {
                (j0..j1).all(|j| {
                    !sp.shallow[i * sp.m + j] || spot_ok([sp.origin[0] + (i as f64 + 0.5) * sp.cell, sp.origin[1] + (j as f64 + 0.5) * sp.cell])
                })
            })
        };
        let covered = lattice && cells();
        if covered {
            gone[k] = true;
        }
    }
    lines.into_iter().zip(gone).filter(|(_, g)| !g).map(|(l, _)| l).collect()
}
