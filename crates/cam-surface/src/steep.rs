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
//! **Links** lift just over what lies between (to the link height where nothing lower is clear),
//! cross and come down over the next start, the last stretch at the plunge feed, as parallel's do;
//! the next pass close by is reached staying down. Steep contours go down one hole, boss or wall at a time.
//! Each pass with its link is checked by [`crate::verify::verify`] before it is kept; one that
//! fails is left out and named, so the rest of the toolpath is still made (George, 2026-12-06).

use solidcraft_cam_model::{CutDirection, Finding, FindingKind, Move, MoveKind, MoveRole};

use crate::band::{self, EdgeBand};
use crate::parallel::{self, Parallel, Planned};

use crate::path::{follow, widened};
use crate::search::{Fit, MoveCheck, Touching};
use crate::stack::{Part, Stack};
use crate::{Stop, SurfaceError, search::Surface};
use solidcraft_math::prelude::*;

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
    /// Spiral the steep contours (George, 2026-12-09: a spiral option for steep walls, for
    /// steel): where a closed contour has one closed contour below it, the tool goes down to it
    /// over one lap instead of stepping down, and the last of the run is cut flat once. Always
    /// one way round (climb, or conventional when asked).
    pub spiral: bool,
    /// The most stock (mm) the operations before this one leave on the walls, as far as is known:
    /// contours no farther apart than this are cut a height at a time ([`FEATURE_APART`] at least).
    pub wall_left: f64,
}

const AXIS: [f64; 3] = [0.0, 0.0, 1.0];

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { kind, to, axis: AXIS, feed, role: Default::default() }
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
    /// The tip heights at the cells' corners, as far as they are known.
    heights: crate::waterline::Heights,
}

impl Split {
    #[cfg(test)]
    pub(crate) fn for_tests(origin: [f64; 2], cell: f64, n: usize, m: usize, shallow: Vec<bool>) -> Self {
        let steep: Vec<bool> = shallow.iter().map(|&b| !b).collect();
        Split { origin, cell, n, m, shallow_grown: shallow.clone(), shallow, steep_grown: steep, steep_z: None, heights: Default::default() }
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
fn split(part: &dyn Surface, stack: &Stack, min: [f64; 2], max: [f64; 2], s: &SteepShallow, stop: Stop) -> Result<Split, SurfaceError> {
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
            // Each looked for from the one before it: the same answer, found sooner.
            let mut near = None;
            (0..=m)
                .map(|j| {
                    let (x, y) = (min[0] + i as f64 * cell, min[1] + j as f64 * cell);
                    let d = match near {
                        Some(near) => part.drop_near(stack, x, y, near, dtol, stop)?,
                        None => part.drop(stack, x, y, dtol, stop)?,
                    };
                    near = d.z;
                    let known = d.z.filter(|_| d.settled).unwrap_or(f64::NEG_INFINITY);
                    Ok((d.z.map_or(s.floor, |z| z.max(s.floor)), known))
                })
                .collect::<Result<(Vec<f64>, Vec<f64>), SurfaceError>>()
        },
        &mut |started| stop.report(0.1 * started as f64 / (n + 1) as f64),
    )?;
    let (rows, known): (Vec<Vec<f64>>, Vec<Vec<f64>>) = rows.into_iter().unzip();
    let heights = crate::waterline::Heights { origin: min, cell, rows: known, within: dtol };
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
    Ok(Split { origin: min, cell, n, m, shallow, shallow_grown, steep_grown, steep_z, heights })
}

/// Steep and shallow passes over `part` with `stack`, inside `region` (closed loops the tool's
/// centre may be in, in the toolpath frame's XY: outer loops counter-clockwise, holes clockwise).
pub fn steep_shallow(part: &dyn Surface, stack: &Stack, region: &[Vec<[f64; 2]>], s: &SteepShallow, stop: Stop) -> Result<Planned, SurfaceError> {
    plan(part, stack, region, s, true, stop)
}

/// Contour (waterline) passes only: the steep side of [`steep_shallow`], every wall steeper than
/// `s.slope` cut at `s.stepdown` a level, the flatter areas left alone (a 3D Contour finish).
pub fn contours(part: &dyn Surface, stack: &Stack, region: &[Vec<[f64; 2]>], s: &SteepShallow, stop: Stop) -> Result<Planned, SurfaceError> {
    plan(part, stack, region, s, false, stop)
}

fn plan(part: &dyn Surface, stack: &Stack, region: &[Vec<[f64; 2]>], s: &SteepShallow, shallow: bool, stop: Stop) -> Result<Planned, SurfaceError> {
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

    let mut clock = crate::stage_times::Clock::new(if shallow { "Steep and shallow" } else { "3D Contour" });
    let sp = split(part, stack, min, max, s, stop)?;
    clock.lap("split into steep and shallow");
    let mut out = Planned::default();
    let mut at: Option<[f64; 3]> = None;
    let from = out.moves.len();
    // Slopes asked for all on one side of the split leave the other kind nothing to cut.
    let [flattest, steepest] = part.touched_slopes().unwrap_or([0.0, std::f64::consts::FRAC_PI_2]);
    if steepest > s.slope {
        let before = out.moves.len();
        let apart = steep_passes(part, stack, region, &sp, s, !shallow, link_z, &mut out, &mut at, stop)?;
        let first = out.moves.iter().skip(before).find(|m| m.kind != MoveKind::Rapid);
        out.stepped = apart.zip(first.map(|m| m.to));
    }
    clock.lap("steep contours, all");
    named(&mut out, from, "Steep contours");
    if shallow && flattest < s.slope {
        shallow_passes(part, stack, region, &sp, s, link_z, &mut out, &mut at, stop)?;
        clock.lap("shallow passes, all");
    }
    clock.report();
    if let Some(end) = at
        && end[2] < link_z
    {
        out.moves.push(mv(MoveKind::Rapid, [end[0], end[1], link_z], 0.0));
    }
    stop.report(1.0);
    out.findings = held_once(std::mem::take(&mut out.findings));
    Ok(out)
}

/// The findings with every "holder or shank kept the tool up" folded into one, at the worst
/// (George, 2026-12-09: 103 near-identical lines on one Steep & Shallow).
pub(crate) fn held_once(found: Vec<Finding>) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::with_capacity(found.len());
    let mut one: Option<usize> = None;
    for f in found {
        let FindingKind::HolderLimited { lift } = f.kind else {
            out.push(f);
            continue;
        };
        match one.and_then(|i| out.get_mut(i)) {
            Some(kept) => {
                if let FindingKind::HolderLimited { lift: worst } = &mut kept.kind
                    && lift > *worst
                {
                    *worst = lift;
                    kept.at = f.at;
                }
            }
            None => {
                one = Some(out.len());
                out.push(f);
            }
        }
    }
    out
}

/// The box of the region's loops.
fn extent(region: &[Vec<[f64; 2]>]) -> Option<([f64; 2], [f64; 2])> {
    region.iter().flatten().fold(None, |acc, p| {
        Some(acc.map_or((*p, *p), |(lo, hi): ([f64; 2], [f64; 2])| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])))
    })
}

/// What became of a pass: its moves (link included) smoothed and proved, or where it could not
/// be proved.
enum Kept {
    Moves(Vec<Move>),
    Unreached([f64; 3]),
    Nothing,
}

/// A pass and its link, smoothed if asked and checked: what [`keep`] keeps. `at`: where the tool
/// is before it.
#[allow(clippy::too_many_arguments)]
fn prove(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    s: &SteepShallow,
    mut section: Vec<Move>,
    cut_from: usize,
    check: &[f64],
    at: Option<[f64; 3]>,
    stop: Stop,
) -> Result<Kept, SurfaceError> {
    if section.is_empty() {
        return Ok(Kept::Nothing);
    }
    let proved = crate::smooth::Proved::at(check.first().copied().unwrap_or(s.tolerance));
    if let Some(t) = s.smoothing {
        let guard = crate::smooth::SurfaceGuard { part, stack, region: Some(region), proved: &proved, stop };
        let cancelled = || stop.check().is_err();
        let smoothed = solidcraft_cam_smooth::smooth(&section, at, t, &guard, &|k| k == cut_from, &cancelled).map_err(|e| match e {
            solidcraft_cam_smooth::SmoothError::Cancelled => SurfaceError::Cancelled,
            solidcraft_cam_smooth::SmoothError::Tolerance(v) => SurfaceError::Parameter { name: "smoothing tolerance", value: v },
        })?;
        section = smoothed.moves;
    }
    // The last check, at each resolution in turn (a proof at any of them is a proof).
    let mut failed = None;
    for &t in check {
        match crate::verify::verify_rest(part, stack, Some(region), &section, at, t, &proved, stop) {
            Ok(()) => return Ok(Kept::Moves(section)),
            Err(SurfaceError::Unsafe { x, y, z, .. }) => failed = Some([x, y, z]),
            Err(e) => return Err(e),
        }
    }
    Ok(failed.map_or(Kept::Nothing, Kept::Unreached))
}

/// Puts what [`prove`] made into `out`, the tool then where it ends.
fn apply(kept: Kept, out: &mut Planned, at: &mut Option<[f64; 3]>) {
    match kept {
        Kept::Moves(section) => {
            *at = section.last().map(|m| m.to).or(*at);
            out.moves.extend(section);
        }
        Kept::Unreached(p) => out.findings.push(Finding { at: p, kind: FindingKind::Unreached }),
        Kept::Nothing => {}
    }
}

/// The section for `pts` (a pass, its first point where it starts): the link from `at`, then
/// the pass at the feed. With where its cut starts.
fn section_of(at: Option<[f64; 3]>, pts: &[[f64; 3]], link_z: f64, s: &SteepShallow, how: &Link) -> (Vec<Move>, usize) {
    let mut section = Vec::new();
    let Some(&first) = pts.first() else { return (section, 0) };
    match (how, at) {
        (Link::Stay, Some(_)) => section.push(mv(MoveKind::Linear, first, s.feed)),
        (Link::Along(over), Some(_)) => section.extend(over.iter().chain([&first]).map(|&p| mv(MoveKind::Linear, p, s.feed))),
        // A lift as any other, only lower: whoever knows the stock left lifts it over that.
        (&Link::Low(h), Some(_)) if h < link_z => {
            link(at, first, h, s, &mut section);
            for m in &mut section {
                m.role = MoveRole::Link;
            }
        }
        _ => link(at, first, link_z, s, &mut section),
    }
    let cut_from = section.len();
    for &p in &pts[1..] {
        section.push(mv(MoveKind::Linear, p, s.feed));
    }
    (section, cut_from)
}

/// How a pass is reached from where the tool is.
#[derive(Clone, Debug)]
enum Link {
    /// Straight on at the feed (the next pass close by).
    Stay,
    /// On at the feed over the part through these points (the next pass a little farther off).
    Along(Vec<[f64; 3]>),
    /// Up to this height, across and down: just over what lies between.
    Low(f64),
    /// Up to the link height, across and down.
    High,
}

/// How far over the higher end a low hop goes across (mm): the first of these clear of the part all
/// the way.
const LOW_HOPS: [f64; 5] = [1.0, 2.0, 4.0, 8.0, 16.0];

/// How far (mm) over the part a low hop stays all the way across: 0.02 in.
const HOP_CLEAR: f64 = 0.508;

/// The height, under `link_z`, a tool at `end` may cross at to over `to`: the lowest of
/// [`LOW_HOPS`] over the higher of the two proved [`HOP_CLEAR`] clear of the part. A lift to the link height goes
/// over the raw stock's top and back for every pass (12,600 of them on one comparison part). `None`
/// where none is, or where going up is quicker: down there the tool crosses at the link feed, not at
/// a rapid ([`crate::hop`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn low_hop(
    part: &dyn Surface,
    stack: &Stack,
    end: [f64; 3],
    to: [f64; 3],
    link_z: f64,
    feed: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<Option<f64>, SurfaceError> {
    for rise in LOW_HOPS {
        let h = end[2].max(to[2]) + rise;
        if h >= link_z || !crate::hop::low_is_quicker(end, to, h, link_z, feed) {
            return Ok(None);
        }
        // Clear from a little lower: a hop never skims the part.
        let low = h - HOP_CLEAR;
        if part.check_move(stack, [end[0], end[1], low], [to[0], to[1], low], 0.25 * tolerance, stop)? == MoveCheck::Clear {
            return Ok(Some(h));
        }
    }
    Ok(None)
}

/// Whether the pass starting at `first` may be reached from `at` by staying down (George,
/// 2026-12-09: cutting both ways "it lifts every time ... instead of doing a small arc"): the
/// next pass close by (within two stepovers across and two stepdowns up or down), and
/// the move between them inside the region. The move itself is proved with the pass.
fn may_stay(region: &[Vec<[f64; 2]>], s: &SteepShallow, at: Option<[f64; 3]>, first: Option<&[f64; 3]>) -> bool {
    let (Some(end), Some(to)) = (at, first) else { return false };
    (to[0] - end[0]).det_hypot(to[1] - end[1]) <= 2.0 * s.stepover.max(s.stepdown)
        && (to[2] - end[2]).abs() <= 2.0 * s.stepdown.max(s.stepover)
        && within(region, end, *to)
}

/// Whether the way straight from `a` to `b` stays in the region, along its edge too: rows that end
/// on a part's straight side are joined along it.
pub(crate) fn within(region: &[Vec<[f64; 2]>], a: [f64; 3], b: [f64; 3]) -> bool {
    crate::region::holds(region, [a[0], a[1]], [b[0], b[1]], 1e-9 * (1.0 + b[0].abs().max(b[1].abs())))
}

/// The way over the part from `at` to a shallow pass starting at `first`, up to the tool's radius
/// away: rows that end along a wall at an angle to them start more than [`may_stay`]'s reach apart,
/// and the tool hopped up and down at the foot of the wall once a row (George's part, 2026-12-23).
/// `None` where it isn't both ways, goes out of the region or climbs or drops on the way.
fn along_part(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    s: &SteepShallow,
    at: Option<[f64; 3]>,
    first: Option<&[f64; 3]>,
    stop: Stop,
) -> Result<Option<Vec<[f64; 3]>>, SurfaceError> {
    let (Some(end), Some(&to)) = (at, first) else { return Ok(None) };
    let reach = stack.pieces.first().map_or(0.0, |p| p.radius);
    let far = (to[0] - end[0]).det_hypot(to[1] - end[1]);
    if s.direction != CutDirection::Both || far > reach || far <= s.tolerance || !within(region, end, to) {
        return Ok(None);
    }
    over_part(part, stack, [end, to], s.floor, s.stepover, s.tolerance, stop)
}

/// The points between the two `ends` with the tool resting on the part, no lower than `floor`.
/// `None` where they can't be told or go more than `rise` past the ends' heights. The moves from
/// and to the ends are the caller's to prove.
pub(crate) fn over_part(
    part: &dyn Surface,
    stack: &Stack,
    ends: [[f64; 3]; 2],
    floor: f64,
    rise: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<Option<Vec<[f64; 3]>>, SurfaceError> {
    let [end, to] = ends;
    let over = follow(part, stack, [end[0], end[1]], [to[0], to[1]], floor, tolerance, stop)?;
    let (low, high) = (end[2].min(to[2]) - rise, end[2].max(to[2]) + rise);
    if !over.unsettled.is_empty() || over.points.iter().any(|p| p[2] < low || p[2] > high) {
        return Ok(None);
    }
    let apart = |p: &[f64; 3], q: [f64; 3]| (p[0] - q[0]).det_hypot(p[1] - q[1]) > tolerance;
    Ok(Some(over.points.into_iter().filter(|p| apart(p, end) && apart(p, to)).collect()))
}

/// The pass `pts` from `at`, proved: staying down onto it where [`may_stay`] allows and the
/// whole section then proves clear, else up across the link height and down. `shallow`: a pass of
/// the shallow side, which may also be reached over the part ([`along_part`]).
#[allow(clippy::too_many_arguments)]
fn prove_pass(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    s: &SteepShallow,
    pts: &[[f64; 3]],
    link_z: f64,
    check: &[f64],
    at: Option<[f64; 3]>,
    shallow: bool,
    stop: Stop,
) -> Result<Kept, SurfaceError> {
    let mut tries = Vec::new();
    if may_stay(region, s, at, pts.first()) {
        tries.push(Link::Stay);
    }
    if shallow && let Some(over) = along_part(part, stack, region, s, at, pts.first(), stop)? {
        tries.push(Link::Along(over));
    }
    // Else a hop just over what lies between (George: over a hole "staying low", not to the
    // retract), whichever way the passes run.
    let tolerance = check.first().copied().unwrap_or(s.tolerance);
    if let (Some(end), Some(&to)) = (at, pts.first())
        && let Some(h) = low_hop(part, stack, end, to, link_z, s.feed, tolerance, stop)?
    {
        tries.push(Link::Low(h));
    }
    for how in &tries {
        let (section, cut_from) = section_of(at, pts, link_z, s, how);
        if let Kept::Moves(m) = prove(part, stack, region, s, section, cut_from, check, at, stop)? {
            return Ok(Kept::Moves(m));
        }
    }
    let (section, cut_from) = section_of(at, pts, link_z, s, &Link::High);
    prove(part, stack, region, s, section, cut_from, check, at, stop)
}

/// The passes, each with its link, smoothed, checked and kept (or left out and named) in turn,
/// as one after another would; but worked out on every core at once (George, 2026-12-08: a
/// small plate took minutes, the smoothing and last check of each pass waiting on the one
/// before). Passes come in groups (one per height on the steep side) done group after group.
/// Each pass is worked out on the guess that the one before it was kept and ends where its last
/// point is; where a guess turns out wrong (a pass left out, or ending elsewhere), the passes
/// from there are worked out again from where the tool really is. With `nearest`, the next pass
/// of a group is the one starting nearest the tool (as the guess sees it), as the steep side's do;
/// else they go in order, as the shallow side's do.
#[allow(clippy::too_many_arguments)]
/// Passes [`keep_all`] proves at once for each worker thread.
const KEEP_WINDOW_PER_THREAD: usize = 4;

fn keep_all(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    s: &SteepShallow,
    link_z: f64,
    groups: Vec<Vec<Vec<[f64; 3]>>>,
    check: &[f64],
    nearest: bool,
    out: &mut Planned,
    at: &mut Option<[f64; 3]>,
    stop: Stop,
) -> Result<(), SurfaceError> {
    let mut left: std::collections::VecDeque<Vec<Vec<[f64; 3]>>> = groups
        .into_iter()
        .map(|mut g| {
            g.retain(|p| p.len() >= 2);
            g
        })
        .filter(|g| !g.is_empty())
        .collect();
    let flag = stop.flag();
    let pick = |g: &[Vec<[f64; 3]>], from: Option<[f64; 3]>| -> usize {
        if !nearest {
            return 0;
        }
        let from = from.unwrap_or([0.0, 0.0, link_z]);
        g.iter()
            .enumerate()
            .map(|(i, p)| (i, (p[0][0] - from[0]).hypot(p[0][1] - from[1])))
            .fold((0, f64::INFINITY), |acc, x| if x.1 < acc.1 { x } else { acc })
            .0
    };
    let take = |g: &mut Vec<Vec<[f64; 3]>>, k: usize| if nearest { g.swap_remove(k) } else { g.remove(k) };
    // Passes proved in one round: a window, never every pass left, so a part where many guesses
    // go wrong (passes left out, the tool not where the guess put it) costs at most a window's
    // proofs per wrong guess, not every remaining pass (Verify Vera, 2026-12-09).
    let window = KEEP_WINDOW_PER_THREAD * solidcraft_cam_par::threads().max(1);
    while !left.is_empty() {
        stop.check()?;
        // The order, which group each pass is of, and where the tool is before each on the guess.
        let mut order: Vec<Vec<[f64; 3]>> = Vec::new();
        let mut of: Vec<usize> = Vec::new();
        let mut guesses: Vec<Option<[f64; 3]>> = Vec::new();
        let mut guess = *at;
        for (gi, mut g) in std::mem::take(&mut left).into_iter().enumerate() {
            while !g.is_empty() {
                let k = pick(&g, guess);
                let piece = take(&mut g, k);
                guesses.push(guess);
                guess = piece.last().copied();
                order.push(piece);
                of.push(gi);
            }
        }
        let n = order.len().min(window);
        let made = solidcraft_cam_par::try_map(n, |i| {
            let (Some(pts), Some(&g)) = (order.get(i), guesses.get(i)) else { return Ok(Kept::Nothing) };
            prove_pass(part, stack, region, s, pts, link_z, check, g, !nearest, Stop::quiet(flag))
        })?;
        let mut redo = None;
        for (i, kept) in made.into_iter().enumerate() {
            if guesses.get(i).copied().flatten() != *at {
                redo = Some(i);
                break;
            }
            apply(kept, out, at);
        }
        // Past the window with every guess right: the rest goes back unproved, and is planned
        // again from where the tool is (the same order, so the same moves).
        let (i, wrong) = match redo {
            Some(i) => (i, true),
            None if n < order.len() => (n, false),
            None => break,
        };
        // The passes from the wrong guess (or the window's end) on, back in their groups.
        let rest_of = of.split_off(i);
        let mut last = None;
        for (piece, gi) in order.split_off(i).into_iter().zip(rest_of) {
            match left.back_mut() {
                Some(g) if last == Some(gi) => g.push(piece),
                _ => left.push_back(vec![piece]),
            }
            last = Some(gi);
        }
        // After a wrong guess, the first of them (the nearest of its group to where the tool
        // really is) is proved from there, so every round keeps at least one pass.
        if !wrong {
            continue;
        }
        if let Some(g) = left.front_mut() {
            let k = pick(g, *at);
            let piece = take(g, k);
            if g.is_empty() {
                left.pop_front();
            }
            let kept = prove_pass(part, stack, region, s, &piece, link_z, check, *at, !nearest, stop)?;
            apply(kept, out, at);
        }
    }
    Ok(())
}

/// How far apart (in stepovers) [`by_area`] reads a pass.
const AREA_READ: f64 = 4.0;

/// The shallow passes `runs`, one flat after another: passes a stepover apart at about the same
/// height are one area's and keep their order, and each area is finished before the next, the one
/// starting nearest the tool. Laid out row by row over the whole part, a row over a low pad and a
/// higher flat jumped between the two every time, a slope the steep passes cut standing between
/// them (George, 2026-12-23: "S&S is doing some weird stuff in the air here").
fn by_area(runs: Vec<Vec<[f64; 3]>>, s: &SteepShallow, from: Option<[f64; 3]>) -> Vec<Vec<Vec<[f64; 3]>>> {
    let stepover = s.stepover;
    if runs.len() < 2 {
        return vec![runs];
    }
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    let mut up: Vec<usize> = (0..runs.len()).collect();
    // Two passes a stepover apart have points read on them this close, wherever those fall. The
    // shallow side's slope is under 45 degrees by default: as much up or down as across.
    let gap = AREA_READ * stepover;
    let reach = (1.25 * stepover).det_hypot(0.5 * gap);
    let mut squares: std::collections::HashMap<(i64, i64), Vec<([f64; 3], usize)>> = std::collections::HashMap::new();
    for (i, run) in runs.iter().enumerate() {
        for w in run.windows(2) {
            let n = ((w[1][0] - w[0][0]).det_hypot(w[1][1] - w[0][1]) / gap).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let q = [0, 1, 2].map(|c| w[0][c] + t * (w[1][c] - w[0][c]));
                let at = ((q[0] / reach).floor() as i64, (q[1] / reach).floor() as i64);
                for x in -1..=1 {
                    for y in -1..=1 {
                        for &(p, j) in squares.get(&(at.0.saturating_add(x), at.1.saturating_add(y))).into_iter().flatten() {
                            if (p[0] - q[0]).det_hypot(p[1] - q[1]) <= reach && (p[2] - q[2]).abs() <= reach {
                                let (a, b) = (root(&mut up, i), root(&mut up, j));
                                up[a] = b;
                            }
                        }
                    }
                }
                let here = squares.entry(at).or_default();
                if here.last().is_none_or(|&(p, j)| j != i || (p[0] - q[0]).det_hypot(p[1] - q[1]) > 0.5 * stepover) {
                    here.push((q, i));
                }
            }
        }
    }
    let mut areas: Vec<(usize, Vec<Vec<[f64; 3]>>)> = Vec::new();
    for (i, run) in runs.into_iter().enumerate() {
        let r = root(&mut up, i);
        match areas.iter_mut().find(|(a, _)| *a == r) {
            Some((_, area)) => area.push(run),
            None => areas.push((r, vec![run])),
        }
    }
    let mut out = Vec::with_capacity(areas.len());
    let mut at = from;
    while !areas.is_empty() {
        let far = |area: &[Vec<[f64; 3]>]| match (at, area.first().and_then(|r| r.first())) {
            (Some(p), Some(q)) => (p[0] - q[0]).det_hypot(p[1] - q[1]),
            _ => 0.0,
        };
        let next = (0..areas.len()).min_by(|&a, &b| far(&areas[a].1).total_cmp(&far(&areas[b].1))).unwrap_or(0);
        let (_, area) = areas.remove(next);
        let area = if s.direction == CutDirection::Both { one_side_first(area, AREA_READ * stepover) } else { area };
        at = area.last().and_then(|r| r.last()).copied().or(at);
        out.push(area);
    }
    out
}

/// How many passes past the one just cut [`one_side_first`] looks at for the next.
const SIDE_READ: usize = 64;

/// One area's passes `runs`, row after row and cut both ways, put so that where a boss or a hole
/// splits the rows one side is finished before the other: after each pass comes the one starting
/// nearest its end, within `near`, of the next ones; else the first row still left. Row by row the
/// tool jumped over the boss on every one.
fn one_side_first(runs: Vec<Vec<[f64; 3]>>, near: f64) -> Vec<Vec<[f64; 3]>> {
    let mut left: Vec<Option<Vec<[f64; 3]>>> = runs.into_iter().map(Some).collect();
    let mut out: Vec<Vec<[f64; 3]>> = Vec::with_capacity(left.len());
    let (mut first, mut next) = (0, None);
    while first < left.len() {
        let k = next.take().unwrap_or(first);
        if let Some(run) = left.get_mut(k).and_then(Option::take) {
            if let Some(&end) = run.last() {
                let ahead = left.iter().enumerate().skip(k + 1).filter_map(|(i, r)| Some((i, *r.as_ref()?.first()?))).take(SIDE_READ);
                next = ahead
                    .map(|(i, p)| (i, (p[0] - end[0]).det_hypot(p[1] - end[1]).det_hypot(p[2] - end[2])))
                    .filter(|&(_, far)| far <= near)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i);
            }
            out.push(run);
        }
        while left.get(first).is_some_and(Option::is_none) {
            first += 1;
        }
    }
    out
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

/// A side of an outline to look along for its wall: which side, whether its start and its end
/// found one, and the shares of its length to look at, in order.
type Side = (usize, [bool; 2], Vec<f64>);

/// Where to look along the sides of the closed outline `lp` beside a point that found no wall (not
/// `found`), from each lost end on: a cell off it, then twice as far each time. A side lost at
/// both ends is looked along from each to the middle, where `wall` says that is on ground to cut:
/// a wall between two corners the tool can't stand at can be all of a long pass.
fn beside_lost(lp: &[[f64; 2]], found: &[Option<Pushed>], cell: f64, wall: &dyn Fn([f64; 2]) -> bool) -> Vec<Side> {
    let mut out = Vec::new();
    for (i, (&a, &b)) in lp.iter().zip(lp.iter().cycle().skip(1)).enumerate() {
        let at = |k: usize| found.get(k % lp.len()).is_some_and(Option::is_some);
        let l = (b[0] - a[0]).det_hypot(b[1] - a[1]);
        if !(l > 2.0 * cell && cell > 0.0) {
            continue;
        }
        let off = |to: f64| std::iter::successors(Some(cell), |d| Some(2.0 * d)).take_while(move |d| *d < to).map(move |d| d / l);
        let ends = [at(i), at(i + 1)];
        let mut shares: Vec<f64> = match ends {
            [true, true] => continue,
            [true, false] => off(l).map(|t| 1.0 - t).collect(),
            [false, true] => off(l).collect(),
            [false, false] if wall([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]) => {
                off(0.5 * l).chain([0.5]).chain(off(0.5 * l).map(|t| 1.0 - t)).collect()
            }
            [false, false] => continue,
        };
        shares.sort_by(f64::total_cmp);
        out.push((i, ends, shares));
    }
    out
}

/// What `look` finds along a side at `shares` of its length (in order), and wherever the wall ends
/// between two of them, or between one and an end of the side (`ends`: whether each found it), by
/// halves down to `near` (a share too), so no more than that of the wall is left out. In the
/// side's order.
fn to_where_the_wall_ends(
    ends: [bool; 2],
    shares: &[f64],
    near: f64,
    look: &dyn Fn(f64) -> Result<Option<Pushed>, SurfaceError>,
) -> Result<Vec<Option<Pushed>>, SurfaceError> {
    let mut seen = Vec::with_capacity(shares.len());
    for &t in shares {
        seen.push((t, look(t)?));
    }
    let stops: Vec<(f64, bool)> =
        std::iter::once((0.0, ends[0])).chain(seen.iter().map(|(t, q)| (*t, q.is_some()))).chain([(1.0, ends[1])]).collect();
    for w in stops.windows(2).filter(|w| w[0].1 != w[1].1) {
        let (mut found, mut lost) = if w[0].1 { (w[0].0, w[1].0) } else { (w[1].0, w[0].0) };
        while (found - lost).abs() > near.max(1e-6) {
            let t = 0.5 * (found + lost);
            let q = look(t)?;
            *(if q.is_some() { &mut found } else { &mut lost }) = t;
            seen.push((t, q));
        }
    }
    seen.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(seen.into_iter().map(|(_, q)| q).collect())
}

/// The passes of each level, for asking whether one runs near a place.
struct ByLevel<'a> {
    levels: Vec<Vec<([[f64; 2]; 2], &'a [[f64; 3]])>>,
}

impl<'a> ByLevel<'a> {
    fn of(levels: usize, passes: impl Iterator<Item = (usize, &'a Vec<[f64; 3]>)>) -> Self {
        let mut by = vec![Vec::new(); levels];
        // A long pass in stretches, each with its own box: most are passed over by that alone.
        let stretches =
            passes.flat_map(|(li, p)| (0..p.len().saturating_sub(1)).step_by(32).filter_map(move |i| Some((li, p.get(i..p.len().min(i + 33))?))));
        for (li, p) in stretches {
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for q in p {
                (lo, hi) = ([lo[0].min(q[0]), lo[1].min(q[1])], [hi[0].max(q[0]), hi[1].max(q[1])]);
            }
            if let Some(level) = by.get_mut(li) {
                level.push(([lo, hi], p));
            }
        }
        ByLevel { levels: by }
    }

    /// Whether a pass of level `li` runs within `near` of `q`, seen from above.
    fn near(&self, li: usize, q: [f64; 3], near: f64) -> bool {
        self.levels.get(li).into_iter().flatten().any(|([lo, hi], p)| {
            (0..2).all(|k| q[k] >= lo[k] - near && q[k] <= hi[k] + near)
                && p.windows(2).any(|w| {
                    let (a, d) = (w[0], [w[1][0] - w[0][0], w[1][1] - w[0][1]]);
                    let l2 = d[0] * d[0] + d[1] * d[1];
                    let t = if l2 > 0.0 { (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0) } else { 0.0 };
                    (q[0] - a[0] - t * d[0]).det_hypot(q[1] - a[1] - t * d[1]) <= near
                })
        })
    }
}

impl ByLevel<'_> {
    /// How many levels in a row, `li` among them, have no pass at `q` between two that do: 1 or 2,
    /// `None` where neither fits. A pass counts within `near` of `q`, two levels away too: twice as
    /// far would take in another wall's beside a top rim.
    fn missing(&self, li: usize, q: [f64; 3], near: f64) -> Option<usize> {
        let cuts = |to: Option<usize>| to.is_some_and(|to| self.near(to, q, near));
        (1..=MOST_IN_A_ROW).find(|gone| (1..=*gone).any(|up| cuts(li.checked_sub(up)) && cuts(li.checked_add(gone + 1 - up))))
    }
}

/// The most levels in a row whose trimmed passes come back between two that cut: two went missing
/// together for 3 in of a wall (SurfCAM row 39, 2026-12-25). More is an edge the tool rolls round.
const MOST_IN_A_ROW: usize = 2;

/// The pass `whole`, trimmed to `kept` (a run of its points, or nothing), with the trimmed
/// stretches that lie `between` the passes above and below put back, found to `step`.
fn put_back(whole: &[[f64; 3]], kept: &[[f64; 3]], step: f64, between: &dyn Fn([f64; 3]) -> bool) -> Vec<Vec<[f64; 3]>> {
    let first = kept.first().and_then(|a| whole.iter().position(|q| q == a)).unwrap_or(whole.len());
    let last = first + kept.len().saturating_sub(1);
    let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut run: Vec<[f64; 3]> = Vec::new();
    for (i, w) in whole.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        if !kept.is_empty() && i >= first && i < last {
            if run.last() != Some(&a) {
                runs.push(std::mem::replace(&mut run, vec![a]));
            }
            run.push(b);
            continue;
        }
        let n = (((b[0] - a[0]).det_hypot(b[1] - a[1]) / step.max(1e-3)).ceil().max(1.0) as usize).min(MAX_PUT_BACK);
        let on = |k: usize| match k {
            0 => a,
            k if k == n => b,
            k => [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * k as f64 / n as f64),
        };
        let mut was = between(a);
        if !was || run.last() != Some(&a) {
            runs.push(std::mem::take(&mut run));
        }
        if was && run.is_empty() {
            run.push(a);
        }
        for k in 1..=n {
            let now = between(on(k));
            match (was, now) {
                (false, true) => run = vec![on(k)],
                (true, false) => {
                    if run.last() != Some(&on(k - 1)) {
                        run.push(on(k - 1));
                    }
                    runs.push(std::mem::take(&mut run));
                }
                _ => {}
            }
            was = now;
        }
        if was && run.last() != Some(&b) {
            run.push(b);
        }
    }
    runs.push(run);
    runs.retain(|r| r.len() >= 2);
    runs
}

/// What is said where `gone` passes in a row are left out between two that cut (its lengths: how
/// much of them, the height of one), and in how many `more` places one is.
fn pass_left_out(gone: usize, more: usize) -> String {
    let more = match more {
        0 => String::new(),
        1 => ", and in 1 more place".to_string(),
        n => format!(", and in {n} more places"),
    };
    let (passes, high) =
        if gone > 1 { (format!("{gone} passes in a row are"), format!("{} times", gone + 1)) } else { ("One pass is".into(), "twice".into()) };
    format!("{passes} left out here for {{}}, at Z {{}}{more}, between two that cut, so the step there is {high} as high. Look it over in Simulate")
}

/// The flattest wall (from flat, radians: 30 degrees) whose next pass is looked for beside a place.
const LEAST_WALL: f64 = std::f64::consts::FRAC_PI_6;

/// Shorter than this (mm) a missing stretch is not named: .05 in.
const LEFT_OUT_NAMED: f64 = 1.27;

/// A level's height, what it could not settle, and its loops: outward normals and points.
type Outline = (f64, Option<Finding>, Vec<(Vec<[f64; 2]>, Vec<[f64; 2]>)>);

/// The longest stretch of an outline to `cut` that has no pass at its own height (within `reach`)
/// but one above and one below (within `next_level` more, up to two levels missing in a
/// row), whatever took it, and how many more
/// there are: nothing is left out between two passes with nothing said (Verify Vera on SurfCAM row
/// 39, 2026-12-25).
fn left_out(
    outlines: &[Outline],
    at: &[(usize, usize)],
    passes: &[Vec<[f64; 3]>],
    next_level: f64,
    reach: f64,
    cut: &(dyn Fn([f64; 3]) -> Result<bool, SurfaceError> + Sync),
    flag: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Option<Finding>, SurfaceError> {
    let by = ByLevel::of(outlines.len(), at.iter().map(|a| a.0).zip(passes));
    let lost = |li: usize, q: [f64; 3]| {
        let gone = if by.near(li, q, reach) { None } else { by.missing(li, q, next_level + reach) };
        Ok::<usize, SurfaceError>(match gone {
            Some(gone) if cut(q)? => gone,
            _ => 0,
        })
    };
    let found = solidcraft_cam_par::try_map(outlines.len(), |li| {
        let mut found: Vec<([f64; 3], f64, usize)> = Vec::new();
        let Some((z, _, loops)) = outlines.get(li) else { return Ok(found) };
        for (_, lp) in loops {
            Stop::quiet(flag).check()?;
            // Round the loop: a place, how much of it stands for, and how many are lost in a row.
            let mut round: Vec<([f64; 3], f64, usize)> = Vec::new();
            for (a, b) in lp.iter().zip(lp.iter().cycle().skip(1)) {
                let l = (b[0] - a[0]).det_hypot(b[1] - a[1]);
                let n = ((l / reach).ceil().max(1.0) as usize).min(MAX_PUT_BACK);
                for k in 0..n {
                    let t = (k as f64 + 0.5) / n as f64;
                    let q = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), *z];
                    round.push((q, l / n as f64, lost(li, q)?));
                }
            }
            // From a place that has its pass, so a stretch over the loop's own start is one.
            let from = round.iter().position(|q| q.2 == 0).unwrap_or(0);
            round.rotate_left(from);
            found.extend(round.chunk_by(|a, b| (a.2 > 0) == (b.2 > 0)).filter_map(|run| {
                let first = run.first().filter(|q| q.2 > 0)?;
                let long = run.iter().map(|q| q.1).sum::<f64>();
                let gone = run.iter().map(|q| q.2).max().unwrap_or(1);
                (long > LEFT_OUT_NAMED).then_some((first.0, long, gone))
            }));
        }
        Ok(found)
    })?;
    let count = found.iter().map(Vec::len).sum::<usize>();
    let worst = found.into_iter().flatten().reduce(|a, b| if b.1 > a.1 { b } else { a });
    Ok(worst.map(|(at, l, gone)| Finding { at, kind: FindingKind::note(pass_left_out(gone, count.saturating_sub(1)), &[l, at[2]]) }))
}

/// Places looked at along one move by [`put_back`] at most.
const MAX_PUT_BACK: usize = 10_000;

/// Pushes `p` along `n` (unit) to the edge of where `wide` may stand at `z`: a clear point with a
/// point `step` further out not clear. The edge is looked for from `guess` out (or back), doubling,
/// then halved down to `step`. `None` when nothing is touched within `reach` out, or no clear
/// point within `reach` back.
#[allow(clippy::too_many_arguments)]
fn push(
    part: &dyn Surface,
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
        clear_at(part, wide, q, z, tol, stop)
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

/// Whether the tool fits with its tip at `q`, height `z`, proved at `tol`. (A coarser first
/// question was tried: nearly every point asked is near the wall, so it only added work.)
fn clear_at(part: &dyn Surface, wide: &Stack, q: [f64; 2], z: f64, tol: f64, stop: Stop) -> Result<bool, SurfaceError> {
    Ok(part.fits(wide, q[0], q[1], z, tol, stop)? == Fit::Proved)
}

/// Takes out of an open run the points that lie back on the line it has just come along, where the next
/// goes on: pushed to the wall from places close together, two can come out in the other order, and the
/// tool went back a hair near both ends of the pass.
fn no_step_back(run: &mut Vec<Pushed>, tolerance: f64) {
    let mut out: Vec<Pushed> = Vec::with_capacity(run.len());
    for (i, &q) in run.iter().enumerate() {
        if let [.., u, v] = out[..]
            && let Some(next) = run.get(i + 1)
        {
            let d = [v.p[0] - u.p[0], v.p[1] - u.p[1]];
            let l = d[0].det_hypot(d[1]);
            // How far past `v` along the line, and how far off it.
            let past = |p: [f64; 2]| (d[0] * (p[0] - v.p[0]) + d[1] * (p[1] - v.p[1])) / l;
            let off = (d[0] * (q.p[1] - v.p[1]) - d[1] * (q.p[0] - v.p[0])).abs() / l;
            // On a round wall it lies a little beside the chord.
            let back = past(q.p);
            if l > 0.0 && (-l..=0.0).contains(&back) && off <= tolerance.max(-0.2 * back) && past(next.p) > 0.0 {
                continue;
            }
        }
        out.push(q);
    }
    *run = out;
}

/// The outline `lp` with points added where it goes in or out of what `kept` asks for, and a cell
/// further in. A straight wall's outline has points at its two ends only: with both past the
/// boundary, or on ground the shallow side cuts, the wall between them got no contour at all.
fn with_ends(lp: &[[f64; 2]], cell: f64, kept: &dyn Fn([f64; 2]) -> bool) -> Vec<[f64; 2]> {
    let mut out = Vec::with_capacity(lp.len());
    for (&a, &b) in lp.iter().zip(lp.iter().cycle().skip(1)) {
        out.push(a);
        let n = ((b[0] - a[0]).det_hypot(b[1] - a[1]) / (0.5 * cell)).ceil() as usize;
        let on = |k: usize| {
            let t = k as f64 / n as f64;
            [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
        };
        let mut before = kept(a);
        let mut last = 0;
        for k in 1..=n {
            let now = kept(on(k));
            if now != before {
                let places = if now { [k, k + 2] } else { [k.saturating_sub(3), k - 1] };
                for at in places {
                    if at > last && at < n {
                        out.push(on(at));
                        last = at;
                    }
                }
            }
            before = now;
        }
    }
    out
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

/// A move of a pass as proved: where it goes on to, or the stretch left out and whether to name it.
type Proved = Result<[f64; 3], ([f64; 3], [f64; 3], bool)>;

/// Where a pass loses a stretch to name, longer than `between` along the pass, that none of the other
/// passes (`theirs`) go over. Stretches lost one after the other are one, also over the start of a
/// `closed` pass.
fn gaps_left(steps: &[Proved], closed: bool, between: f64, theirs: &dyn Fn([f64; 2]) -> bool) -> Vec<[f64; 3]> {
    let mut gaps: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut open = false;
    for step in steps {
        match step {
            Err((a, b, true)) => match gaps.last_mut() {
                Some(way) if open => way.push(*b),
                _ => gaps.push(vec![*a, *b]),
            },
            _ => {}
        }
        open = matches!(step, Err((_, _, true)));
    }
    if closed && open && gaps.len() > 1 && matches!(steps.first(), Some(Err((_, _, true)))) {
        let start = gaps.remove(0);
        if let Some(end) = gaps.last_mut() {
            end.extend(start.into_iter().skip(1));
        }
    }
    gaps.retain(|way| leaves_a_gap(way, between, theirs));
    gaps.iter().filter_map(|way| way.first().copied()).collect()
}

/// Whether a lost stretch has more than `between` along it that none of the other passes go over.
fn leaves_a_gap(way: &[[f64; 3]], between: f64, theirs: &dyn Fn([f64; 2]) -> bool) -> bool {
    let mut run = 0.0;
    for w in way.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b[0] - a[0]).det_hypot(b[1] - a[1]);
        let n = (8.0 * len / between).ceil().clamp(1.0, 4096.0);
        for i in 0..n as usize {
            let t = (i as f64 + 0.5) / n;
            run = if theirs([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]) { 0.0 } else { run + len / n };
            if run > between * (1.0 + 1e-9) {
                return true;
            }
        }
    }
    false
}

/// Says how far apart in height the contours are, where there are any.
#[allow(clippy::too_many_arguments)]
fn steep_passes(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    sp: &Split,
    s: &SteepShallow,
    open_too: bool,
    link_z: f64,
    out: &mut Planned,
    at: &mut Option<[f64; 3]>,
    stop: Stop,
) -> Result<Option<f64>, SurfaceError> {
    let Some((zlo, zhi)) = sp.steep_z else { return Ok(None) };
    let zhi = zhi.min(s.top);
    let zlo = zlo.max(s.floor);
    if !(zhi > zlo) {
        return Ok(None);
    }
    // Heights a stepdown apart at most, from one below the top (the top itself only touches an
    // edge) down to the bottom of the steep part.
    let count = ((zhi - zlo) / s.stepdown).ceil().max(1.0);
    if !(count < parallel::MAX_PASSES as f64) {
        return Err(SurfaceError::Parameter { name: "stepdown (too many contours)", value: s.stepdown });
    }
    let count = count as usize;
    let dz = (zhi - zlo) / count as f64;
    // The box of the steep cells, with room round it. The level below follows whole cells the tool
    // is clear in, so between a wall and the box's edge at least one of them has to fit: with a
    // cell round, the -X end of a bar picked alone (its steep cells the first of the grid) had
    // none, and got two corner arcs and no pass along the wall, with nothing said (SurfCAM rows
    // 188, 236 and 260, 2026-12-23).
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for i in 0..sp.n {
        for j in 0..sp.m {
            if sp.steep_grown[i * sp.m + j] {
                let c = [sp.origin[0] + i as f64 * sp.cell, sp.origin[1] + j as f64 * sp.cell];
                let round = STEEP_BOX_CELLS * sp.cell;
                lo = [lo[0].min(c[0] - round), lo[1].min(c[1] - round)];
                hi = [hi[0].max(c[0] + sp.cell + round), hi[1].max(c[1] + sp.cell + round)];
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
    let mut clock = crate::stage_times::Clock::new("steep contours");
    let mut forward = true;
    // Each level's outline first; then every outline point of every level pushed onto the wall
    // in one spread over the cores (one spread per loop started the cores' threads afresh for
    // every hole at every height, which cost more than the pushes on a part with many small
    // loops). The same points are pushed the same way, so the answer is the same.
    let mut outlines: Vec<Outline> = Vec::new();
    for k in 1..=count {
        stop.check()?;
        stop.report(0.1 + 0.5 * k as f64 / count as f64);
        let z = zhi - dz * k as f64;
        clock.lap("other");
        let level = crate::waterline::level_over(part, &wide, z, lo, hi, sp.cell, s.tolerance, &sp.heights, stop)?;
        clock.lap("waterline levels");
        let unsettled = level.unsettled.first().map(|&p| Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
        let loops = level
            .loops
            .into_iter()
            .filter(|lp| lp.len() >= 3)
            .map(|lp| with_ends(&lp, sp.cell, &|p| sp.steep_at(p) && inside(p)))
            .map(|lp| (normals(&lp), lp))
            .collect();
        outlines.push((z, unsettled, loops));
    }
    let points: Vec<(usize, usize, usize)> = outlines
        .iter()
        .enumerate()
        .flat_map(|(li, (_, _, loops))| loops.iter().enumerate().flat_map(move |(lj, (_, lp))| (0..lp.len()).map(move |i| (li, lj, i))))
        .collect();
    clock.lap("other");
    let pushed: Vec<Option<Pushed>> = solidcraft_cam_par::try_map(points.len(), |k| {
        let Some(&(li, lj, i)) = points.get(k) else { return Ok(None) };
        let Some((z, _, loops)) = outlines.get(li) else { return Ok(None) };
        let Some((ns, lp)) = loops.get(lj) else { return Ok(None) };
        let (Some(p), Some(n)) = (lp.get(i), ns.get(i)) else { return Ok(None) };
        Ok(match push(part, &wide, *p, *n, *z, 0.5 * sp.cell, reach, step, fits_tol, Stop::quiet(flag))? {
            Some(q) if sp.steep_at(q) && inside(q) => Some(Pushed { p: q, n: *n }),
            _ => None,
        })
    })?;
    // A point lost beside a long move took all of that move with it (3.1 in on one pass, SurfCAM
    // row 39, 2026-12-25): points along those moves, thicker towards it, find where the wall ends,
    // to a cell.
    let mut before = pushed.as_slice();
    let mut added: Vec<(usize, usize, Side)> = Vec::new();
    for (li, (_, _, loops)) in outlines.iter().enumerate() {
        for (lj, (_, lp)) in loops.iter().enumerate() {
            let (these, rest) = before.split_at(lp.len().min(before.len()));
            before = rest;
            added.extend(beside_lost(lp, these, sp.cell, &|p| sp.steep_at(p) && inside(p)).into_iter().map(|side| (li, lj, side)));
        }
    }
    let more: Vec<Vec<Option<Pushed>>> = solidcraft_cam_par::try_map(added.len(), |k| {
        let Some((li, lj, (i, ends, shares))) = added.get(k) else { return Ok(Vec::new()) };
        let Some((z, _, loops)) = outlines.get(*li) else { return Ok(Vec::new()) };
        let Some((_, lp)) = loops.get(*lj) else { return Ok(Vec::new()) };
        let (Some(a), Some(b)) = (lp.get(*i), lp.get((i + 1) % lp.len().max(1))) else { return Ok(Vec::new()) };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.det_hypot(dy);
        let n = [dy / l, -dx / l];
        to_where_the_wall_ends(*ends, shares, sp.cell / l, &|t| {
            let at = [a[0] + t * dx, a[1] + t * dy];
            Ok(match push(part, &wide, at, n, *z, 0.5 * sp.cell, reach, step, fits_tol, Stop::quiet(flag))? {
                Some(q) if sp.steep_at(q) && inside(q) => Some(Pushed { p: q, n }),
                _ => None,
            })
        })
    })?;
    let mut more = added.iter().zip(more).peekable();
    clock.lap("push points onto the walls");
    stop.check()?;
    let mut levels: Vec<(f64, Option<Finding>, Vec<Vec<Pushed>>)> = Vec::new();
    let mut next = pushed.into_iter();
    for (li, (z, unsettled, loops)) in outlines.iter().enumerate() {
        let (z, unsettled) = (*z, unsettled.clone());
        let mut pieces: Vec<Vec<Pushed>> = Vec::new();
        for (lj, (_, lp)) in loops.iter().enumerate() {
            let mut pts: Vec<Option<Pushed>> = Vec::with_capacity(lp.len());
            for (i, q) in next.by_ref().take(lp.len()).enumerate() {
                pts.push(q);
                if let Some((_, along)) = more.next_if(|(at, _)| (at.0, at.1, at.2.0) == (li, lj, i)) {
                    pts.extend(along);
                }
            }
            let had = pieces.len();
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
            } else if run.len() >= 2 {
                pieces.push(std::mem::take(&mut run));
            }
            for open in pieces.iter_mut().skip(had) {
                no_step_back(open, s.tolerance);
            }
            if run.len() >= 2 {
                pieces.push(run);
            }
        }
        levels.push((z, unsettled, pieces));
    }
    // Proved moves between neighbours; a piece is cut where a move can't be proved. Each
    // stretch between two neighbours, at every height, is worked out apart on every core at once
    // (George, 2026-12-08: a small plate took minutes, the cores waiting on one hole's stretches
    // at a time): the points it ends at, in order, with the places it could not be proved (`Err`:
    // the pass ends at the point before and starts again at the next).
    let jobs: Vec<(usize, usize, usize)> = levels
        .iter()
        .enumerate()
        .flat_map(|(li, (_, _, pieces))| {
            pieces.iter().enumerate().flat_map(move |(pi, piece)| (0..piece.len().saturating_sub(1)).map(move |i| (li, pi, i)))
        })
        .collect();
    clock.lap("other");
    let stretches = solidcraft_cam_par::try_map(jobs.len(), |j| {
        let stop = Stop::quiet(flag);
        let mut steps: Vec<Result<[f64; 3], ([f64; 3], [f64; 3], bool)>> = Vec::new();
        let Some(&(li, pi, i)) = jobs.get(j) else { return Ok(steps) };
        let Some((z, _, pieces)) = levels.get(li) else { return Ok(steps) };
        let z = *z;
        let Some(piece) = pieces.get(pi) else { return Ok(steps) };
        let (Some(&w0), Some(&w1)) = (piece.get(i), piece.get(i + 1)) else { return Ok(steps) };
        // The last point of the wall's pass from `a`, inside the region, towards `m`, outside it.
        let last_in = |a: Pushed, m: Pushed| -> Result<Pushed, SurfaceError> {
            let (mut last, mut out) = (a, m);
            for _ in 0..MAX_SPLIT {
                let (dx, dy) = (out.p[0] - last.p[0], out.p[1] - last.p[1]);
                let len = dx.det_hypot(dy);
                if len <= s.tolerance {
                    break;
                }
                let at = [0.5 * (last.p[0] + out.p[0]), 0.5 * (last.p[1] + out.p[1])];
                // The way off the wall, as at `a`.
                let side = if dy * a.n[0] - dx * a.n[1] < 0.0 { -1.0 } else { 1.0 };
                let n = [side * dy / len, -side * dx / len];
                match push(part, &wide, at, n, z, 0.05 * len, reach, step, fits_tol, stop)? {
                    Some(q) if inside(q) => last = Pushed { p: q, n },
                    Some(q) => out = Pushed { p: q, n },
                    None => break,
                }
            }
            Ok(last)
        };
        let mut work = vec![(w0, w1, 0u32, false)];
        while let Some((a, b, depth, outside)) = work.pop() {
            let (pa, pb) = ([a.p[0], a.p[1], z], [b.p[0], b.p[1], z]);
            if outside {
                steps.push(Err((pa, pb, false)));
                continue;
            }
            let len = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
            // Proved at the coarser resolution where the contact is upright, else at the
            // finer one a sloped contact needs.
            let held = crate::region::holds(region, a.p, b.p, 1e-9);
            let ok = held
                && (part.check_move(stack, pa, pb, 0.5 * room, stop)? == MoveCheck::Clear
                    || part.check_move(stack, pa, pb, resolve, stop)? == MoveCheck::Clear);
            let mid = || -> Result<Option<Pushed>, SurfaceError> {
                let m = [0.5 * (a.p[0] + b.p[0]), 0.5 * (a.p[1] + b.p[1])];
                let (dx, dy) = (b.p[0] - a.p[0], b.p[1] - a.p[1]);
                let n = if len > 0.0 { [dy / len, -dx / len] } else { a.n };
                Ok(push(part, &wide, m, n, z, 0.05 * len, reach, step, fits_tol, stop)?.map(|q| Pushed { p: q, n }))
            };
            // Whether the wall stands more than `sag` off the chord's middle (on a hollow
            // wall): asked at two places on the chord's normal, which is all the sag test
            // needs, instead of pushing the middle out to the wall. Only then is the
            // middle pushed, for the point to halve at.
            let stands_off = || -> Result<bool, SurfaceError> {
                let m = [0.5 * (a.p[0] + b.p[0]), 0.5 * (a.p[1] + b.p[1])];
                let (dx, dy) = (b.p[0] - a.p[0], b.p[1] - a.p[1]);
                let n = if len > 0.0 { [dy / len, -dx / len] } else { a.n };
                let clear = |t: f64| -> Result<bool, SurfaceError> { clear_at(part, &wide, [m[0] + t * n[0], m[1] + t * n[1]], z, fits_tol, stop) };
                Ok(if clear(0.0)? { clear(sag)? } else { !clear(-sag)? })
            };
            if ok {
                // Clear, but on a hollow wall the chord can stand off it: halve it too.
                if depth < MAX_SPLIT
                    && len > s.tolerance
                    && stands_off()?
                    && let Some(m) = mid()?
                    && (m.p[0] - 0.5 * (a.p[0] + b.p[0])).hypot(m.p[1] - 0.5 * (a.p[1] + b.p[1])) > sag
                    && sp.steep_at(m.p)
                    && inside(m.p)
                {
                    work.push((m, b, depth + 1, false));
                    work.push((a, m, depth + 1, false));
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
                work.push((m, b, depth + 1, false));
                work.push((a, m, depth + 1, false));
                continue;
            }
            // Round an outside corner the wall's pass can swing out of the region between two points
            // inside it: it goes to the region's edge and on from there, and nothing is named.
            if held
                && depth < MAX_SPLIT
                && let Some(m) = mid()?
                && !inside(m.p)
            {
                let (p, q) = (last_in(a, m)?, last_in(b, m)?);
                if q.p != b.p {
                    work.push((q, b, depth + 1, false));
                }
                work.push((p, q, depth, true));
                if p.p != a.p {
                    work.push((a, p, depth + 1, false));
                }
                continue;
            }
            // Not proved: the pass ends here, named, and starts again at `b`. Across a corner of
            // the region it only leaves where it was asked to stay, and nothing is named (3D
            // Contour on a plate's two ends named two corners on every pass, all of them cut:
            // SurfCAM row 196, 2026-12-23).
            steps.push(Err((pa, pb, held)));
        }
        Ok(steps)
    })?;
    clock.lap("prove moves between points");
    let mut stretches = stretches.into_iter();
    // Each level's pieces as proved, with the level's findings so far (in the order they are
    // met); then every piece of every level trimmed and checked for the holder in one spread over
    // the cores each (not one per level, which started the cores' threads afresh at every
    // height); then each level's pieces turned for the cut direction.
    let mut proved_levels: Vec<(Vec<Finding>, Vec<Vec<[f64; 3]>>)> = Vec::new();
    // The tool cuts at both sides of a gap: no wider than the passes stand apart, it leaves no more in
    // it than they do between them. Such a one comes where a level just meets a floor by a wall. What
    // the shallow passes go over is theirs to cut, and to name.
    let between = s.stepover.min(dz);
    let theirs = !open_too && part.touched_slopes().is_none_or(|[flattest, _]| flattest < s.slope);
    for (z, unsettled, pieces) in levels {
        stop.check()?;
        let mut found: Vec<Finding> = unsettled.into_iter().collect();
        let mut proved: Vec<Vec<[f64; 3]>> = Vec::new();
        for piece in pieces {
            let Some(first) = piece.first() else { continue };
            let mut cur: Vec<[f64; 3]> = vec![[first.p[0], first.p[1], z]];
            let steps: Vec<Proved> = stretches.by_ref().take(piece.len().saturating_sub(1)).flatten().collect();
            let closed = piece.len() > 2 && piece.last().is_some_and(|last| last.p == first.p);
            let gaps = gaps_left(&steps, closed, between, &|p| theirs && sp.shallow_at(p));
            found.extend(gaps.into_iter().map(|at| Finding { at, kind: FindingKind::Unreached }));
            for step in steps {
                match step {
                    Ok(pb) => cur.push(pb),
                    Err((_, pb, _)) => {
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
        proved_levels.push((found, proved));
    }
    // With faces picked, a place that can't be cut beside another face is not theirs to name.
    if crate::picked::only_some(part) {
        for (found, _) in &mut proved_levels {
            let mut kept = Vec::new();
            for f in std::mem::take(found) {
                if crate::picked::on_picked(part, stack, f.at, s.tolerance, stop)? {
                    kept.push(f);
                }
            }
            *found = kept;
        }
    }
    // Every piece of every level, by (level, piece).
    let all: Vec<(usize, usize)> = proved_levels.iter().enumerate().flat_map(|(li, (_, proved))| (0..proved.len()).map(move |pi| (li, pi))).collect();
    let piece_of = |k: usize| all.get(k).and_then(|&(li, pi)| proved_levels.get(li).and_then(|(_, proved)| proved.get(pi)));
    // A contact boundary (George, 2026-12-06): a contour's ends where the tool only rolls
    // over an edge (a sharp top rim) cut nothing; a contour that only rolls is left out.
    let trimmed: Vec<Vec<[f64; 3]>> = if let Some(r) = Roll::of(stack, s.tolerance) {
        solidcraft_cam_par::try_map(all.len(), |k| {
            let stop = Stop::quiet(flag);
            let Some(piece) = piece_of(k) else { return Ok(Vec::new()) };
            let mut piece = piece.clone();
            let closed = piece.len() > 2 && piece.first() == piece.last();
            if closed {
                // A closed contour keeps its rolls (they link its faces) unless it only rolls.
                let mut all = true;
                for i in 0..piece.len() {
                    all = all && r.rolls_on(part, stack, &piece, i, stop)?;
                }
                return Ok(if all { Vec::new() } else { piece });
            }
            r.without_rolling_ends(part, stack, &mut piece, stop)?;
            Ok(piece)
        })?
    } else {
        (0..all.len()).map(|k| piece_of(k).cloned().unwrap_or_default()).collect()
    };
    // One level alone between two that cut, or two in a row, is a step left two or three times as high,
    // wall or edge (Verify Vera on SurfCAM row 39, 2026-12-25): what was trimmed comes back there. An edge the tool rolls
    // over for more levels, or a top rim, has none above it and stays trimmed. With a small
    // slope typed the next level could be anywhere: past what a wall of 30 degrees gives, it is as
    // likely another wall's beside the rim.
    let next_level = (dz / s.slope.max(LEAST_WALL).det_tan()) + 2.0 * s.tolerance;
    let passes = ByLevel::of(proved_levels.len(), all.iter().map(|a| a.0).zip(&trimmed));
    let back: Vec<Vec<Vec<[f64; 3]>>> = solidcraft_cam_par::try_map(all.len(), |k| {
        Stop::quiet(flag).check()?;
        let (Some(whole), Some(kept), Some(&(li, _))) = (piece_of(k), trimmed.get(k), all.get(k)) else { return Ok(Vec::new()) };
        if kept.len() == whole.len() {
            return Ok(vec![kept.clone()]);
        }
        let between = |q: [f64; 3]| passes.missing(li, q, next_level).is_some();
        Ok(put_back(whole, kept, 0.25 * next_level, &between))
    })?;
    let (all, trimmed): (Vec<(usize, usize)>, Vec<Vec<[f64; 3]>>) =
        all.into_iter().zip(back).flat_map(|(at, runs)| runs.into_iter().map(move |p| (at, p))).unzip();
    // Holder or shank held a piece off the wall: named once per piece, read before the pieces are
    // turned for the cut direction (while the part is on their right) and before those off the
    // picked faces go, as one held off a picked wall the whole way does.
    let held = solidcraft_cam_par::try_map(trimmed.len(), |k| match trimmed.get(k) {
        Some(piece) if piece.len() >= 2 => held_off(part, &flutes, piece, s, Stop::quiet(flag)),
        _ => Ok(None),
    })?;
    for (found, &(li, _)) in held.into_iter().zip(&all) {
        if let Some((level, _)) = proved_levels.get_mut(li) {
            level.extend(found);
        }
    }
    // Only where the tool touches a face picked, if some were.
    let trimmed = crate::picked::only_picked(part, stack, trimmed, s.tolerance, stop)?;
    let (all, trimmed): (Vec<(usize, usize)>, Vec<Vec<[f64; 3]>>) =
        all.into_iter().zip(trimmed).flat_map(|(at, runs)| runs.into_iter().map(move |p| (at, p))).unzip();
    // Of what is left to cut: a place on a face not picked is not theirs to name either.
    let cut = |q: [f64; 3]| {
        let at = [q[0], q[1]];
        Ok(sp.steep_at(at) && inside(at) && crate::picked::on_picked(part, stack, q, s.tolerance, Stop::quiet(flag))?)
    };
    out.findings.extend(left_out(&outlines, &all, &trimmed, next_level, reach + s.tolerance, &cut, flag)?);
    let mut groups: Vec<Vec<Vec<[f64; 3]>>> = Vec::new();
    let mut kept = trimmed.into_iter().zip(all.iter().map(|&(li, _)| li)).peekable();
    for (li, (found, _)) in proved_levels.into_iter().enumerate() {
        out.findings.extend(found);
        let mut proved: Vec<Vec<[f64; 3]>> = Vec::new();
        while let Some((piece, _)) = kept.next_if(|(_, l)| *l == li) {
            if piece.len() >= 2 {
                proved.push(piece);
            }
        }
        // Nearest first from where the tool is.
        let towards = match s.direction {
            CutDirection::Climb => true,
            CutDirection::Conventional => false,
            // A spiral goes one way round: it climbs.
            CutDirection::Both => s.spiral || forward,
        };
        forward = !forward;
        let left: Vec<Vec<[f64; 3]>> = proved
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
        groups.push(left);
    }
    clock.lap("roll trim and holder check");
    let groups = if s.spiral && open_too { ramped(part, stack, &wide, region, groups, dz, s, room, resolve, stop)? } else { groups };
    let groups = if s.spiral { spiralled(part, stack, region, groups, dz, s, open_too, room, resolve, stop)? } else { groups };
    clock.lap("spiral");
    let groups = by_feature(groups, (dz / s.slope.det_tan().max(1e-6)).max(FEATURE_APART).max(s.wall_left) + 2.0 * s.tolerance, *at);
    keep_all(part, stack, region, s, link_z, groups, &[2.0 * room, 4.0 * resolve], true, out, at, stop)?;
    clock.lap("link and smooth");
    clock.report();
    Ok(Some(dz))
}

/// How close (mm) two contours of one level or another run at least ([`SteepShallow::wall_left`] says more) for them to count as one
/// feature's: what a roughing leaves on two walls side by side, so finishing one all the way down
/// first never takes the other's leftover from top to bottom.
const FEATURE_APART: f64 = 1.0;

/// The steep contours `groups` (one group a height, top down) one feature after another: each
/// hole, boss or wall all the way down before the next, not every one of them at each height (one
/// 3D Contour over several countersinks jumped between them at every level: 426 lifts and 8,123 in
/// of rapids where one operation each takes 10 lifts; SurfCAM row 236, 2026-12-23). Contours
/// that run within `near` of each other seen from above are one feature's; those are cut top down
/// as before, a closed one alone at its height turned to start where the one above it ended. A
/// feature that starts higher goes first, then the one nearest the tool.
fn by_feature(groups: Vec<Vec<Vec<[f64; 3]>>>, near: f64, from: Option<[f64; 3]>) -> Vec<Vec<Vec<[f64; 3]>>> {
    let levels = groups.len();
    let pieces: Vec<(usize, Vec<[f64; 3]>)> =
        groups.into_iter().enumerate().flat_map(|(k, g)| g.into_iter().filter(|p| !p.is_empty()).map(move |p| (k, p))).collect();
    let mut up: Vec<usize> = (0..pieces.len()).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while let Some(&j) = up.get(i) {
            if j == i {
                break;
            }
            let k = up.get(j).copied().unwrap_or(j);
            if let Some(u) = up.get_mut(i) {
                *u = k;
            }
            i = k;
        }
        i
    }
    // Points along the contours in squares `reach` wide, each square's thinned to what tells.
    let spacing = 0.5 * near;
    let reach = near + spacing;
    let mut squares: std::collections::HashMap<(i64, i64), Vec<([f64; 2], usize)>> = std::collections::HashMap::new();
    for (i, (_, piece)) in pieces.iter().enumerate() {
        for (a, b) in piece.iter().zip(piece.iter().skip(1).chain(piece.last())) {
            let n = ((b[0] - a[0]).det_hypot(b[1] - a[1]) / spacing).ceil().max(1.0) as usize;
            for k in 0..n {
                let t = k as f64 / n as f64;
                let q = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                let at = ((q[0] / reach).floor() as i64, (q[1] / reach).floor() as i64);
                for x in -1..=1 {
                    for y in -1..=1 {
                        for &(p, j) in squares.get(&(at.0.saturating_add(x), at.1.saturating_add(y))).into_iter().flatten() {
                            if (p[0] - q[0]).det_hypot(p[1] - q[1]) <= reach {
                                let (ri, rj) = (root(&mut up, i), root(&mut up, j));
                                if let Some(u) = up.get_mut(ri) {
                                    *u = rj;
                                }
                            }
                        }
                    }
                }
                let here = squares.entry(at).or_default();
                if !here.iter().any(|(p, _)| (p[0] - q[0]).det_hypot(p[1] - q[1]) < 0.1 * near) {
                    here.push((q, i));
                }
            }
        }
    }
    // Each feature's contours by height, the features by the height they start at.
    let mut features: Vec<(usize, Vec<Vec<Vec<[f64; 3]>>>)> = Vec::new();
    let mut which: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for (i, (k, piece)) in pieces.into_iter().enumerate() {
        let r = root(&mut up, i);
        let f = *which.entry(r).or_insert_with(|| {
            features.push((k, vec![Vec::new(); levels]));
            features.len() - 1
        });
        if let Some(g) = features.get_mut(f).and_then(|(_, g)| g.get_mut(k)) {
            g.push(piece);
        }
    }
    let mut out = Vec::with_capacity(levels);
    let mut tool = from;
    while !features.is_empty() {
        let first = features.iter().map(|f| f.0).min().unwrap_or(0);
        let far = |g: &[Vec<Vec<[f64; 3]>>]| -> f64 {
            let Some(t) = tool else { return 0.0 };
            g.iter()
                .find(|l| !l.is_empty())
                .into_iter()
                .flatten()
                .filter_map(|p| p.first())
                .map(|p| (p[0] - t[0]).det_hypot(p[1] - t[1]))
                .fold(f64::INFINITY, f64::min)
        };
        let next = features
            .iter()
            .enumerate()
            .filter(|(_, f)| f.0 == first)
            .map(|(i, f)| (i, far(&f.1)))
            .fold((0, f64::INFINITY), |acc, x| if x.1 < acc.1 { x } else { acc })
            .0;
        let (_, feature) = features.remove(next);
        let mut above: Option<[f64; 3]> = None;
        for mut level in feature.into_iter().filter(|l| !l.is_empty()) {
            if let [one] = level.as_mut_slice()
                && let Some(p) = above
                && let Some(r) = ring(one)
            {
                let mut from_there = turned(r, p);
                from_there.extend(from_there.first().copied());
                *one = from_there;
            }
            above = if let [one] = level.as_slice() { one.last().copied() } else { None };
            tool = level.last().and_then(|p| p.last()).copied().or(tool);
            out.push(level);
        }
    }
    out
}

/// A closed contour's points without the repeated last one, or `None` for an open piece.
fn ring(piece: &[[f64; 3]]) -> Option<&[[f64; 3]]> {
    let (first, last) = (piece.first()?, piece.last()?);
    (piece.len() > 3 && (first[0] - last[0]).hypot(first[1] - last[1]) < 1e-9).then(|| &piece[..piece.len() - 1])
}

/// The points of a closed `ring` by their share of its length from its first point: (share,
/// point), from 0, with the length.
fn shares(ring: &[[f64; 3]]) -> (Vec<f64>, f64) {
    let mut at = vec![0.0];
    let mut total = 0.0;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        total += (b[0] - a[0]).hypot(b[1] - a[1]);
        at.push(total);
    }
    at.pop();
    if total > 0.0 {
        at.iter_mut().for_each(|t| *t /= total);
    }
    (at, total)
}

/// The point a share `t` (0..=1) of the way round the closed `ring` from its first point.
fn along(ring: &[[f64; 3]], at: &[f64], t: f64) -> [f64; 3] {
    let n = ring.len();
    let i = match at.binary_search_by(|v| v.total_cmp(&t)) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
    .min(n - 1);
    let (a, b) = (ring[i], ring[(i + 1) % n]);
    let (t0, t1) = (at[i], if i + 1 < n { at[i + 1] } else { 1.0 });
    let u = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
    [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1]), a[2] + u * (b[2] - a[2])]
}

/// How far, on the average, the points of `a` stand from the nearest point of `b`, seen from above.
fn apart(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return f64::INFINITY;
    }
    a.iter().map(|p| b.iter().map(|q| (q[0] - p[0]).hypot(q[1] - p[1])).fold(f64::INFINITY, f64::min)).sum::<f64>() / a.len() as f64
}

/// One lap from the closed contour `a` down to `b` (turned to start nearest `a`'s start): at
/// every point of either, by its share of the way round, the point that share of the way
/// between them, height and all. Ends on `b`'s start.
fn lap(a: &[[f64; 3]], b: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let (ta, _) = shares(a);
    let (tb, _) = shares(b);
    let mut ts: Vec<f64> = ta.iter().chain(&tb).copied().collect();
    ts.push(1.0);
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() < 1e-12);
    ts.into_iter()
        .map(|t| {
            let (p, q) = (along(a, &ta, t), along(b, &tb, t));
            [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]), p[2] + t * (q[2] - p[2])]
        })
        .collect()
}

/// `ring` turned to start at its point nearest `p`, seen from above.
fn turned(ring: &[[f64; 3]], p: [f64; 3]) -> Vec<[f64; 3]> {
    let k = ring
        .iter()
        .enumerate()
        .map(|(i, q)| (i, (q[0] - p[0]).hypot(q[1] - p[1])))
        .fold((0, f64::INFINITY), |acc, x| if x.1 < acc.1 { x } else { acc })
        .0;
    ring[k..].iter().chain(&ring[..k]).copied().collect()
}

/// The shares of its length an open `line`'s points stand at, from 0 to 1.
fn open_shares(line: &[[f64; 3]]) -> Vec<f64> {
    let mut total = 0.0;
    let mut at = vec![0.0];
    for w in line.windows(2) {
        total += (w[1][0] - w[0][0]).det_hypot(w[1][1] - w[0][1]);
        at.push(total);
    }
    if total > 0.0 {
        at.iter_mut().for_each(|t| *t /= total);
    }
    at
}

/// How many times as long as it is deep a ramp down an open wall is at least: about 14 degrees.
const RAMP_LEAST: f64 = 4.0;

/// The open contours of `groups` (one group a height, top down) ramped down a wall that doesn't
/// close: where one has a single one below it that starts and ends beside it, the pass goes down
/// from the one to the other along its length, kept on the wall. The first of a run is cut flat
/// before and the last after, so nothing deeper than a stepdown is left at either end. A ramp that
/// can't be made or proved leaves the flat passes, and so does a wall too short to go down gently
/// ([`RAMP_LEAST`]). Closed contours stay as they were.
#[allow(clippy::too_many_arguments)]
fn ramped(
    part: &dyn Surface,
    stack: &Stack,
    wide: &Stack,
    region: &[Vec<[f64; 2]>],
    groups: Vec<Vec<Vec<[f64; 3]>>>,
    dz: f64,
    s: &SteepShallow,
    room: f64,
    resolve: f64,
    stop: Stop,
) -> Result<Vec<Vec<Vec<[f64; 3]>>>, SurfaceError> {
    let near = dz / s.slope.det_tan().max(1e-6) + 2.0 * s.tolerance;
    let ends = near + 2.0 * dz;
    let gap = |p: Option<&[f64; 3]>, q: Option<&[f64; 3]>| match (p, q) {
        (Some(p), Some(q)) => (p[0] - q[0]).det_hypot(p[1] - q[1]),
        _ => f64::INFINITY,
    };
    // The last flat pass of a run that ends at the lowest height goes after everything there.
    let mut out: Vec<Vec<Vec<[f64; 3]>>> = vec![Vec::new(); groups.len() + 1];
    let put = |out: &mut Vec<Vec<Vec<[f64; 3]>>>, k: usize, p: Vec<[f64; 3]>| {
        if let Some(g) = out.get_mut(k) {
            g.push(p);
        }
    };
    // The contours the height above ended on, and whether a ramp came down to each.
    let mut going: Vec<(Vec<[f64; 3]>, bool)> = Vec::new();
    for (k, group) in groups.into_iter().enumerate() {
        stop.check()?;
        let (rings, open): (Vec<Vec<[f64; 3]>>, Vec<Vec<[f64; 3]>>) = group.into_iter().partition(|p| ring(p).is_some());
        if let Some(g) = out.get_mut(k) {
            g.extend(rings);
        }
        let below = |a: &[[f64; 3]], b: &[[f64; 3]]| {
            let drop = a.first().zip(b.first()).map_or(f64::INFINITY, |(a, b)| a[2] - b[2]);
            let long = |line: &[[f64; 3]]| line.windows(2).map(|w| gap(w.first(), w.last())).sum::<f64>() >= RAMP_LEAST * drop;
            long(a) && long(b) && gap(a.first(), b.first()) <= ends && gap(a.last(), b.last()) <= ends && apart(a, b) <= near && apart(b, a) <= near
        };
        let reach: Vec<Vec<usize>> =
            going.iter().map(|(a, _)| open.iter().enumerate().filter(|(_, b)| below(a, b)).map(|(j, _)| j).collect()).collect();
        let mut came = vec![false; open.len()];
        for ((a, by_ramp), r) in going.into_iter().zip(&reach) {
            let down = match r[..] {
                [j] if reach.iter().filter(|r| r.contains(&j)).count() == 1 => match open.get(j) {
                    Some(b) => ramp(part, stack, wide, region, &a, b, near, s, room, resolve, stop)?.map(|path| (j, path)),
                    None => None,
                },
                _ => None,
            };
            let Some((j, path)) = down else {
                // The run ends on this contour: flat, after the ramp that came down to it.
                put(&mut out, if by_ramp { k } else { k.saturating_sub(1) }, a);
                continue;
            };
            if !by_ramp {
                put(&mut out, k.saturating_sub(1), a);
            }
            put(&mut out, k, path);
            if let Some(c) = came.get_mut(j) {
                *c = true;
            }
        }
        going = open.into_iter().zip(came).collect();
    }
    let last = out.len().saturating_sub(1);
    for (a, by_ramp) in going {
        put(&mut out, if by_ramp { last } else { last.saturating_sub(1) }, a);
    }
    Ok(out)
}

/// `line` less the points it steps back to and on from again: where the wall was looked for from two
/// places close together the found ones can lie in the other order.
fn onward(line: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::with_capacity(line.len());
    for (i, &p) in line.iter().enumerate() {
        if let [.., u, v] = out[..]
            && let Some(next) = line.get(i + 1)
        {
            let on = |q: &[f64; 3]| (v[0] - u[0]) * (q[0] - v[0]) + (v[1] - u[1]) * (q[1] - v[1]) > 0.0;
            if !on(&p) && on(next) {
                continue;
            }
        }
        out.push(p);
    }
    out
}

/// One pass from the open contour `a` down to `b` below it, going down evenly along its length, each
/// point pushed to the wall at its own height. `None` where the wall isn't found within `near`, or a
/// move of it isn't proved.
#[allow(clippy::too_many_arguments)]
fn ramp(
    part: &dyn Surface,
    stack: &Stack,
    wide: &Stack,
    region: &[Vec<[f64; 2]>],
    a: &[[f64; 3]],
    b: &[[f64; 3]],
    near: f64,
    s: &SteepShallow,
    room: f64,
    resolve: f64,
    stop: Stop,
) -> Result<Option<Vec<[f64; 3]>>, SurfaceError> {
    let (Some(&start), Some(&end)) = (a.first(), b.last()) else { return Ok(None) };
    let (a, b) = (&onward(a)[..], &onward(b)[..]);
    let (ta, tb) = (open_shares(a), open_shares(b));
    let step = 0.1 * s.tolerance;
    let sag = 0.2 * s.tolerance;
    let fits_tol = step * s.slope.det_tan().min(1.0);
    let flag = stop.flag();
    let some = crate::picked::only_some(part);
    // The part is on this side of the way the pass goes.
    let side = if matches!(s.direction, CutDirection::Conventional) { -1.0 } else { 1.0 };
    let mut ts: Vec<f64> = ta.iter().chain(&tb).copied().collect();
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
    let between = |t: f64| {
        let (p, q) = (along(a, &ta, t), along(b, &tb, t));
        [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]), p[2] + t * (q[2] - p[2])]
    };
    // The wall at `p`'s height, looked for square to the way from `u` to `v`.
    let on_wall = |p: [f64; 3], u: [f64; 3], v: [f64; 3]| -> Result<Option<[f64; 3]>, SurfaceError> {
        let (dx, dy) = (v[0] - u[0], v[1] - u[1]);
        let l = dx.det_hypot(dy);
        if !(l > 0.0) {
            return Ok(None);
        }
        let n = [side * dy / l, -side * dx / l];
        let at = push(part, wide, [p[0], p[1]], n, p[2], sag, near, step, fits_tol, Stop::quiet(flag))?;
        let Some(q) = at.map(|q| [q[0], q[1], p[2]]) else { return Ok(None) };
        Ok((!some || crate::picked::on_picked(part, stack, q, s.tolerance, Stop::quiet(flag))?).then_some(q))
    };
    let plain: Vec<[f64; 3]> = ts.iter().map(|&t| between(t)).collect();
    let n = plain.len();
    let on = solidcraft_cam_par::try_map(n, |i| {
        if i == 0 {
            return Ok(Some(start));
        }
        if i + 1 == n {
            return Ok(Some(end));
        }
        match (plain.get(i - 1), plain.get(i), plain.get(i + 1)) {
            (Some(&u), Some(&p), Some(&v)) => on_wall(p, u, v),
            _ => Ok(None),
        }
    })?;
    let Some(on): Option<Vec<[f64; 3]>> = on.into_iter().collect() else { return Ok(None) };
    // Between two of them: halved while the wall bows off the line, then proved.
    let steps = solidcraft_cam_par::try_map(n.saturating_sub(1), |i| {
        let mut steps: Vec<[f64; 3]> = Vec::new();
        let (Some(&u), Some(&v)) = (on.get(i), on.get(i + 1)) else { return Ok(None) };
        let mut work = vec![(u, v, 0u32)];
        while let Some((u, v, depth)) = work.pop() {
            let m = [0.5 * (u[0] + v[0]), 0.5 * (u[1] + v[1]), 0.5 * (u[2] + v[2])];
            if (v[0] - u[0]).det_hypot(v[1] - u[1]) > s.tolerance {
                let Some(q) = on_wall(m, u, v)? else { return Ok(None) };
                if depth < MAX_SPLIT && (q[0] - m[0]).det_hypot(q[1] - m[1]) > sag {
                    work.push((q, v, depth + 1));
                    work.push((u, q, depth + 1));
                    continue;
                }
            }
            let quiet = || Stop::quiet(flag);
            let ok = crate::region::holds(region, [u[0], u[1]], [v[0], v[1]], 1e-9)
                && (part.check_move(stack, u, v, 0.5 * room, quiet())? == MoveCheck::Clear
                    || part.check_move(stack, u, v, resolve, quiet())? == MoveCheck::Clear);
            if !ok {
                return Ok(None);
            }
            steps.push(v);
        }
        Ok(Some(steps))
    })?;
    let Some(steps): Option<Vec<Vec<[f64; 3]>>> = steps.into_iter().collect() else { return Ok(None) };
    Ok(Some(std::iter::once(start).chain(steps.into_iter().flatten()).collect()))
}

/// The steep contours `groups` (one group a height, top down) with the closed ones spiralled
/// (see [`SteepShallow::spiral`]): a closed contour with exactly one closed contour below it
/// within a wall's step (`dz` over the slope's tangent, on the average), and no other contour
/// claiming that one, goes down to it over one lap, if every move of the lap is proved; the
/// run ends with its last contour cut flat once. Each run goes in the group of the height it
/// starts at; open pieces stay as they were.
#[allow(clippy::too_many_arguments)]
fn spiralled(
    part: &dyn Surface,
    stack: &Stack,
    region: &[Vec<[f64; 2]>],
    groups: Vec<Vec<Vec<[f64; 3]>>>,
    dz: f64,
    s: &SteepShallow,
    flat_first: bool,
    room: f64,
    resolve: f64,
    stop: Stop,
) -> Result<Vec<Vec<Vec<[f64; 3]>>>, SurfaceError> {
    let near = dz / s.slope.tan().max(1e-6) + 2.0 * s.tolerance;
    let flag = stop.flag();
    let mut out: Vec<Vec<Vec<[f64; 3]>>> = vec![Vec::new(); groups.len()];
    // The runs going on: (group they started in, their points so far, the contour they are on,
    // turned to where the run reached it).
    let mut going: Vec<(usize, Vec<[f64; 3]>, Vec<[f64; 3]>)> = Vec::new();
    for (k, group) in groups.into_iter().enumerate() {
        stop.check()?;
        let (rings, open): (Vec<Vec<[f64; 3]>>, Vec<Vec<[f64; 3]>>) = group.into_iter().partition(|p| ring(p).is_some());
        if let Some(g) = out.get_mut(k) {
            g.extend(open);
        }
        let rings: Vec<Vec<[f64; 3]>> = rings.iter().filter_map(|p| ring(p).map(<[[f64; 3]]>::to_vec)).collect();
        // Which contour here each run above goes down to: one within reach, claimed by no other.
        let reach: Vec<Vec<usize>> = going.iter().map(|(_, _, a)| (0..rings.len()).filter(|&j| apart(a, &rings[j]) <= near).collect()).collect();
        let claims = |j: usize| reach.iter().filter(|r| r.contains(&j)).count();
        let mut taken = vec![false; rings.len()];
        let mut next: Vec<(usize, Vec<[f64; 3]>, Vec<[f64; 3]>)> = Vec::new();
        for ((start, mut pts, a), r) in going.into_iter().zip(&reach) {
            if let [j] = r[..]
                && claims(j) == 1
                && let (Some(b), Some(&first)) = (rings.get(j), a.first())
            {
                let b = turned(b, first);
                let path = lap(&a, &b);
                // Every move of the lap proved (as the contours' own stretches are).
                let ok = solidcraft_cam_par::try_map(path.len().saturating_sub(1), |i| {
                    let stop = Stop::quiet(flag);
                    let (Some(&pa), Some(&pb)) = (path.get(i), path.get(i + 1)) else { return Ok(false) };
                    Ok(crate::region::holds(region, [pa[0], pa[1]], [pb[0], pb[1]], 1e-9)
                        && (part.check_move(stack, pa, pb, 0.5 * room, stop)? == MoveCheck::Clear
                            || part.check_move(stack, pa, pb, resolve, stop)? == MoveCheck::Clear))
                })?
                .into_iter()
                .all(|ok| ok);
                if ok {
                    if pts.is_empty() {
                        // Once round flat before the first lap down, so its end leaves no more than a
                        // stepdown above it either.
                        if flat_first {
                            pts.extend(a.iter().copied());
                        }
                        pts.extend(path);
                    } else {
                        pts.extend(path.into_iter().skip(1));
                    }
                    taken[j] = true;
                    next.push((start, pts, b));
                    continue;
                }
            }
            // The run ends: its contour cut flat once, round to where it began.
            end_run(&mut out, start, pts, &a);
        }
        for (j, b) in rings.into_iter().enumerate() {
            if !taken[j] {
                next.push((k, Vec::new(), b));
            }
        }
        going = next;
    }
    for (start, pts, a) in going {
        end_run(&mut out, start, pts, &a);
    }
    Ok(out)
}

/// A run of laps ended on the closed contour `a`: once round it flat, then put in its group.
fn end_run(out: &mut [Vec<Vec<[f64; 3]>>], start: usize, mut pts: Vec<[f64; 3]>, a: &[[f64; 3]]) {
    let Some(&first) = a.first() else { return };
    if pts.is_empty() {
        pts.push(first);
    }
    pts.extend(a.iter().skip(1).copied());
    pts.push(first);
    if let Some(g) = out.get_mut(start) {
        g.push(pts);
    }
}

/// Where the flutes alone (widened as the pushed points were) could stand further towards the
/// part than a piece does: the holder or shank held it off. The first such point, with how far.
fn held_off(part: &dyn Surface, flutes: &Stack, piece: &[[f64; 3]], s: &SteepShallow, stop: Stop) -> Result<Option<Finding>, SurfaceError> {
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
        let mut meets = false;
        while d < 64.0 {
            let q = [a[0] + d * n[0], a[1] + d * n[1]];
            if part.fits(flutes, q[0], q[1], a[2], s.tolerance, stop)? != Fit::Proved {
                meets = true;
                break;
            }
            held = d;
            d *= 2.0;
        }
        // Finishing only some places, only what keeps the flutes off one of them is theirs to name.
        let named = held > 0.0
            && (!crate::picked::only_some(part) || {
                let mut out = d;
                while meets && out - held > s.tolerance {
                    let mid = 0.5 * (held + out);
                    if part.fits(flutes, a[0] + mid * n[0], a[1] + mid * n[1], a[2], s.tolerance, stop)? == Fit::Proved {
                        held = mid
                    } else {
                        out = mid
                    }
                }
                meets && crate::picked::on_picked(part, flutes, [a[0] + held * n[0], a[1] + held * n[1], a[2]], s.tolerance, stop)?
            });
        if named {
            return Ok(Some(Finding { at: a, kind: FindingKind::HolderLimited { lift: held } }));
        }
    }
    Ok(None)
}

/// The move `m` from `from`, seen from above, as points no farther than `tolerance` off it: a
/// smoothed contour's arcs run well off the line between their ends.
fn seen_from_above(from: [f64; 3], m: &Move, tolerance: f64) -> Vec<[f64; 2]> {
    let mut out = vec![[from[0], from[1]]];
    if let MoveKind::Arc { center, normal, ccw } = m.kind {
        let (u, v) = ([from[0] - center[0], from[1] - center[1]], [m.to[0] - center[0], m.to[1] - center[1]]);
        let r = u[0].det_hypot(u[1]);
        let turn = (u[0] * v[1] - u[1] * v[0]).det_atan2(u[0] * v[0] + u[1] * v[1]);
        let turn = match (ccw == (normal[2] >= 0.0), turn) {
            (true, t) if t <= 0.0 => t + std::f64::consts::TAU,
            (false, t) if t >= 0.0 => t - std::f64::consts::TAU,
            (_, t) => t,
        };
        // A chord over `step` stands `r (1 - cos(step / 2))` off its arc.
        let step = 2.0 * (1.0 - (tolerance / r).min(0.5)).det_acos();
        let n = (turn.abs() / step).ceil().clamp(1.0, 1000.0) as usize;
        for k in 1..n {
            let (sn, cs) = (turn * k as f64 / n as f64).det_sin_cos();
            out.push([center[0] + u[0] * cs - u[1] * sn, center[1] + u[0] * sn + u[1] * cs]);
        }
    }
    out.push([m.to[0], m.to[1]]);
    out
}

/// The note where the shallow passes were to follow the steep edges and there are none.
pub const NO_EDGE_NOTE: &str = "There is no steep edge here to follow, so the shallow passes are straight rows";

#[allow(clippy::too_many_arguments)]
fn shallow_passes(
    part: &dyn Surface,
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
    // Where the tip rests, looked for from the height the split found beside it: the same answer.
    let resting = |p: [f64; 2], tolerance: f64, stop: Stop| -> Result<Option<f64>, SurfaceError> {
        let d = match sp.heights.about(p) {
            Some(near) => part.drop_near(stack, p[0], p[1], near, tolerance, stop)?,
            None => part.drop(stack, p[0], p[1], tolerance, stop)?,
        };
        Ok(d.z)
    };
    let steepness = |p: [f64; 2], stop: Stop| -> Result<f64, SurfaceError> {
        let h = EDGE_STEP;
        let dtol = 0.05 * s.tolerance;
        let z = |x: f64, y: f64| -> Result<f64, SurfaceError> { Ok(resting([x, y], dtol, stop)?.map_or(s.floor, |z| z.max(s.floor))) };
        let gx = (z(p[0] + h, p[1])? - z(p[0] - h, p[1])?) / (2.0 * h);
        let gy = (z(p[0], p[1] + h)? - z(p[0], p[1] - h)?) / (2.0 * h);
        Ok(gx.hypot(gy) / tan)
    };
    let mut clock = crate::stage_times::Clock::new("shallow passes");
    clock.lap("other");
    // The steep contours cut so far, to tell how far apart they are beside the shallow side.
    let widest = BARE * s.stepover.max(s.stepdown);
    let far = 2.0 * widest;
    let mut contours = band::SegIndex::new(sp.origin, [sp.origin[0] + sp.n as f64 * sp.cell, sp.origin[1] + sp.m as f64 * sp.cell], far);
    let mut heights: Vec<f64> = Vec::new();
    for w in out.moves.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        if w[1].kind != MoveKind::Rapid
            && w[1].role != MoveRole::Link
            && !matches!(w[1].kind, MoveKind::Section { .. })
            && (b[2] - a[2]).abs() <= s.tolerance
        {
            contours.add(&seen_from_above(a, &w[1], s.tolerance), heights.len() as u32);
            heights.push(b[2]);
        }
    }
    let bare = |on: [f64; 2], up: [f64; 2], stop: Stop| -> Result<Vec<f64>, SurfaceError> {
        let span = 0.125 * s.stepover;
        // Up the steep side from the loop: how far over the part each contour crossed is.
        let mut found: Vec<f64> = Vec::new();
        let (mut before, mut over) = (None, 0.0);
        // (seen from above, over the part) at each place, and where the last pass was.
        let mut way: Vec<(f64, f64)> = Vec::new();
        let mut last = 0.0;
        for k in 0..=(2.0 * far / span) as usize {
            let off = k as f64 * span;
            let p = [on[0] + off * up[0], on[1] + off * up[1]];
            let Some(z) = resting(p, 0.1 * s.tolerance, stop)? else { break };
            // Not up a wall, nor out of the heights cut.
            if z <= s.floor || z > s.top || before.is_some_and(|b: f64| (z - b).abs() > 4.0 * span) {
                break;
            }
            over += before.map_or(0.0, |b| span.det_hypot(z - b));
            way.push((off, over));
            // A contour between the last place and this one.
            let crossed = before.is_some_and(|b| {
                contours.around(p, span).any(|(a, c, k)| {
                    let h = heights.get(k as usize).copied().unwrap_or(f64::NAN);
                    h > b.min(z) - s.tolerance && h <= b.max(z) + s.tolerance && band::to_segment(p, a, c) <= 1.5 * span
                })
            });
            if crossed && over - last > 0.5 * span {
                if over - last > widest {
                    let middle = 0.5 * (last + over);
                    if let Some(&(off, _)) = way.iter().find(|w| w.1 >= middle) {
                        found.push(off);
                    }
                }
                last = over;
                if over > far {
                    break;
                }
            }
            before = Some(z);
        }
        Ok(found)
    };
    // The loops go straight past where the ball would only dip in over a sharp outside edge.
    let corner = Roll::of(stack, s.tolerance);
    let undipped = |run: Vec<[f64; 2]>, stop: Stop| -> Result<Vec<[f64; 2]>, SurfaceError> {
        let Some(roll) = corner else { return Ok(run) };
        let rolls = |p: [f64; 2], stop: Stop| -> Result<bool, SurfaceError> {
            match resting(p, s.tolerance, stop)? {
                Some(z) => roll.rolls(part, stack, [p[0], p[1], z], stop),
                None => Ok(false),
            }
        };
        let inside = |a: [f64; 2], b: [f64; 2]| within(region, [a[0], a[1], 0.0], [b[0], b[1], 0.0]);
        without_dips(run, 2.0 * (roll.corner + roll.flat), s.tolerance, DIP_SHIFT * s.stepover, &rolls, &inside, stop)
    };
    let edge = match &s.edge_band {
        Some(e) if e.width > 0.0 => {
            match band::plan(
                region,
                sp,
                e,
                s.stepover,
                s.tolerance,
                climb,
                s.direction == CutDirection::Both,
                Some(&steepness),
                Some(&bare),
                Some(&undipped),
                stop,
            )? {
                band::Planned::Band(b) => Some(b),
                band::Planned::TooCoarse => {
                    // Never silent: no band was made, so the passes are all parallel.
                    if let Some(k) = sp.shallow.iter().position(|&b| b) {
                        let c = [sp.origin[0] + ((k / sp.m) as f64 + 0.5) * sp.cell, sp.origin[1] + ((k % sp.m) as f64 + 0.5) * sp.cell];
                        out.findings.push(Finding { at: [c[0], c[1], s.floor], kind: FindingKind::Other });
                    }
                    None
                }
            }
        }
        _ => None,
    };
    clock.lap("Blend band plan");
    let along = back([1.0, 0.0]);
    // A shallow pass that runs onto a wall climbs it: a vertical wall has no width seen from
    // above, so the overlap into the steep part takes in the whole climb (George's picture,
    // 2026-12-06: short blue passes hanging on the boss's side, each a staircase of tiny steps).
    // The steep contours cut walls, so a pass's steep ends are left off.
    // George (2026-12-06): judge each pass by where the tool touches, like a contact-point
    // boundary: for a ball the tip path's slope is the slope where it touches, so a pass is left
    // off where that is past the steep slope by more than the overlap angle.
    let cut_tan = (s.slope + CONTACT_OVERLAP).min(89f64.to_radians()).tan();
    let trim_span = (0.25 * s.stepover).min(0.5 * sp.cell).max(s.tolerance);
    let roll = Roll::of(stack, s.tolerance);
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
                let inn = sp.shallow_at(q) && edge.as_ref().is_none_or(|b| b.parallel_at(region, sp, q, along, s.stepover));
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
    if s.edge_band.as_ref().is_some_and(|e| e.width.is_infinite())
        && edge.as_ref().is_some_and(|b| b.runs.is_empty())
        && let Some(&(a, _)) = lines.first()
    {
        out.findings.push(Finding { at: [a[0], a[1], s.floor], kind: FindingKind::note(NO_EDGE_NOTE, &[]) });
    }
    clock.lap("parallel lines laid out");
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
                Ok(Some((touching_pieces(part, stack, all, roll, cut_tan, trim_span, 0.5 * s.stepover, stop)?, held)))
            },
            &mut |started| stop.report(0.6 + 0.1 * started as f64 / total),
        )?;
        let from = out.moves.len();
        let mut runs = Vec::new();
        for (pieces, held) in followed.into_iter().flatten() {
            let mut held = held;
            for f in pieces {
                runs.extend(runs_of(&f, held.take(), s.floor, s.top + s.tolerance, out));
            }
        }
        clock.lap("Blend passes followed over the part");
        let runs = crate::picked::only_picked(part, stack, runs, s.tolerance, stop)?.into_iter().flatten().collect();
        let areas = by_area(runs, s, *at);
        keep_all(part, stack, region, s, link_z, areas, &[s.tolerance], false, out, at, stop)?;
        clock.lap("link and smooth");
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
            Ok(Some((touching_pieces(part, stack, f, roll, cut_tan, trim_span, 0.5 * s.stepover, stop)?, held)))
        },
        &mut |started| stop.report(0.7 + 0.2 * started as f64 / total),
    )?;
    let from = out.moves.len();
    // What the passes cover, seen from above, after their steep ends were left off.
    let mut kept: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut above: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut runs = Vec::new();
    for (pieces, held) in followed.into_iter().flatten() {
        let mut held = held;
        for f in pieces {
            // Covered only where the pass is cut: above the floor and no higher than the top (Verify
            // Vera, 2026-12-21: the same rule as the runs).
            kept.push(f.points.iter().filter(|p| p[2] > s.floor && p[2] <= s.top + s.tolerance).map(|p| [p[0], p[1]]).collect());
            // Where it rides over the part above the top it is left uncut on purpose: no gap there.
            above.push(f.points.iter().filter(|p| p[2] > s.top + s.tolerance).map(|p| [p[0], p[1]]).collect());
            runs.extend(runs_of(&f, held.take(), s.floor, s.top + s.tolerance, out));
        }
    }
    clock.lap("parallel passes followed over the part");
    let runs = crate::picked::only_picked(part, stack, runs, s.tolerance, stop)?.into_iter().flatten().collect();
    let areas = by_area(runs, s, *at);
    keep_all(part, stack, region, s, link_z, areas, &[s.tolerance], false, out, at, stop)?;
    clock.lap("link and smooth");
    named(out, from, "Parallel passes");
    // The safety net: every shallow cell's middle within half a stepover of a pass (a run or a
    // kept line), away from the boundary; a miss is named, never silent.
    if let Some(b) = &edge {
        let mut all = band::SegIndex::new(sp.origin, [sp.origin[0] + sp.n as f64 * sp.cell, sp.origin[1] + sp.m as f64 * sp.cell], s.stepover);
        for run in &b.runs {
            all.add(run, 0);
        }
        for path in kept.iter().chain(&above) {
            if path.len() >= 2 {
                all.add(path, 0);
            }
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
                let d = part.drop(stack, c[0], c[1], s.tolerance, stop)?;
                let tip = [c[0], c[1], d.z.map_or(s.floor, |z| z.max(s.floor))];
                // Above the top and down at the bottom the passes stop on purpose (the person's
                // heights): not a gap.
                if tip[2] > s.top + s.tolerance || d.z.is_none_or(|z| z <= s.floor) {
                    continue;
                }
                // Where the tool only rolls over a sharp outside edge it cuts nothing, so the
                // passes leave it on purpose: not a gap.
                let rolls = match roll {
                    Some(r) if d.z.is_some() => {
                        r.rolls(part, stack, tip, stop)?
                            || r.cut_from_beside(part, stack, tip, &|p, less| all.near(p, reach - less, &|_| false).is_finite(), stop)?
                    }
                    _ => false,
                };
                if rolls {
                    continue;
                }
                missed.push(c);
                out.findings.push(Finding { at: tip, kind: FindingKind::LeftUncut { why: GAP_LEFT.to_string(), lengths: Vec::new() } });
            }
        }
    }
    clock.lap("coverage check");
    clock.report();
    Ok(())
}

/// The step (mm) of the differences that read the part's slope where the band's edge is placed:
/// with drops within a twentieth of the tolerance, the slope reads within `tol / (20 h)`.
const EDGE_STEP: f64 = 0.05;

/// How far apart (in stepovers) over the part two passes beside the steep edge may be before another
/// goes between them: contours a stepdown apart are on a slope of 45 degrees, asked for as they are.
const BARE: f64 = 1.45;

/// Most gaps the band's coverage check names (each at least two stepovers from the others).
const MAX_GAP_FINDINGS: usize = 50;

/// Said where no pass runs within half a stepover of a shallow spot.
pub const GAP_LEFT: &str = "The passes are too far apart here, so stock stays between them. A smaller stepover may take it off";

/// A pass within 45 degrees of an edge runs along it (the cosine of its angle to straight across).
const ALONG_EDGE: f64 = 0.707;

/// Names the moves from `from` on, when there are any, with a section marker (for the post's
/// comments, the setup sheet and the pictures), standing where the tool was.
fn named(out: &mut Planned, from: usize, name: &str) {
    if out.moves.len() <= from {
        return;
    }
    let to = if from > 0 { out.moves[from - 1].to } else { out.moves[from].to };
    out.moves.insert(
        from,
        Move { kind: MoveKind::Section { name: name.to_owned(), finishing: true }, to, axis: AXIS, feed: 0.0, role: Default::default() },
    );
}

/// A loop seen from above, without the dips it makes round an outside corner where two fillets
/// meet in a sharp edge: the loop comes round the corner, dips in towards it and out again, and in
/// the dip the ball only rolls over that edge (George, 2026-12-23: "shouldnt the path follow
/// around"). A dip no wider than the tool is spanned by the straight line that touches the loop on
/// both sides of it, eased into and out of, so the pass bends one way all the way round. A
/// place where the ball still cuts is never moved by more than `shift`, a small share of a stepover:
/// anything farther off the new way is a place the ball `rolls` at. A way that `inside` says leaves
/// the boundary keeps its dip.
fn without_dips(
    mut run: Vec<[f64; 2]>,
    tool: f64,
    tolerance: f64,
    shift: f64,
    rolls: &dyn Fn([f64; 2], Stop) -> Result<bool, SurfaceError>,
    inside: &dyn Fn([f64; 2], [f64; 2]) -> bool,
    stop: Stop,
) -> Result<Vec<[f64; 2]>, SurfaceError> {
    let closed = run.len() > 3 && run.first() == run.last();
    // A closed loop is gone through twice, the second time from its other side: a dip where it
    // starts is then in its middle.
    for _ in 0..if closed { 2 } else { 1 } {
        let mut asked: Vec<Option<bool>> = vec![None; run.len()];
        let mut one = |k: usize| -> Result<bool, SurfaceError> {
            let (Some(seen), Some(&p)) = (asked.get_mut(k), run.get(k)) else { return Ok(false) };
            if let Some(known) = *seen {
                return Ok(known);
            }
            let found = rolls(p, stop)?;
            *seen = Some(found);
            Ok(found)
        };
        // One place read as cutting between two that roll is the face's very edge, where the touch
        // is on either side of it.
        let mut rolling = |k: usize| -> Result<bool, SurfaceError> { Ok(one(k)? || (k > 0 && one(k - 1)? && one(k + 1)?)) };
        // How far the loop has turned up to each point, whichever way.
        let mut turned = vec![0.0; run.len()];
        for k in 1..run.len() {
            let bend = match run.get(k - 1..k + 2) {
                Some(&[a, b, c]) => {
                    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
                    (u[0] * v[1] - u[1] * v[0]).det_atan2(u[0] * v[0] + u[1] * v[1]).abs()
                }
                _ => 0.0,
            };
            turned[k] = turned[k - 1] + bend;
        }
        let mut out: Vec<[f64; 2]> = Vec::with_capacity(run.len());
        // Where in `run` each point of `out` is; `None` on a bend or a line made here.
        let mut from: Vec<Option<usize>> = Vec::with_capacity(run.len());
        let mut i = 0;
        while let Some(&p) = run.get(i) {
            stop.check()?;
            out.push(p);
            from.push(Some(i));
            i += 1;
            let Some(j) = dip_end(&run, &turned, i - 1, tool, [tolerance, shift], &mut rolling)? else { continue };
            let q = run[j];
            if !inside(p, q) {
                continue;
            }
            let to = |a: [f64; 2], b: [f64; 2]| [b[0] - a[0], b[1] - a[1]];
            let far = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]).det_hypot(b[1] - a[1]);
            let line = to(p, q);
            let at = |t: f64| [p[0] + t * line[0], p[1] + t * line[1]];
            // Into the line: from a place back along the loop, nearer until nothing is left by it.
            let mut ease = 0.4 * far(p, q);
            for _ in 0..EASE_TRIES {
                let mut back = out.len() - 1;
                while back > 1 && far(out[back], p) < ease {
                    back -= 1;
                }
                if let Some(k) = back.checked_sub(1)
                    && let Some(bend) = eased(out[back], to(out[k], out[back]), at(0.4), line, tolerance)
                    && from[back..].iter().all(Option::is_some)
                    && leaves_nothing(out[back], &bend, from[back..].iter().flatten().map(|&k| (k, run[k])), shift, &mut rolling)?
                    && holds(out[back], &bend, inside)
                {
                    out.truncate(back + 1);
                    from.truncate(back + 1);
                    from.extend(bend.iter().map(|_| None));
                    out.extend(bend);
                    break;
                }
                ease *= 0.5;
            }
            // And off it the same way.
            i = j;
            let mut ease = 0.4 * far(p, q);
            for _ in 0..EASE_TRIES {
                let mut on = j;
                while on + 2 < run.len() && far(run[on], q) < ease {
                    on += 1;
                }
                if let Some(&n) = run.get(on + 1)
                    && let Some(bend) = eased(at(0.6), line, run[on], to(run[on], n), tolerance)
                    && leaves_nothing(at(0.6), &bend, (j..=on).map(|k| (k, run[k])), shift, &mut rolling)?
                    && holds(at(0.6), &bend, inside)
                {
                    out.push(at(0.6));
                    out.extend(bend);
                    from.resize(out.len(), None);
                    i = on + 1;
                    break;
                }
                ease *= 0.5;
            }
        }
        run = out;
        if closed {
            run.pop();
            let half = run.len() / 2;
            run.rotate_left(half);
            run.extend(run.first().copied());
        }
    }
    Ok(run)
}

/// The most (in stepovers) [`without_dips`] moves a place where the ball still cuts: were the loop
/// beside it not moved too, the ridge between the two would stand 1.3 times as high.
const DIP_SHIFT: f64 = 0.15;

/// How many times the bend beside a spanned dip is tried, each half as long as the last.
const EASE_TRIES: usize = 4;

/// Whether the way from `start` along `bend` leaves nothing standing that the loop's own `places`
/// cut: each lies within `shift` of it or is one the ball rolls at.
fn leaves_nothing(
    start: [f64; 2],
    bend: &[[f64; 2]],
    places: impl Iterator<Item = (usize, [f64; 2])>,
    shift: f64,
    rolling: &mut dyn FnMut(usize) -> Result<bool, SurfaceError>,
) -> Result<bool, SurfaceError> {
    for (k, p) in places {
        let ends = std::iter::once(&start).chain(bend).zip(bend);
        if ends.map(|(&a, &b)| band::to_segment(p, a, b)).fold(f64::INFINITY, f64::min) > shift && !rolling(k)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether the way from `start` along `bend` is all `inside`.
fn holds(start: [f64; 2], bend: &[[f64; 2]], inside: &dyn Fn([f64; 2], [f64; 2]) -> bool) -> bool {
    std::iter::once(&start).chain(bend).zip(bend).all(|(&a, &b)| inside(a, b))
}

/// The points after `a` of a smooth bend from `a`, going along `u`, to `b`, going along `v`: a
/// parabola that touches both lines, its points close enough for `tolerance`. `None` where it would
/// not run on from the one to the other.
fn eased(a: [f64; 2], u: [f64; 2], b: [f64; 2], v: [f64; 2], tolerance: f64) -> Option<Vec<[f64; 2]>> {
    let cross = u[0] * v[1] - u[1] * v[0];
    let ab = [b[0] - a[0], b[1] - a[1]];
    // Where the two lines meet: `a + s u`, `b - t v`.
    let (s, t) = ((ab[0] * v[1] - ab[1] * v[0]) / cross, (u[0] * ab[1] - u[1] * ab[0]) / cross);
    let reach = ab[0].det_hypot(ab[1]);
    if !(s > 0.0 && t > 0.0 && s * u[0].det_hypot(u[1]) <= reach && t * v[0].det_hypot(v[1]) <= reach) {
        return None;
    }
    let c = [a[0] + s * u[0], a[1] + s * u[1]];
    // A chord of a parabola cut in n lies this over n squared off it; a quarter of the tolerance.
    let off = 0.25 * (a[0] - 2.0 * c[0] + b[0]).det_hypot(a[1] - 2.0 * c[1] + b[1]);
    let steps = (off / (0.25 * tolerance)).sqrt().ceil().clamp(4.0, 256.0) as usize;
    let on = |k: usize| {
        let t = k as f64 / steps as f64;
        let (x, y, z) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
        [x * a[0] + y * c[0] + z * b[0], x * a[1] + y * c[1] + z * b[1]]
    };
    Some((1..=steps).map(on).collect())
}

/// The dip that starts at point `i` of a loop: the last point no farther than `tool` from it such
/// that the whole loop between, and the loop just outside both, lies on one side of the straight
/// line between them, and the ball is `rolling` everywhere between that is farther than `shift`
/// off that line. `turned`: how far the loop has turned up to each point. `None` where the loop
/// bends one way, or dips in by no more than `tolerance`.
fn dip_end(
    run: &[[f64; 2]],
    turned: &[f64],
    i: usize,
    tool: f64,
    [tolerance, shift]: [f64; 2],
    rolling: &mut dyn FnMut(usize) -> Result<bool, SurfaceError>,
) -> Result<Option<usize>, SurfaceError> {
    let (Some(&p), Some(&before)) = (run.get(i), i.checked_sub(1).and_then(|k| run.get(k))) else { return Ok(None) };
    let side = |to: [f64; 2], q: [f64; 2]| (to[0] - p[0]) * (q[1] - p[1]) - (to[1] - p[1]) * (q[0] - p[0]);
    let (mut way, mut best) = (0.0, None);
    for j in i + 1..run.len().saturating_sub(1) {
        let (q, last) = (run[j], run[j - 1]);
        way += (q[0] - last[0]).det_hypot(q[1] - last[1]);
        // The loop's length, so a loop that comes back past its start is not looked at whole.
        if way > 2.0 * tool {
            break;
        }
        let d = (q[0] - p[0]).det_hypot(q[1] - p[1]);
        // A stretch that has turned this little is nowhere farther than the tolerance off the line
        // between its ends: a straight run is passed over here.
        if d > tool || d <= tolerance || 0.5 * way * (turned[j - 1] - turned[i]) <= tolerance {
            continue;
        }
        let (a, b) = (side(q, before), side(q, run[j + 1]));
        if a * b < 0.0 {
            continue;
        }
        let sign = if a + b < 0.0 { -1.0 } else { 1.0 };
        let off = |k: usize| sign * side(q, run[k]) / d;
        // From the end: the last one tells a loop that bends one way at once.
        if (i + 1..j).rev().any(|k| off(k) < -1e-9) {
            continue;
        }
        let mut dips = false;
        let mut all = true;
        for k in (i + 1..j).filter(|&k| off(k) > tolerance) {
            dips = true;
            if off(k) > shift && !rolling(k)? {
                all = false;
                break;
            }
        }
        if dips && all {
            best = Some(j);
        }
    }
    Ok(best)
}

/// The tool's end, for telling a touch on a face from a roll over an edge: the flutes' corner
/// radius and flat (`None` for a flat end, which does not roll).
#[derive(Clone, Copy)]
pub(crate) struct Roll {
    corner: f64,
    flat: f64,
    tolerance: f64,
    touch_tol: f64,
    cos: f64,
}

/// What a tool let down comes to rest on: an edge it rolls over or a face, how far over the tip
/// asked for, and how far under it a contour two tolerances off that wall would be let down.
struct Meets {
    edge: bool,
    over: f64,
    explained: f64,
}

impl Roll {
    pub(crate) fn of(stack: &Stack, tolerance: f64) -> Option<Roll> {
        let p = stack.pieces.iter().find(|p| p.part == Part::Flutes)?;
        if !(p.corner > 0.0 && p.corner.is_finite()) {
            return None;
        }
        // The touch is read with the drop settled to `touch_tol`: within that of the height the
        // touch may stand up to sqrt(2 corner touch_tol) along a face, which turns the tool's
        // normal by about sqrt(2 touch_tol / corner). On a face the two normals agree to that;
        // an edge the tool rolls over turns them apart by up to 90°.
        let touch_tol = tolerance / 16.0;
        let angle = ROLL_ANGLE + 2.0 * (2.0 * touch_tol / p.corner).sqrt();
        Some(Roll { corner: p.corner, flat: p.flat, tolerance, touch_tol, cos: angle.cos() })
    }

    /// Whether the tool with its tip at `tip` touches the part only on an edge it rolls over: the
    /// face's normal where it touches is not the tool's own there. Unsure answers say no (the
    /// point is kept).
    pub(crate) fn rolls(&self, part: &dyn Surface, stack: &Stack, tip: [f64; 3], stop: Stop) -> Result<bool, SurfaceError> {
        // The tool lowered at the point: where it comes to rest, and on what. A tip below where
        // the tool rests touches with the tool's side (a contour on a wall): not a roll.
        let t = part.drop_touching(stack, tip[0], tip[1], self.touch_tol, stop)?;
        Ok(self.meets(tip, &t).is_some_and(|m| m.edge && m.over <= 2.0 * self.tolerance))
    }

    /// Whether a pass over `tip`, where the tool rolls over an edge, runs along that edge no further
    /// than `beside` from a face: moved over by that much, either way (across a slot the face can be
    /// on the far side), it cuts the face. Left out, the last pass on the face stands further than
    /// that from the edge, and a ridge stays along it. A face the tool falls to, as past the foot of
    /// the wall under the edge, is none of that edge's: the passes on it reach the wall themselves.
    /// Nor is the edge itself a face, touched there with the tool over it by less than tells the two
    /// apart: the pass over the face is then as near the edge as this one is to it.
    fn finishes_edge(
        &self,
        part: &dyn Surface,
        stack: &Stack,
        tip: [f64; 3],
        along: [[f64; 3]; 2],
        beside: f64,
        stop: Stop,
    ) -> Result<bool, SurfaceError> {
        let Some(q) = part.drop_touching(stack, tip[0], tip[1], self.touch_tol, stop)?.at else { return Ok(false) };
        let Some(e) = self.edge_run(part, stack, tip, q, stop)? else { return Ok(false) };
        let run = [along[1][0] - along[0][0], along[1][1] - along[0][1]];
        // Across the edge rather than along it: the passes beside it reach the edge themselves.
        if (e[0] * run[0] + e[1] * run[1]).abs() <= ALONG_EDGE * run[0].det_hypot(run[1]) {
            return Ok(false);
        }
        // Over by the touch's own slack more, or a pass a hair within reach of the face would go too.
        let slack = self.slack();
        for way in [beside, -beside, beside + slack, -beside - slack] {
            let at = [tip[0] - way * e[1], tip[1] + way * e[0]];
            let t = part.drop_touching(stack, at[0], at[1], self.touch_tol, stop)?;
            // The face stands no lower than the pass is moved over; or, by the foot of a low step, the tool
            // all but stands on the lower one already.
            let near = |p: [f64; 3], z: f64| if way.abs() > beside { (p[2] - q[2]).abs() <= way.abs() } else { tip[2] - z <= beside };
            if let Some(z) = t.drop.z
                && t.at.is_some_and(|p| near(p, z) && (p[0] - q[0]).det_hypot(p[1] - q[1]) > slack)
                && self.meets([at[0], at[1], z], &t).is_some_and(|m| !m.edge)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether what the tool touches from `tip` is cut from a place beside it: the tool stands just past
    /// a sharp edge, by too little to read as a roll over it, or on a tight outside bend. There the touch
    /// moves less than the tool does, and the ridge goes by the touches. `near`: whether a pass runs by a
    /// place within the reach less so much.
    fn cut_from_beside(
        &self,
        part: &dyn Surface,
        stack: &Stack,
        tip: [f64; 3],
        near: &dyn Fn([f64; 2], f64) -> bool,
        stop: Stop,
    ) -> Result<bool, SurfaceError> {
        let Some(q) = part.drop_touching(stack, tip[0], tip[1], self.touch_tol, stop)?.at else { return Ok(false) };
        let Some(e) = self.edge_run(part, stack, tip, q, stop)? else { return Ok(false) };
        // As far as the tool can stand past an edge that still reads as a face.
        let over = self.corner * (1.0 - self.cos * self.cos).max(0.0).sqrt();
        for way in [over, -over] {
            let at = [tip[0] - way * e[1], tip[1] + way * e[0]];
            let Some(p) = part.drop_touching(stack, at[0], at[1], self.touch_tol, stop)?.at else { continue };
            let moved = (p[0] - q[0]).det_hypot(p[1] - q[1]);
            if near(at, (moved - self.slack()).max(0.0)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Which way the edge touched at `q` from `tip` runs, seen from above: moved a little any way, the tool
    /// takes its touch along the edge only. (The way to the touch doesn't tell it: on an edge that climbs,
    /// the touch lies ahead along it.) On a face it's the way the touch moves most.
    fn edge_run(&self, part: &dyn Surface, stack: &Stack, tip: [f64; 3], q: [f64; 3], stop: Stop) -> Result<Option<[f64; 2]>, SurfaceError> {
        let step = 2.0 * self.slack();
        let mut most: Option<(f64, [f64; 2])> = None;
        for by in [[step, 0.0], [0.0, step]] {
            // By a corner one way goes over to the other edge, far off: the way that stays on this one counts.
            let mut least: Option<(f64, [f64; 2])> = None;
            for by in [by, [-by[0], -by[1]]] {
                let Some(p) = part.drop_touching(stack, tip[0] + by[0], tip[1] + by[1], self.touch_tol, stop)?.at else { continue };
                let to = [p[0] - q[0], p[1] - q[1]];
                let l = to[0].det_hypot(to[1]);
                if least.is_none_or(|(m, _)| l < m) {
                    least = Some((l, to));
                }
            }
            if let Some((l, to)) = least
                && l > 0.0
                && most.is_none_or(|(m, _)| l > m)
            {
                most = Some((l, [to[0] / l, to[1] / l]));
            }
        }
        Ok(most.map(|(_, e)| e))
    }

    /// How far the touch may stand from where the tool really touches (mm).
    fn slack(&self) -> f64 {
        (2.0 * self.corner * self.touch_tol).sqrt()
    }

    /// What the tool, let down over `tip` to the touch `t`, rests on. `None`: it can't be told.
    fn meets(&self, tip: [f64; 3], t: &Touching) -> Option<Meets> {
        let (Some(z), Some(q), Some(nf)) = (t.drop.z, t.at, t.normal) else { return None };
        // A tip above where the tool comes to rest is a bridge over a stretch `follow` could not
        // prove: it is judged where the tool would rest.
        if !t.drop.settled || t.drop.by != Part::Flutes {
            return None;
        }
        let (dx, dy) = (q[0] - tip[0], q[1] - tip[1]);
        let h = dx.hypot(dy);
        let c = if h > self.flat && h > 0.0 { [tip[0] + self.flat * dx / h, tip[1] + self.flat * dy / h] } else { [tip[0], tip[1]] };
        let v = [q[0] - c[0], q[1] - c[1], q[2] - (z + self.corner)];
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if !(len > 0.0) {
            return None;
        }
        let dot = (v[0] * nf[0] + v[1] * nf[1] + v[2] * nf[2]).abs() / len;
        // Two tolerances off the wall let the tool down by this much where it is touched.
        let explained = 2.0 * self.tolerance * (1.0 + v[0].det_hypot(v[1]) / v[2].abs().max(1e-9));
        Some(Meets { edge: dot < self.cos, over: z - tip[2], explained })
    }

    /// [`Self::rolls`] at the point `i` of a level contour `points`, the part on their right. A
    /// contour stands a hair off its wall, so let down beside an upright one the tool falls past it
    /// and rests on whatever is under it: on the edge of a step there the whole wall read as a roll,
    /// and its contour was left out with nothing said (SurfCAM row 39, 2026-12-24). So where the
    /// tool, moved up against either stretch beside the point, meets a wall standing higher than its
    /// corner reaches, it cuts that with its side.
    fn rolls_on(&self, part: &dyn Surface, stack: &Stack, points: &[[f64; 3]], i: usize, stop: Stop) -> Result<bool, SurfaceError> {
        let Some(&tip) = points.get(i) else { return Ok(false) };
        let down = part.drop_touching(stack, tip[0], tip[1], self.touch_tol, stop)?;
        let Some(under) = self.meets(tip, &down).filter(|m| m.edge && m.over <= 2.0 * self.tolerance) else { return Ok(false) };
        // Lower than the wall's slope explains, it says nothing about this contour: the touch of
        // the tool moved up against the wall tells (Verify Vera, 2026-12-25), and unsure keeps it.
        let says_nothing = -under.over > under.explained;
        let to = |k: usize| points.get(k).copied();
        let beside = [i.checked_sub(1).and_then(to).map(|a| (a, tip)), to(i + 1).map(|b| (tip, b))];
        let mut told = false;
        for (a, b) in beside.into_iter().flatten() {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = dx.det_hypot(dy);
            if !(l > 0.0) {
                continue;
            }
            let d = 2.0 * self.tolerance / l;
            let up = part.drop_touching(stack, tip[0] + d * dy, tip[1] - d * dx, self.touch_tol, stop)?;
            if up.drop.by == Part::Flutes && up.at.is_some_and(|q| q[2] > tip[2] + self.corner + self.tolerance) {
                return Ok(false);
            }
            let pushed = [tip[0] + d * dy, tip[1] - d * dx, tip[2]];
            match self.meets(pushed, &up).filter(|m| -m.over <= m.explained) {
                Some(m) if m.edge => told = true,
                None if !says_nothing => {}
                _ => return Ok(false),
            }
        }
        Ok(told || !says_nothing)
    }

    /// `points` without their ends where the tool only rolls over an edge (George, 2026-12-06:
    /// a contact-point boundary). A roll inside a pass stays: it links the faces either side.
    /// Empty when every point rolls.
    fn without_rolling_ends(&self, part: &dyn Surface, stack: &Stack, points: &mut Vec<[f64; 3]>, stop: Stop) -> Result<(), SurfaceError> {
        let mut last = points.len();
        while last > 0 && self.rolls_on(part, stack, points, last - 1, stop)? {
            last -= 1;
        }
        if last == 0 {
            points.clear();
            return Ok(());
        }
        let mut first = 0;
        while first + 1 < last && self.rolls_on(part, stack, points, first, stop)? {
            first += 1;
        }
        // Keep one rolling point each side: there the tool still touches its own face's edge.
        let last = (last + 1).min(points.len());
        let first = first.saturating_sub(1);
        points.truncate(last);
        points.drain(..first);
        Ok(())
    }
}

/// How far a face's normal may stand from the tool's own where it touches before the touch is
/// called a roll over an edge (plus what the touch's reach allows).
const ROLL_ANGLE: f64 = 3.0 * std::f64::consts::PI / 180.0;

/// Cells of room round the steep cells where the contours' outlines are read.
const STEEP_BOX_CELLS: f64 = 4.0;

/// How far past the steep slope a shallow pass still cuts (the two meet with this overlap).
const CONTACT_OVERLAP: f64 = 10.0 * std::f64::consts::PI / 180.0;

/// Which points of a followed path lie on a stretch steeper than `cut_tan`, read over stretches
/// at least `span` long seen from above (a climb up a wall is a staircase of tiny steps, each flat
/// or upright, so single moves do not tell).
fn steep_marks(points: &[[f64; 3]], cut_tan: f64, span: f64) -> Vec<bool> {
    // One mark per MOVE (points[k] -> points[k + 1]). From each point the window runs as far as
    // `span` allows (or one move, when that move is longer); a window that rises or falls more
    // than `cut_tan` marks its moves. Moves, not points: the point at a wall's foot also ends the
    // flat move after it, which stays (judged by points, one long flat move beside a wall was
    // lost, and a long move never dilutes the wall).
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let mut marks = vec![false; n - 1];
    let mut along = vec![0.0; n];
    for k in 1..n {
        along[k] = along[k - 1] + (points[k][0] - points[k - 1][0]).hypot(points[k][1] - points[k - 1][1]);
    }
    let mut j = 0;
    for i in 0..n {
        // The longest window from i within `span`, or the one move from i when that is longer:
        // a long flat move after a wall never dilutes the wall.
        j = j.max(i + 1).min(n - 1);
        while j + 1 < n && along[j + 1] - along[i] <= span {
            j += 1;
        }
        if j > i && (points[j][2] - points[i][2]).abs() > cut_tan * (along[j] - along[i]) {
            for m in marks.iter_mut().take(j).skip(i) {
                *m = true;
            }
        }
    }
    marks
}

/// A followed pass cut where the tool touches its own ground (George, 2026-12-06: a
/// contact-point boundary). Left out: stretches steeper than `cut_tan` (a climb up a wall; the
/// steep contours cut walls), and points where the tool only rolls over a sharp edge (it cuts
/// nothing there), keeping one rolling point beside each kept stretch so the edge itself is
/// touched; a pass along an edge no further than `beside` past it stays too, as the last pass on
/// the face is over that far from the edge; a roll no longer than the tool is wide between two kept
/// stretches stays in. The pieces left keep the followed points as they were, so every move in them
/// stays proved; they are linked like any two passes.
#[allow(clippy::too_many_arguments)]
fn touching_pieces(
    part: &dyn Surface,
    stack: &Stack,
    f: crate::path::Followed,
    roll: Option<Roll>,
    cut_tan: f64,
    span: f64,
    beside: f64,
    stop: Stop,
) -> Result<Vec<crate::path::Followed>, SurfaceError> {
    let pts = &f.points;
    let n = pts.len();
    let steep = steep_marks(pts, cut_tan, span);
    let mut rolling = vec![false; n];
    if let Some(r) = roll {
        // Every point ending a move that is not steep is asked (a pass running level along a
        // rim rolls over it the whole way and cuts nothing either: the sharp-edge test found
        // them when only sloping moves were asked).
        for k in 0..n {
            let asked = |m: usize| !steep[m];
            if (k > 0 && asked(k - 1)) || (k + 1 < n && asked(k)) {
                let along = [k.checked_sub(1).unwrap_or(k), (k + 1).min(n - 1)].map(|m| pts[m]);
                rolling[k] = r.rolls(part, stack, pts[k], stop)? && !r.finishes_edge(part, stack, pts[k], along, beside, stop)?;
            }
        }
    }
    // A move is cut unless it is steep or the tool only rolls along it: a move with one rolling
    // end keeps that point beside the kept stretch, so the edge itself is touched. Both ends
    // rolling is asked once more at the middle: a long move across a boss's flat top runs rim to
    // rim, each end on the edge, and cuts the whole top between.
    let mut keep = Vec::with_capacity(n.saturating_sub(1));
    for k in 0..n.saturating_sub(1) {
        let mut cut = !steep[k];
        if cut && rolling[k] && rolling[k + 1] {
            let (a, b) = (pts[k], pts[k + 1]);
            let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])];
            cut = match roll {
                Some(r) => !r.rolls(part, stack, mid, stop)? || r.finishes_edge(part, stack, mid, [a, b], beside, stop)?,
                None => false,
            };
        }
        keep.push(cut);
    }
    // A short roll over an outside corner inside a pass stays: the pass goes round the corner in
    // one, not in two with a lift between them (George, 2026-12-23: "shouldnt the path follow
    // around instead of two seperate paths").
    if let Some(r) = roll {
        let mut from = 0;
        while from < keep.len() {
            if keep[from] {
                from += 1;
                continue;
            }
            let to = (from..keep.len()).find(|&k| keep[k]).unwrap_or(keep.len());
            let way: f64 = pts[from..=to].windows(2).map(|w| (w[1][0] - w[0][0]).det_hypot(w[1][1] - w[0][1]).det_hypot(w[1][2] - w[0][2])).sum();
            if from > 0 && to < keep.len() && !steep[from..to].iter().any(|s| *s) && way <= 2.0 * (r.corner + r.flat) {
                keep[from..to].fill(true);
            }
            from = to;
        }
    }
    let mut out = Vec::new();
    let mut run: Vec<[f64; 3]> = Vec::new();
    let mut first = true;
    let mut flush = |run: &mut Vec<[f64; 3]>, out: &mut Vec<crate::path::Followed>| {
        if run.len() >= 2 {
            let unsettled = if first { f.unsettled.clone() } else { Vec::new() };
            first = false;
            out.push(crate::path::Followed { points: std::mem::take(run), unsettled, held: Vec::new() });
        } else {
            run.clear();
        }
    };
    for (k, &kept) in keep.iter().enumerate() {
        if kept {
            if run.is_empty() {
                run.push(pts[k]);
            }
            run.push(pts[k + 1]);
        } else {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    Ok(out)
}

/// A followed pass's stretches where the tip is above the floor (on the floor, or with nothing
/// under the tool, it touches nothing) and no higher than `top` (the operation's top height, as
/// the steep contours keep to it: Verify Vera, 2026-12-21, passes above the top break the heights
/// the person set), each a pass; its findings go into `out`. A stretch is cut where it crosses
/// the top, at the crossing on the chord between the two points either side (the chord is cut
/// anyway, so a point on it is as good as they are).
fn runs_of(f: &crate::path::Followed, held: Option<Finding>, floor: f64, top: f64, out: &mut Planned) -> Vec<Vec<[f64; 3]>> {
    if let Some(&p) = f.unsettled.first() {
        out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
    }
    if let Some(found) = held {
        out.findings.push(found);
    }
    let mut runs = Vec::new();
    let mut run: Vec<[f64; 3]> = Vec::new();
    let mut before: Option<[f64; 3]> = None;
    // Where the chord from `a` to `b` crosses the top.
    let crossing = |a: [f64; 3], b: [f64; 3]| {
        let t = ((top - a[2]) / (b[2] - a[2])).clamp(0.0, 1.0);
        [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), top]
    };
    for &p in &f.points {
        let under = p[2] <= top;
        if p[2] > floor && under {
            // Coming down through the top: the stretch starts where it crosses.
            if run.is_empty()
                && let Some(b) = before
                && b[2] > top
            {
                run.push(crossing(b, p));
            }
            run.push(p);
        } else {
            // Going up through the top: the stretch ends where it crosses.
            if !under && let Some(&last) = run.last() {
                run.push(crossing(last, p));
            }
            if !run.is_empty() {
                runs.push(std::mem::take(&mut run));
            }
        }
        before = Some(p);
    }
    if !run.is_empty() {
        runs.push(run);
    }
    // A crossing on a point already there leaves a repeat.
    for r in &mut runs {
        r.dedup();
    }
    runs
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A side of a loop with the wall lost at an end, or at both over ground to cut, is looked along,
    /// thicker towards what is lost, and every end of its wall is found; short sides are not.
    #[test]
    fn a_long_side_beside_one_lost_point_is_looked_along() {
        let lp = [[0.0, 0.0], [76.0, 0.0], [152.0, 0.0], [152.0, 1.0], [0.0, 1.0]];
        let here = |p: [f64; 2]| Some(Pushed { p, n: [0.0, 1.0] });
        let found = [here(lp[0]), None, here(lp[2]), here(lp[3]), here(lp[4])];
        let off = |looked: &[Side]| -> Vec<(usize, [bool; 2], Vec<f64>)> {
            looked.iter().map(|(i, ends, t)| (*i, *ends, t.iter().map(|t| (t * 76.0).round()).collect())).collect()
        };
        let looked = beside_lost(&lp, &found, 1.0, &|_| false);
        let before = vec![12.0, 44.0, 60.0, 68.0, 72.0, 74.0, 75.0];
        let after = vec![1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0];
        assert_eq!(off(&looked), [(0, [true, false], before), (1, [false, true], after)]);
        assert!(beside_lost(&lp, &found, 40.0, &|_| true).is_empty(), "the sides are short");
        assert!(beside_lost(&lp, &[None; 5], 1.0, &|_| false).is_empty());
        // Both corners lost: from each to the middle, where that is on a wall.
        let both = beside_lost(&lp, &[None; 5], 1.0, &|p| p[0] < 76.0 && p[1] == 0.0);
        let to_the_middle = vec![1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 38.0, 44.0, 60.0, 68.0, 72.0, 74.0, 75.0];
        assert_eq!(off(&both), [(0, [false; 2], to_the_middle)]);
        // The wall runs along a side from one place to another: found to a cell at both, wherever
        // the ends lie between the places looked at first.
        let ends = |(_, ends, shares): &Side, wall: [f64; 2]| {
            let look = |t: f64| Ok(Some(Pushed { p: [76.0 * t, 0.0], n: [0.0, 1.0] }).filter(|q| (wall[0]..=wall[1]).contains(&q.p[0])));
            let all = to_where_the_wall_ends(*ends, shares, 1.0 / 76.0, &look).unwrap();
            let found = all.iter().flatten().map(|q| q.p[0]);
            let on: Vec<f64> = ends[0].then_some(0.0).into_iter().chain(found).chain(ends[1].then_some(76.0)).collect();
            assert!(on.windows(2).all(|w| w[0] < w[1]), "{on:?}");
            assert!(on[0] - wall[0] <= 1.0 && wall[1] - on[on.len() - 1] <= 1.0, "{wall:?}: {on:?}");
        };
        for wall in [[17.0, 45.0], [17.0, 41.0], [35.0, 59.0], [37.0, 39.0], [5.0, 30.0], [50.0, 73.0]] {
            ends(&both[0], wall);
        }
        ends(&looked[1], [17.0, 76.0]);
        ends(&looked[1], [70.0, 76.0]);
        ends(&looked[0], [0.0, 59.0]);
        ends(&looked[0], [0.0, 6.0]);
        assert!(to_where_the_wall_ends([false; 2], &looked[0].2, 0.01, &|_| Ok(None)).unwrap().iter().all(Option::is_none));
    }

    /// Beside a wall 80 degrees steep a contour two tolerances off it lets the tool fall by a tenth:
    /// on the edge of a narrow step under it the wall read as a roll. The wall tells; its own top
    /// rim, met by the corner, is still a roll.
    #[test]
    fn a_wall_beside_the_tool_tells_more_than_a_step_it_falls_on() {
        let side = [[-40.0, 14.0], [0.0, 14.0], [1.058, 8.0], [1.65, 8.0], [1.65, 0.0]];
        let faces = side.windows(2).flat_map(|w| {
            let at = |p: [f64; 2], y: f64| [p[0], y, p[1]];
            let (p, q, r, s) = (at(w[0], -60.0), at(w[0], 60.0), at(w[1], -60.0), at(w[1], 60.0));
            [([p, r, q], 0usize), ([q, r, s], 0)]
        });
        let part = crate::facets::Facets::new(faces, 1e-3).unwrap();
        let (tolerance, corner) = (0.01, 2.0);
        let roll = Roll { corner, flat: 3.0, tolerance, touch_tol: tolerance / 16.0, cos: (4f64.to_radians()).det_cos() };
        let stack =
            Stack { pieces: vec![crate::stack::Piece { lift: 0.0, flat: 3.0, corner, slope: 0.0, radius: 5.0, part: Part::Flutes }], groups: vec![] };
        // The tip's X, two tolerances off, where the corner touches the wall with the tip at `z`.
        let (sin, cos) = (80f64.to_radians().det_sin(), 80f64.to_radians().det_cos());
        let rolls = |z: f64| {
            let touch = z + corner * (1.0 - cos);
            let x = (14.0 - touch) * 1.058 / 6.0 + corner * sin + 3.0 + 2.0 * tolerance;
            let points = [[x, 10.0, z], [x, 0.0, z], [x, -10.0, z]];
            (0..3).map(|i| roll.rolls_on(&part, &stack, &points, i, Stop::NEVER).unwrap()).collect::<Vec<_>>()
        };
        // Under Z 7.65 the step is what holds the tool off.
        for k in 0..150 {
            let z = 7.65 + 0.01 * f64::from(k);
            assert_eq!(rolls(z), [false; 3], "at Z {z}");
        }
        let rim = [[4.343, 10.0, 13.5], [4.343, 0.0, 13.5]];
        assert!(roll.rolls_on(&part, &stack, &rim, 1, Stop::NEVER).unwrap(), "the top rim");
    }

    /// Near a pocket's corner the edge the tool touches is told from the other one beside it.
    #[test]
    fn the_edge_touched_by_a_pockets_corner_runs_its_own_way() {
        // Level at Z 0 but for a pocket from X 0 and Y 0 on.
        let flat = |a: [f64; 2], b: [f64; 2]| {
            let (p, q, r, s) = ([a[0], a[1], 0.0], [b[0], a[1], 0.0], [b[0], b[1], 0.0], [a[0], b[1], 0.0]);
            [([p, q, r], 0usize), ([p, r, s], 0)]
        };
        let faces = flat([-40.0, -40.0], [40.0, 0.0]).into_iter().chain(flat([-40.0, 0.0], [0.0, 40.0]));
        let part = crate::facets::Facets::new(faces, 1e-3).unwrap();
        let ball = crate::stack::Piece { lift: 0.0, flat: 0.0, corner: 3.0, slope: 0.0, radius: 3.0, part: Part::Flutes };
        let stack = Stack { pieces: vec![ball], groups: vec![] };
        let roll = Roll::of(&stack, 0.05).unwrap();
        for (x, y, runs) in [(2.188, 2.0, [1.0, 0.0]), (2.0, 2.188, [0.0, 1.0]), (2.8, 2.0, [1.0, 0.0]), (9.0, 2.0, [1.0, 0.0])] {
            let t = part.drop_touching(&stack, x, y, roll.touch_tol, Stop::NEVER).unwrap();
            let e = roll.edge_run(&part, &stack, [x, y, t.drop.z.unwrap()], t.at.unwrap(), Stop::NEVER).unwrap().unwrap();
            assert!((e[0] * runs[0] + e[1] * runs[1]).abs() > 0.99, "at {x} {y}: {e:?}");
        }
    }

    /// Just past a sharp edge the ground is cut from the face beside it; out on the open face it is not.
    #[test]
    fn a_stretch_the_passes_skip_is_told_from_a_gap_they_leave_nothing_in() {
        let none = |_: [f64; 2]| false;
        let to = |x: f64, y: f64| [[0.0, 0.0, -3.0], [x, y, -3.0]];
        assert!(!leaves_a_gap(&to(0.7, 0.0), 0.75, &none), "no wider than the passes stand apart");
        assert!(leaves_a_gap(&to(0.8, 0.0), 0.75, &none), "wider, on a wall");
        assert!(leaves_a_gap(&to(30.0, 40.0), 0.75, &none), "a whole wall");
        assert!(!leaves_a_gap(&to(30.0, 40.0), 0.75, &|_| true), "all of it under the shallow passes");
        // The shallow passes only reach into it: what is over between them still counts.
        assert!(leaves_a_gap(&to(10.0, 0.0), 0.75, &|p| p[0] < 9.0), "1 over at the end");
        assert!(leaves_a_gap(&to(10.0, 0.0), 0.75, &|p| (p[0] - 5.0).abs() < 4.0), "1 over at both ends");
        assert!(!leaves_a_gap(&to(10.0, 0.0), 0.75, &|p| p[0] < 9.5), "half over at the end");
    }

    /// What is lost is measured along the pass, not from where it stops to where it goes on.
    #[test]
    fn a_ring_lost_whole_and_a_lost_finger_are_named() {
        let none = |_: [f64; 2]| false;
        let at = |x: f64, y: f64| [x, y, -3.0];
        let lost = |a: [f64; 3], b: [f64; 3]| -> Proved { Err((a, b, true)) };
        // A ring lost all the way round ends where it starts.
        let ring = [at(0.0, 0.0), at(5.0, 0.0), at(5.0, 5.0), at(0.0, 5.0), at(0.0, 0.0)];
        let whole: Vec<Proved> = ring.windows(2).map(|w| lost(w[0], w[1])).collect();
        assert_eq!(gaps_left(&whole, true, 0.75, &none), [ring[0]]);
        // A finger lost in and out: the pass goes on .1 beside where it stopped.
        let finger = [Ok(at(4.0, 0.0)), lost(at(4.0, 0.0), at(4.0, 3.0)), lost(at(4.0, 3.0), at(4.1, 0.0)), Ok(at(9.0, 0.0))];
        assert_eq!(gaps_left(&finger, false, 0.75, &none), [at(4.0, 0.0)]);
        // Short ones to each side of a ring's start are one; with cut wall between them they are two.
        let side = [lost(at(0.0, 0.0), at(0.5, 0.0)), Ok(at(5.0, 0.0)), Ok(at(0.0, 5.0)), lost(at(0.0, 0.5), at(0.0, 0.0))];
        assert_eq!(gaps_left(&side, true, 0.75, &none), [at(0.0, 0.5)]);
        assert!(gaps_left(&side, false, 0.75, &none).is_empty());
        // What only leaves the boundary is not named.
        assert!(gaps_left(&[Err((at(0.0, 0.0), at(9.0, 0.0), false))], false, 0.75, &none).is_empty());
    }

    #[test]
    fn a_place_past_a_sharp_edge_is_cut_from_beside_and_one_on_a_face_is_not() {
        // A face that falls to the edge at X 0 and climbs along it, over a deep drop.
        let at = |x: f64, y: f64, z: f64| [x, y, z + 0.1 * y];
        let side = [[-40.0, 4.0], [0.0, 0.0], [0.0, -20.0], [40.0, -20.0]];
        let faces = side.windows(2).flat_map(|w| {
            let (p, q, r, s) = (at(w[0][0], -40.0, w[0][1]), at(w[0][0], 40.0, w[0][1]), at(w[1][0], -40.0, w[1][1]), at(w[1][0], 40.0, w[1][1]));
            [([p, r, q], 0usize), ([q, r, s], 0)]
        });
        let part = crate::facets::Facets::new(faces, 1e-3).unwrap();
        let ball = crate::stack::Piece { lift: 0.0, flat: 0.0, corner: 6.0, slope: 0.0, radius: 6.0, part: Part::Flutes };
        let stack = Stack { pieces: vec![ball], groups: vec![] };
        let roll = Roll::of(&stack, 0.005).unwrap();
        // The touch, up the slope from the tip, comes to the edge when the tip is here.
        let edge = 6.0 * 0.1 / (1.0f64 + 0.01 + 0.01).sqrt();
        // One pass, `off` before the edge; whether the place at `x` is cut by it, .4 being its reach.
        let cut = |x: f64, off: f64| {
            let z = part.drop(&stack, x, 0.0, 1e-4, Stop::NEVER).unwrap().z.unwrap();
            roll.cut_from_beside(&part, &stack, [x, 0.0, z], &|p, less| (p[0] - (edge - off)).abs() <= 0.4 - less, Stop::NEVER).unwrap()
        };
        assert!(cut(edge + 0.35, 0.3), "past the edge");
        assert!(!cut(edge + 0.35, 0.9), "the face before the edge has no pass near enough");
        assert!(!cut(-10.0, edge + 9.0), "out on the face");
        let on = [edge + 0.55, 0.0, part.drop(&stack, edge + 0.55, 0.0, 1e-4, Stop::NEVER).unwrap().z.unwrap()];
        let keeps = |along: [f64; 3], beside: f64| roll.finishes_edge(&part, &stack, on, [on, along], beside, Stop::NEVER).unwrap();
        assert!(keeps([on[0], 1.0, on[2]], 0.6), "a pass along an edge that climbs");
        assert!(!keeps([on[0], 1.0, on[2]], 0.4), "too far past it");
        assert!(!keeps([on[0] + 1.0, 0.0, on[2]], 0.6), "a pass across it");
    }

    /// Only what lies between two passes comes back, joined to what was kept.
    #[test]
    fn a_trimmed_stretch_comes_back_only_between_two_passes() {
        let whole = [[0.0, 0.0, 5.0], [10.0, 0.0, 5.0], [20.0, 0.0, 5.0], [30.0, 0.0, 5.0]];
        let ends = |runs: Vec<Vec<[f64; 3]>>| runs.iter().map(|r| [r[0][0], r[r.len() - 1][0]]).collect::<Vec<_>>();
        let kept = &whole[1..3];
        assert_eq!(ends(put_back(&whole, kept, 1.0, &|_| true)), [[0.0, 30.0]]);
        assert_eq!(ends(put_back(&whole, kept, 1.0, &|_| false)), [[10.0, 20.0]]);
        assert_eq!(ends(put_back(&whole, kept, 1.0, &|q| q[0] > 24.5)), [[10.0, 20.0], [25.0, 30.0]]);
        assert_eq!(ends(put_back(&whole, &[], 1.0, &|q| q[0] < 4.5)), [[0.0, 4.0]]);
        assert!(put_back(&whole, &[], 1.0, &|_| false).is_empty());
    }

    /// A stretch with no pass between two that cut is named with its length, once; not where the
    /// level above has none either, nor a stretch too short to matter.
    #[test]
    fn a_pass_left_out_between_two_is_named() {
        let loops = || vec![(Vec::new(), vec![[0.0, 0.0], [100.0, 0.0], [100.0, 40.0], [0.0, 40.0]])];
        let outlines: Vec<Outline> = [15.0, 10.0, 5.0].map(|z| (z, None, loops())).into();
        let along = |a: f64, b: f64, z: f64| vec![[a, 0.0, z], [b, 0.0, z]];
        let said = std::cell::Cell::new(false);
        let named = |passes: &[Vec<[f64; 3]>], at: &[(usize, usize)]| {
            left_out(&outlines, at, passes, 0.5, 0.1, &|q| Ok(q[0] < 90.0), None).unwrap().map(|f| match f.kind {
                FindingKind::Note { lengths, text } => {
                    said.set(text.contains("and in 1 more place,"));
                    lengths
                }
                k => panic!("{k:?}"),
            })
        };
        let at = [(0, 0), (1, 0), (1, 1), (2, 0)];
        let gap = named(&[along(0.0, 100.0, 15.0), along(0.0, 30.0, 10.0), along(70.0, 100.0, 10.0), along(0.0, 100.0, 5.0)], &at).unwrap();
        assert!((gap[0] - 40.0).abs() < 0.5 && gap[1] == 10.0 && !said.get(), "{gap:?}");
        // Two places, one of them over the loop's own start: the longer, and one more. Past X 90
        // nothing is to be cut.
        let two = named(&[along(0.0, 100.0, 15.0), along(20.0, 30.0, 10.0), along(60.0, 90.0, 10.0), along(0.0, 100.0, 5.0)], &at).unwrap();
        assert!((two[0] - 30.0).abs() < 0.5 && said.get(), "{two:?}");
        // Two levels in a row.
        let outlines: Vec<Outline> = [20.0, 15.0, 10.0, 5.0].map(|z| (z, None, loops())).into();
        let four = |low: f64| {
            let passes = [along(0.0, 100.0, 20.0), along(0.0, 40.0, 15.0), along(0.0, 40.0, 10.0), along(0.0, low, 5.0)];
            left_out(&outlines, &[(0, 0), (1, 0), (2, 0), (3, 0)], &passes, 0.5, 0.1, &|q| Ok(q[0] < 90.0), None)
                .unwrap()
                .map(|f| format!("{:?}", f.kind))
        };
        assert!(four(100.0).is_some_and(|t| t.contains("2 passes in a row are left out here") && t.contains("3 times as high")), "{:?}", four(100.0));
        assert_eq!(four(20.0), None);
        assert_eq!(named(&[along(0.0, 20.0, 15.0), along(0.0, 30.0, 10.0), along(70.0, 100.0, 10.0), along(0.0, 100.0, 5.0)], &at), None);
        assert_eq!(named(&[along(0.0, 100.0, 15.0), along(0.0, 50.0, 10.0), along(51.0, 100.0, 10.0), along(0.0, 100.0, 5.0)], &at), None);
    }

    /// A dip between two outside bends goes when the ball rolls in it, and stays when it does not;
    /// an inside corner and a plain outside corner are no dips.
    #[test]
    fn only_a_dip_the_ball_rolls_over_is_spanned() {
        let line = |c: &[[f64; 2]]| -> Vec<[f64; 2]> {
            let mut out: Vec<[f64; 2]> = c
                .windows(2)
                .flat_map(|w| {
                    (0..10).map(move |k| k as f64 / 10.0).map(move |t| [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])])
                })
                .collect();
            out.extend(c.last());
            out
        };
        let run = |c: &[[f64; 2]], rolls: bool| without_dips(line(c), 4.0, 0.01, 0.01, &|_, _| Ok(rolls), &|_, _| true, Stop::NEVER).unwrap();
        // Round a corner of the first quadrant, in towards it and out again.
        let dent = [[-1.0, 10.0], [-1.0, 0.0], [-0.2, -0.2], [0.0, -1.0], [10.0, -1.0]];
        let turns = |p: &[[f64; 2]]| {
            p.windows(3).fold((0.0f64, 0.0f64), |(l, r), w| {
                let (u, v) = ([w[1][0] - w[0][0], w[1][1] - w[0][1]], [w[2][0] - w[1][0], w[2][1] - w[1][1]]);
                let t = (u[0] * v[1] - u[1] * v[0]).det_atan2(u[0] * v[0] + u[1] * v[1]);
                (l + t.max(0.0), r - t.min(0.0))
            })
        };
        let (left, right) = turns(&run(&dent, true));
        assert!((left - std::f64::consts::FRAC_PI_2).abs() < 1e-6 && right < 1e-6, "{left} {right}");
        assert_eq!(run(&dent, false), line(&dent));
        // Nor when the ball still cuts somewhere on its way in, or the straight way leaves the boundary.
        let bottom = |p: [f64; 2], _: Stop| Ok((p[0] + p[1]).abs() < 0.9 && p[0] > -0.9);
        let kept = without_dips(line(&dent), 4.0, 0.01, 0.01, &bottom, &|_, _| true, Stop::NEVER).unwrap();
        assert!(kept.contains(&[-0.2, -0.2]), "{kept:?}");
        let notch = |a: [f64; 2], b: [f64; 2]| (0..=20).all(|k| a[0] + a[1] + f64::from(k) / 20.0 * (b[0] + b[1] - a[0] - a[1]) > -0.95);
        let kept = without_dips(line(&dent), 4.0, 0.01, 0.01, &|_, _| Ok(true), &notch, Stop::NEVER).unwrap();
        assert!(kept.contains(&[-0.2, -0.2]), "{kept:?}");
        for plain in [&[[0.0, 5.0], [0.0, 0.0], [5.0, 0.0]][..], &[[0.0, 5.0], [0.0, 0.0], [-5.0, 0.0]], &[[0.0, 0.0], [2.0, 0.5], [5.0, 0.0]]] {
            assert_eq!(run(plain, true), line(plain));
        }
    }

    /// An arc seen from above stays on its circle, turns the way the tool goes and leaves no chord
    /// farther than the tolerance off it, for short and long arcs either way round; a line keeps
    /// its two ends.
    #[test]
    fn an_arc_is_seen_from_above_where_it_runs() {
        let (c, r, tol) = ([3.0, -2.0, 1.0], 12.7, 0.01);
        let at = |a: f64| [c[0] + r * a.det_cos(), c[1] + r * a.det_sin(), 1.0];
        for (from, turn) in [(0.3, 0.4), (0.3, -0.4), (2.0, 3.0), (2.0, -3.0), (5.0, 5.5), (5.0, -5.5)] {
            for up in [1.0, -1.0] {
                let kind = MoveKind::Arc { center: c, normal: [0.0, 0.0, up], ccw: (turn > 0.0) == (up > 0.0) };
                let mut m = Move::rapid(at(from + turn));
                m.kind = kind;
                let seen = seen_from_above(at(from), &m, tol);
                let mut gone = 0.0;
                for p in seen.windows(2) {
                    let angle = |p: [f64; 2]| ((p[0] - c[0]) / r, (p[1] - c[1]) / r);
                    let ((ax, ay), (bx, by)) = (angle(p[0]), angle(p[1]));
                    assert!((bx.det_hypot(by) - 1.0).abs() < 1e-9);
                    let step = (ax * by - ay * bx).det_atan2(ax * bx + ay * by);
                    assert!(r * (1.0 - (step / 2.0).det_cos()) <= tol * 1.001, "{step}");
                    gone += step;
                }
                assert!((gone - turn).abs() < 1e-9, "{gone} for {turn}");
                m.kind = MoveKind::Linear;
                assert_eq!(seen_from_above(at(from), &m, tol).len(), 2);
            }
        }
    }

    #[test]
    fn a_pass_that_climbs_a_wall_in_tiny_steps_is_marked_steep_on_the_climb_only() {
        // Flat to x = 5, then up a wall in steps of 0.005 across and 0.06 up (a staircase,
        // each move flat or upright), to z = 7, then flat again on top.
        let mut points: Vec<[f64; 3]> = (0..=50).map(|i| [0.1 * i as f64, 0.0, 0.0]).collect();
        let mut z = 0.0;
        let mut x = 5.0;
        while z < 7.0 {
            z += 0.06;
            points.push([x, 0.0, z]);
            x += 0.005;
            points.push([x, 0.0, z]);
        }
        let top = points.len();
        points.extend((1..=30).map(|i| [x + 0.1 * i as f64, 0.0, z]));
        let tan = 60f64.to_radians().tan();
        let marks = steep_marks(&points, tan, 0.1);
        // The flat start and the flat top stay (but for the span's reach at the wall).
        assert!(marks[..48].iter().all(|m| !m));
        assert!(marks[top + 2..].iter().all(|m| !m));
        // The climb is marked.
        assert!(marks[60..top - 2].iter().all(|&m| m));
        // A wall's foot followed by one long flat move: the flat move stays.
        let foot = vec![[0.0, 0.0, 7.0], [0.005, 0.0, 3.0], [0.01, 0.0, 0.0], [20.0, 0.0, 0.0]];
        assert_eq!(steep_marks(&foot, tan, 0.1), vec![true, true, false]);
        // A gentle slope is not.
        let ramp: Vec<[f64; 3]> = (0..=50).map(|i| [0.1 * i as f64, 0.0, 0.05 * i as f64]).collect();
        assert!(steep_marks(&ramp, tan, 0.1).iter().all(|m| !m));
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn rows_a_boss_splits_are_finished_one_side_before_the_other() {
        // Rows 1 mm apart from x = 0 to 20, split between 8 and 12 from row 2 to 5, cut both ways.
        let mut rows = Vec::new();
        for y in 0..8 {
            let mut row: Vec<[f64; 2]> = if (2..6).contains(&y) { vec![[0.0, 8.0], [12.0, 20.0]] } else { vec![[0.0, 20.0]] };
            if y % 2 == 1 {
                row = row.into_iter().rev().map(|[a, b]| [b, a]).collect();
            }
            rows.extend(row.into_iter().map(|[a, b]| vec![[a, f64::from(y), 0.0], [b, f64::from(y), 0.0]]));
        }
        let jumps = |rows: &[Vec<[f64; 3]>]| {
            rows.windows(2).filter(|w| w[0].last().zip(w[1].first()).is_some_and(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() > 1.5)).count()
        };
        assert_eq!(jumps(&rows), 4);
        let out = one_side_first(rows.clone(), 4.0);
        // Up to the other side once; every row still cut once, the same way.
        assert_eq!(jumps(&out), 1, "{out:?}");
        let sorted = |mut r: Vec<Vec<[f64; 3]>>| {
            r.sort_by(|a, b| a[0][1].total_cmp(&b[0][1]).then(a[0][0].total_cmp(&b[0][0])));
            r
        };
        assert_eq!(sorted(out), sorted(rows));
    }

    /// A ball 6 mm round a sphere of radius 10, in a 30 mm square: passes across above it and,
    /// between them, passes through it (left out, so the next guess is wrong and is redone).
    #[test]
    fn passes_kept_are_the_same_on_1_2_3_and_8_threads_with_passes_left_out() {
        #![allow(clippy::unwrap_used, clippy::expect_used)]
        let body = solidcraft_kernel::sphere(solidcraft_kernel_api::record::Vec3::ZERO, 10.0).expect("sphere");
        let part = crate::Part3d::read(&[body.record()], &crate::Frame::IDENTITY).unwrap();
        let tool = solidcraft_cam_model::Tool {
            id: "t".into(),
            number: 1,
            length_offset: 1,
            diameter_offset: 1,
            kind: solidcraft_cam_model::ToolKind::BallEndMill,
            description: String::new(),
            vendor: None,
            product_id: None,
            diameter: 6.0,
            corner_radius: 3.0,
            tip_angle: None,
            flute_length: 30.0,
            shoulder_length: 35.0,
            body_length: 50.0,
            overall_length: 85.0,
            shaft_diameter: 6.0,
            neck_diameter: None,
            taper_angle: None,
            flutes: 2,
            thread_pitch: None,
            centre_cutting: None,
            thread_teeth: None,
            profile_angle: None,
            tip_diameter: None,
            material: None,
            coolant: solidcraft_cam_model::Coolant::Flood,
            shaft: Vec::new(),
            source: None,
            manual_tool_change: false,
            holder: None,
            presets: vec![],
            extra: Default::default(),
        };
        let stack = Stack::of(&tool, 0.0).unwrap();
        let region = vec![vec![[-15.0, -15.0], [15.0, -15.0], [15.0, 15.0], [-15.0, 15.0]]];
        let s = SteepShallow {
            slope: 45f64.to_radians(),
            stepdown: 1.0,
            stepover: 1.0,
            overlap: 0.5,
            shallow_angle: 45f64.to_radians(),
            top: 40.0,
            floor: -20.0,
            tolerance: 0.01,
            link_z: 30.0,
            plunge_from: 2.0,
            direction: solidcraft_cam_model::CutDirection::Climb,
            feed: 1000.0,
            plunge_feed: 300.0,
            smoothing: None,
            edge_band: None,
            spiral: false,
            wall_left: 0.0,
        };
        // Sixty passes along X, one every 0.5 mm in Y; every third one through the sphere.
        let passes: Vec<Vec<[f64; 3]>> = (0..60)
            .map(|k| {
                let y = -14.5 + 0.5 * k as f64;
                let z = if k % 3 == 1 { 0.0 } else { 14.0 };
                (0..=10).map(|i| [-14.0 + 2.8 * i as f64, y, z]).collect()
            })
            .collect();
        let run = |threads: usize, nearest: bool| {
            solidcraft_cam_par::with_threads(threads, || {
                let mut out = Planned::default();
                let mut at = None;
                keep_all(&part, &stack, &region, &s, 30.0, vec![passes.clone()], &[0.01], nearest, &mut out, &mut at, Stop::NEVER).unwrap();
                (out, at)
            })
        };
        for nearest in [false, true] {
            let one = run(1, nearest);
            let left_out = one.0.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).count();
            // 17 of the 20 dipped passes reach the sphere (the ball, 13 round its centre); the
            // other 3 pass by it.
            assert_eq!(left_out, 17, "every pass through the sphere is left out and named");
            assert!(one.0.moves.len() > 40 * 11);
            for threads in [2, 3, 8] {
                assert_eq!(run(threads, nearest), one, "{threads} threads, nearest {nearest}");
            }
        }
    }
}
