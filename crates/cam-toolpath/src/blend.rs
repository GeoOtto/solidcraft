//! Pocket passes that blend from the wall to the islands (George, 2026-12-10: "this should blend
//! from the outside to the inside profiles"; plan `cam-plan/Plan - Pocket passes that blend from
//! wall to island (2026-12-10).md`).
//!
//! In a piece `P` of the tool-centre region with islands (its holes), `f = dO / (dO + dI)` is 0
//! on the outer wall's loop and 1 on every island's, from the exact distances `dO` to the outer
//! loop and `dI` to the nearest island loop. The passes are level sets of `f`: loops round the
//! islands that change shape from the wall's to the islands' (they may split, one loop round
//! each island near them, or close round a low point of `f`). The wall's and the islands' loops
//! are cut as they are, exactly.
//!
//! The level sets are found on a grid, each crossing put on the exact `f` by bisection, and
//! thinned; nothing about them is taken on trust, and nothing asks the kernel. From the wall
//! inward each next level is as far on as keeps every point of it within the stepover of the
//! last pass and the other way round, checked along both. Every pass is checked to lie inside
//! `P`, no two to cross, and every floor point to be within the tool radius of a pass
//! ([`cover_left`]); a piece that fails is cut in offset rings instead.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

use crate::geom2::line_hits_seg;
use crate::{Stop, ToolpathError};

/// The grid's cell as a share of the stepover.
const CELL_SHARE: f64 = 0.25;
/// The most grid nodes asked: a coarser cell beyond it.
const MAX_NODES: usize = 1_500_000;
/// How far a thinned pass may stand from the level set it follows (mm): its place only sets how
/// the floor is shared out between passes, which the cover check proves.
const THIN_TOL: f64 = 0.002;
/// Uncut floor below this area (mm², sampled) is none.
const LEFTOVER_AREA: f64 = 1e-4;
/// The shortest side a level loop keeps (mm).
const MIN_SIDE: f64 = 1e-3;
/// How close (mm) a level crossing is put to the exact level set: far inside [`THIN_TOL`].
const REFINE_TOL: f64 = 1e-5;
/// The polygons the inside tests read, as [`Loop2Geom::contains`] makes them (mm).
const INSIDE_TOL: f64 = 1e-3;
/// The most passes made in one piece.
const MAX_PASSES: usize = 2_000;
/// The closest two levels may be (in `f`) when one is added between them.
const MIN_LEVEL_STEP: f64 = 1e-6;
/// How much further each level reaches after one that held.
const STEP_GROWTH: f64 = 1.25;

/// Which of a piece's loops the blend runs to (`f = 1`, the walls still standing); the rest it
/// runs from (`f = 0`, what is cut already). The plain blend runs from the outer loop to the
/// islands ([`Ends::islands`]); a band round the walls ([`blend_band`]) from the cleared floor's
/// edge to the walls, whichever loops those are.
#[derive(Clone, Debug)]
pub(crate) struct Ends {
    pub to_outer: bool,
    pub to_holes: Vec<bool>,
}

impl Ends {
    /// From the outer loop to every island.
    pub(crate) fn islands(piece: &Region2) -> Ends {
        Ends { to_outer: false, to_holes: vec![true; piece.holes.len()] }
    }

    fn plain(&self) -> bool {
        !self.to_outer && self.to_holes.iter().all(|&t| t)
    }

    /// The loops at `f = 0` (`to` false) or `f = 1` (`to` true).
    fn loops(&self, piece: &Region2, to: bool) -> Vec<Loop2> {
        std::iter::once((&piece.outer, self.to_outer))
            .chain(piece.holes.iter().zip(self.to_holes.iter().copied()))
            .filter(|(_, t)| *t == to)
            .map(|(lp, _)| lp.clone())
            .collect()
    }
}

/// One pass: the loops cut and, for an offset ring, the region it bounds (the floor still to cut
/// when the tool reaches it, islands as holes; empty for a blended pass).
#[derive(Clone, Debug, Default)]
pub(crate) struct Pass {
    pub bounded: Vec<Region2>,
    pub loops: Vec<Loop2>,
    /// The stretches of `loops` cut, when not all of them ([`rings_then_blend`]): open runs in
    /// cutting order. `None`: every loop is cut whole.
    pub runs: Option<Vec<Vec<Seg2>>>,
}

impl Pass {
    /// Every side the pass cuts.
    fn sides(&self) -> impl Iterator<Item = &Seg2> {
        self.loops.iter().flat_map(|lp| lp.segs.iter())
    }
}

/// The passes of `piece` (a piece of the tool-centre region with at least one island), the wall's
/// first and the islands' last: every pass within the stepover `s` of the next both ways (a
/// level added between two that stand further apart anywhere, corners included), no two passes
/// crossing, and every floor point within `r` of a pass. `None` when that can't be had (the
/// caller cuts the piece in offset rings).
pub(crate) fn passes(piece: &Region2, r: f64, s: f64, round: f64, smooth: f64, circle: f64, stop: Stop) -> Result<Option<Vec<Pass>>, ToolpathError> {
    let ends = Ends::islands(piece);
    let Some(grid) = Grid::new(piece, &ends, s, stop)? else { return Ok(None) };
    passes_between(&grid, &ends, r, s, round, smooth, circle, stop)
}

/// [`passes`] from `ends`' loops at `f = 0` to those at `f = 1`.
#[allow(clippy::too_many_arguments)]
fn passes_between(
    grid: &Grid<'_>,
    ends: &Ends,
    r: f64,
    s: f64,
    round: f64,
    smooth: f64,
    circle: f64,
    stop: Stop,
) -> Result<Option<Vec<Pass>>, ToolpathError> {
    let piece = grid.piece;
    let (from, to) = (ends.loops(piece, false), ends.loops(piece, true));
    if from.is_empty() || to.is_empty() || !(s.is_finite() && s > 0.0 && r.is_finite() && r > 0.0) {
        return Ok(None);
    }
    let field = Field::new(grid, smooth, stop)?;
    let n0 = ((field.widest / s).ceil() as usize).max(1);
    if n0 > MAX_PASSES {
        return Ok(None);
    }
    // From the wall's loop inward, each next level as far on as keeps it within the stepover of
    // the last both ways (Vera and Ben on the plan: the level sets spread where the wall and the
    // island don't face each other, and the wall's sharp corners stand off the rounded passes
    // inside them), the islands' loops last.
    let h = (s / 16.0).min(field.cell);
    let mut levels: Vec<(f64, Vec<Loop2>)> = vec![(0.0, from)];
    let mut step = 1.0 / n0 as f64;
    while let Some((ta, la)) = levels.last() {
        stop.check()?;
        let ta = *ta;
        if ta >= 1.0 {
            break;
        }
        let tb = (ta + step).min(1.0);
        let lb = if tb >= 1.0 {
            Some(to.clone()).filter(|lb| within(&field, la, lb, s, h) && within(&field, lb, la, s, h))
        } else {
            // Rounded toward circles as much as keeps the pass within the stepover of the last
            // (George 2026-12-15: "we should bias the gen to work in a circle", "as much as
            // possible"): the roundest that holds wins.
            let big = round.max(circle * tb * field.widest);
            let mut tries = vec![big, 0.5 * big, 0.25 * big, round, 0.0];
            tries.dedup_by(|b, a| (*a - *b).abs() < 1e-9);
            let set = level_set(&field, tb, stop)?;
            let mut got = None;
            for rho in tries.into_iter().filter(|&x| x <= big) {
                if let Some(lb) = level(piece, &field, &set, rho, stop)?
                    && within(&field, la, &lb, s, h)
                    && within(&field, &lb, la, s, h)
                    && !loops_cross(&field, la, &lb, s)
                {
                    got = Some(lb);
                    break;
                }
            }
            got
        };
        let ok = lb.is_some();
        match lb {
            Some(lb) if ok => {
                levels.push((tb, lb));
                step *= STEP_GROWTH;
            }
            _ => {
                step *= 0.5;
                if step < MIN_LEVEL_STEP || levels.len() >= MAX_PASSES {
                    return Ok(None);
                }
            }
        }
    }
    if passes_cross(&field, &levels, s, stop)? {
        return Ok(None);
    }
    let made: Vec<Pass> = levels.into_iter().map(|(_, loops)| Pass { loops, ..Pass::default() }).collect();
    if cover_left(&field, &made, r, stop)? > LEFTOVER_AREA {
        return Ok(None);
    }
    Ok(Some(made))
}

/// How round a blended level at `t` is asked to be first: its corners rounded to this share of
/// how far it stands from the wall (`t` of the widest gap), never less than `round`.
const CIRCLE_SHARE: f64 = 0.5;

/// The passes of `piece` (with islands) blended from its outer edge from the first one on
/// (George 2026-12-11: "you have to blend from the beginning"), each level's corners rounded to
/// `round` (unrounded when the rounded levels cross), then trimmed where they crowd
/// ([`trim_blend`]) when `trim` (the passes cut from the outer edge in). As [`passes`]: the outer
/// loop first, the islands' last.
pub(crate) fn blend_from_edge(
    piece: &Region2,
    r: f64,
    s: f64,
    round: f64,
    cut: &[Loop2],
    trim: bool,
    stop: Stop,
) -> Result<Option<Vec<Pass>>, ToolpathError> {
    // The field smoothed over the rounding radius: its levels bend round where the plain blend
    // folds (the chevrons where the wall's corners and the island pull at once).
    let ends = Ends::islands(piece);
    let Some(grid) = Grid::new(piece, &ends, s, stop)? else { return Ok(None) };
    let Some(mut made) = roundest_between(&grid, &ends, r, s, round, stop)? else { return Ok(None) };
    if !trim {
        return Ok(Some(made));
    }
    let field = Field::new(&grid, 0.0, stop)?;
    trim_blend(&field, &mut made, 0, s, cut, stop)?;
    Ok(Some(made))
}

/// The passes of a band round the walls (George 2026-12-16: "blend when we get within a
/// function of the tool diameter and stepover"): `piece` is the band, `ends` which of its loops
/// are walls (`f = 1`); the others are the edge of the floor cut already. From that edge to the
/// walls, each pass within the stepover of the next, rounded as [`blend_from_edge`]'s; untrimmed
/// (a band of even width spaces its passes evenly). The first pass is the cut edge itself, the
/// last the walls.
pub(crate) fn blend_band(piece: &Region2, ends: &Ends, r: f64, s: f64, round: f64, stop: Stop) -> Result<Option<Vec<Pass>>, ToolpathError> {
    let Some(grid) = Grid::new(piece, ends, s, stop)? else { return Ok(None) };
    roundest_between(&grid, ends, r, s, round, stop)
}

/// [`passes_between`] as round as it can be had: toward circles and with its corners rounded to
/// `round` first, plain last. Mostly the first way does. Where it doesn't, the rest are worked out
/// side by side (one by one where there is a single core), and the first of them in that order is
/// taken.
fn roundest_between(grid: &Grid<'_>, ends: &Ends, r: f64, s: f64, round: f64, stop: Stop) -> Result<Option<Vec<Pass>>, ToolpathError> {
    let sm = SMOOTH_ROUNDS * round;
    let made = |(circle, round, smooth): (f64, f64, f64)| passes_between(grid, ends, r, s, round, smooth, circle, stop);
    if let Some(made) = made((CIRCLE_SHARE, round, sm))? {
        return Ok(Some(made));
    }
    let rest = [(CIRCLE_SHARE, 0.0, sm), (CIRCLE_SHARE, 0.0, 0.0), (0.0, round, sm), (0.0, 0.0, sm), (0.0, 0.0, 0.0)];
    if solidcraft_cam_par::threads() < 2 {
        return rest.into_iter().find_map(|way| made(way).transpose()).transpose();
    }
    let tried = solidcraft_cam_par::map(rest.len(), |i| rest.get(i).map_or(Ok(None), |way| made(*way)));
    tried.into_iter().find_map(Result::transpose).transpose()
}

/// A blended pass's stretch nearer what is already cut than this share of the stepover cuts
/// little; it is left out unless the pass after it needs it ([`trim_blend`]).
const LIGHT_SHARE: f64 = 0.85;

/// A left-out stretch shorter than this many stepovers is cut anyway (fewer, longer runs).
const FILL_STEPOVERS: f64 = 6.0;

/// How far (stepovers) each trimmed run carries on past where the trim cut it off.
const EXTEND_STEPOVERS: f64 = 3.0;

/// A run of a pass shorter than this many stepovers that the next pass doesn't need is dropped.
const MIN_RUN_STEPOVERS: f64 = 8.0;

/// The blended passes after `first` cut only where they take a real cut:
/// where the blend from a ring to the islands runs through a narrow gap every pass crowds into
/// it a sliver apart. A stretch of a pass is left out where it lies within [`LIGHT_SHARE`] of the
/// stepover of what is cut already, unless the next pass (the islands' loops for the last) lies
/// further than the stepover from what is cut within a stepover of it: so every point of every
/// pass stays within the stepover of what was cut before it, as without the trim. Short gaps
/// are cut anyway. A pass left whole keeps `runs` `None`.
fn trim_blend(field: &Field, passes: &mut [Pass], first: usize, s: f64, cut_already: &[Loop2], stop: Stop) -> Result<(), ToolpathError> {
    if passes.len() < first + 3 {
        return Ok(());
    }
    let h = 0.25 * s;
    let mut cut = Sides::new(field, 1.5 * s, passes[..=first].iter().flat_map(|p| p.loops.iter()).chain(cut_already).map(|lp| (0, lp)));
    let pieces = |lp: &Loop2| -> Vec<Seg2> {
        lp.segs
            .iter()
            .flat_map(|seg| {
                let n = (seg.length() / h).ceil().max(1.0) as usize;
                (0..n).map(move |i| Seg2::Line { a: seg.point_at(i as f64 / n as f64), b: seg.point_at((i + 1) as f64 / n as f64) })
            })
            .collect()
    };
    for k in first + 1..passes.len() - 1 {
        stop.check()?;
        // The next pass's points further than the stepover from what is cut: the frontier near
        // them must move on now.
        let mut far = Sides::new(field, 1.5 * s, std::iter::empty());
        for lp in &passes[k + 1].loops {
            for seg in pieces(lp) {
                let q = seg.start();
                if !cut.near(q, s - 0.5 * h) {
                    far.push(0, Seg2::Line { a: q, b: q });
                }
            }
        }
        let mut runs: Vec<Vec<Seg2>> = Vec::new();
        let mut whole = true;
        for lp in &passes[k].loops {
            let bits = pieces(lp);
            // Bits the next pass needs cut now: skipping them would leave it more than the
            // stepover from what is cut.
            let must: Vec<bool> = bits.iter().map(|b| far.near(b.point_at(0.5), s)).collect();
            let mut need: Vec<bool> = bits.iter().zip(&must).map(|(b, &m)| m || !cut.near(b.point_at(0.5), LIGHT_SHARE * s)).collect();
            let fill = FILL_STEPOVERS;
            let min_run = MIN_RUN_STEPOVERS;
            fill_gaps(&mut need, fill * s / h);
            // A short run the next pass doesn't need is dropped (George 2026-12-11: "drop passes
            // if they get too small"): what it would have cut, the next pass takes, still within
            // the stepover of what is cut.
            drop_short(&mut need, &must, min_run * s / h);
            // Each run carried on past where it was cut off, up to [`EXTEND_STEPOVERS`] each way
            // (George 2026-12-16: "create slightly longer passes up to a certain point"): the cut
            // thins out there rather than stopping in full load.
            let extend = EXTEND_STEPOVERS;
            extend_runs(&mut need, (extend * s / h).round() as usize);
            fill_gaps(&mut need, fill * s / h);
            if need.iter().all(|&n| n) {
                runs.push(lp.segs.clone());
                continue;
            }
            whole = false;
            // Runs of needed bits, the loop's wrap joined.
            let n = need.len();
            let Some(start) = (0..n).find(|&i| !need[i]) else { continue };
            let mut run: Vec<Seg2> = Vec::new();
            for j in 1..=n {
                let i = (start + j) % n;
                if need[i] {
                    run.push(bits[i]);
                } else if !run.is_empty() {
                    runs.push(std::mem::take(&mut run));
                }
            }
            if !run.is_empty() {
                runs.push(run);
            }
        }
        for run in &runs {
            for seg in run {
                cut.push(0, *seg);
            }
        }
        if !whole {
            passes[k].runs = Some(runs);
        }
    }
    Ok(())
}

/// A run of needed bits on the closed loop `need` shorter than `least` bits, none of them in
/// `must`, made not needed.
fn drop_short(need: &mut [bool], must: &[bool], least: f64) {
    let n = need.len();
    let Some(start) = (0..n).find(|&i| !need[i]) else { return };
    let mut run: Vec<usize> = Vec::new();
    for j in 1..=n {
        let i = (start + j) % n;
        if need[i] {
            run.push(i);
        } else {
            if !run.is_empty() && (run.len() as f64) < least && !run.iter().any(|&k| must[k]) {
                for &k in &run {
                    need[k] = false;
                }
            }
            run.clear();
        }
    }
}

/// Each run of needed bits on the closed loop `need` grown by `k` bits at both ends.
fn extend_runs(need: &mut [bool], k: usize) {
    let n = need.len();
    if k == 0 || n == 0 || need.iter().all(|&b| b) {
        return;
    }
    let was = need.to_vec();
    for i in 0..n {
        if was[i] {
            for j in 1..=k.min(n) {
                need[(i + j) % n] = true;
                need[(i + n - j % n) % n] = true;
            }
        }
    }
}

/// Left-out stretches of the closed loop `need` shorter than `most` bits made needed.
fn fill_gaps(need: &mut [bool], most: f64) {
    let n = need.len();
    let Some(start) = (0..n).find(|&i| need[i]) else { return };
    let mut gap: Vec<usize> = Vec::new();
    for j in 1..=n {
        let i = (start + j) % n;
        if need[i] {
            if !gap.is_empty() && (gap.len() as f64) < most {
                for &g in &gap {
                    need[g] = true;
                }
            }
            gap.clear();
        } else {
            gap.push(i);
        }
    }
}

/// One loop of a piece laid out so that how far a point is from it, and whether it is inside, are
/// read off the few sides near the point. The answers are those of asking every side: on a level
/// with a rough outline of 2,000 sides that asking was nearly all the planning (a job in
/// a vise, 2026-12-26).
struct NearLoop {
    /// The sides and their boxes.
    sides: Vec<(solidcraft_math::Aabb2, Seg2)>,
    lo: Vec2,
    /// The squares' width; each lists the sides whose boxes meet it.
    size: f64,
    nx: usize,
    ny: usize,
    squares: Vec<Vec<u32>>,
    /// The loop as a polygon (as [`Loop2Geom::contains`] makes it), its sides listed in bands of `y`.
    band: f64,
    bands: Vec<Vec<[Vec2; 2]>>,
    /// The polygon's lowest and highest `y`.
    low: f64,
    high: f64,
}

/// How far a side can stand out of its box ([`Seg2Geom::bounds`] takes a spline's from a polyline).
const BOX_SLACK: f64 = 2e-3;

/// Most squares or bands along one side of a [`NearLoop`].
const NEAR_MOST: usize = 256;

impl NearLoop {
    fn new(lp: &Loop2) -> NearLoop {
        let sides: Vec<(solidcraft_math::Aabb2, Seg2)> = lp.segs.iter().map(|s| (s.bounds(), *s)).collect();
        let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for (b, _) in &sides {
            lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
            hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
        }
        let (w, h) = ((hi.x - lo.x).max(0.0), (hi.y - lo.y).max(0.0));
        // About as many squares as sides.
        let size = (w * h / sides.len().max(1) as f64).sqrt().max(w.max(h) / (NEAR_MOST - 1) as f64);
        let size = if size.is_finite() && size > 0.0 { size } else { 1.0 };
        let along = |d: f64| ((d / size) as usize + 1).min(NEAR_MOST);
        let (nx, ny) = (along(w), along(h));
        let mut near = NearLoop {
            sides,
            lo,
            size,
            nx,
            ny,
            squares: vec![Vec::new(); nx * ny],
            band: 1.0,
            bands: Vec::new(),
            low: f64::INFINITY,
            high: f64::NEG_INFINITY,
        };
        for (k, (b, _)) in near.sides.iter().enumerate() {
            let ((i0, j0), (i1, j1)) = (near.square(b.min), near.square(b.max));
            for j in j0..=j1 {
                for i in i0..=i1 {
                    near.squares[j * nx + i].push(k as u32);
                }
            }
        }
        let ring = lp.polyline(INSIDE_TOL);
        for p in ring.iter() {
            (near.low, near.high) = (near.low.min(p.y), near.high.max(p.y));
        }
        let n = ring.len().clamp(1, 4 * NEAR_MOST);
        let band = (near.high - near.low) / n as f64;
        near.band = if band.is_finite() && band > 0.0 { band } else { 1.0 };
        near.bands = vec![Vec::new(); n];
        for (a, b) in ring.edges() {
            for k in near.in_band(a.y.min(b.y))..=near.in_band(a.y.max(b.y)) {
                near.bands[k].push([*a, *b]);
            }
        }
        near
    }

    /// The square `p` is in, or the nearest one.
    fn square(&self, p: Vec2) -> (usize, usize) {
        let at = |v: f64, n: usize| ((v.max(0.0) / self.size) as usize).min(n - 1);
        (at(p.x - self.lo.x, self.nx), at(p.y - self.lo.y, self.ny))
    }

    fn in_band(&self, y: f64) -> usize {
        (((y - self.low).max(0.0) / self.band) as usize).min(self.bands.len().max(1) - 1)
    }

    /// How far `p` is from the loop's nearest side.
    fn distance(&self, p: Vec2) -> f64 {
        let (ci, cj) = self.square(p);
        let mut best = f64::INFINITY;
        for k in 0..self.nx.max(self.ny) {
            // The squares `k` out: a side in none of those so far is at least `k - 1` widths off.
            if best + BOX_SLACK < (k as f64 - 1.0) * self.size {
                break;
            }
            let (i0, i1, j0, j1) = (ci.checked_sub(k), ci + k, cj.checked_sub(k), cj + k);
            for j in j0.unwrap_or(0)..=j1.min(self.ny - 1) {
                let whole = Some(j) == j0 || j == j1;
                let ends = [i0, Some(i1).filter(|&i| i < self.nx && k > 0)];
                let row = if whole { i0.unwrap_or(0)..i1.min(self.nx - 1) + 1 } else { 0..0 };
                for i in row.chain(ends.into_iter().flatten().filter(|_| !whole)) {
                    for &s in &self.squares[j * self.nx + i] {
                        let (b, seg) = &self.sides[s as usize];
                        let (dx, dy) = ((b.min.x - p.x).max(p.x - b.max.x).max(0.0), (b.min.y - p.y).max(p.y - b.max.y).max(0.0));
                        let most = best + BOX_SLACK;
                        if dx * dx + dy * dy <= most * most {
                            best = best.min(seg.distance_to(p));
                        }
                    }
                }
            }
        }
        best
    }

    /// Whether `p` is inside the loop ([`solidcraft_math::Ring::contains`], of the sides at its height).
    fn contains(&self, p: Vec2) -> bool {
        if !(p.y >= self.low && p.y <= self.high) {
            return false;
        }
        let crosses = |&&[a, b]: &&[Vec2; 2]| (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
        self.bands.get(self.in_band(p.y)).is_some_and(|band| band.iter().filter(crosses).count() % 2 == 1)
    }
}

/// `f` on a grid over the piece as it stands, and the widest wall-to-island gap seen.
struct Grid<'a> {
    piece: &'a Region2,
    outer: NearLoop,
    holes: Vec<NearLoop>,
    ends: Ends,
    origin: Vec2,
    cell: f64,
    nx: usize,
    ny: usize,
    raw: Vec<f64>,
    widest: f64,
    /// The nodes on the floor between wall and islands.
    free: Vec<bool>,
    /// How far each is from the nearer of wall and island (smoothing fades in over it).
    clear: Vec<f64>,
    /// The sides of the wall and the islands ([`level`]).
    wall_sides: std::sync::OnceLock<Sides>,
}

/// `f` over the piece, smoothed or not: the grid, once worked out, serves every try at the passes.
struct Field<'a> {
    grid: &'a Grid<'a>,
    /// The grid's values smoothed: `f` between nodes is read off them, not the exact sides.
    smoothed: Option<Vec<f64>>,
    /// The least and the most of `f` at the corners of each block of [`BLOCK`] by [`BLOCK`] cells, row
    /// by row: a level is looked for only in the blocks it runs through.
    spans: Vec<(f64, f64)>,
}

/// The cells along a side of a block of [`Field::spans`].
const BLOCK: usize = 16;

impl<'a> std::ops::Deref for Field<'a> {
    type Target = Grid<'a>;
    fn deref(&self) -> &Grid<'a> {
        self.grid
    }
}

impl<'a> Grid<'a> {
    fn new(piece: &'a Region2, ends: &Ends, s: f64, stop: Stop) -> Result<Option<Grid<'a>>, ToolpathError> {
        let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for seg in &piece.outer.segs {
            let b = seg.bounds();
            lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
            hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
        }
        if !(lo.x.is_finite() && lo.y.is_finite() && hi.x.is_finite() && hi.y.is_finite()) {
            return Ok(None);
        }
        let (w, h) = (hi.x - lo.x, hi.y - lo.y);
        let mut cell = CELL_SHARE * s;
        // Two cells of margin each way, outside the outer loop, so no level set reaches the edge.
        let nodes = |c: f64| ((w / c).ceil() as usize + 5) * ((h / c).ceil() as usize + 5);
        while nodes(cell) > MAX_NODES {
            cell *= 1.5;
        }
        let origin = Vec2::new(lo.x - 2.0 * cell, lo.y - 2.0 * cell);
        let outer = NearLoop::new(&piece.outer);
        let holes: Vec<NearLoop> = piece.holes.iter().map(NearLoop::new).collect();
        let (nx, ny) = ((w / cell).ceil() as usize + 5, (h / cell).ceil() as usize + 5);
        let mut raw = vec![0.0; nx * ny];
        let mut widest: f64 = 0.0;
        let mut free = vec![false; nx * ny];
        let mut clear = vec![0.0; nx * ny];
        for j in 0..ny {
            stop.check()?;
            for i in 0..nx {
                let p = Vec2::new(origin.x + i as f64 * cell, origin.y + j as f64 * cell);
                let (v, gap) = value(ends, &outer, &holes, p);
                raw[j * nx + i] = v;
                if let Some(g) = gap {
                    widest = widest.max(g);
                    free[j * nx + i] = true;
                    clear[j * nx + i] = (v * g).min(g - v * g).max(0.0);
                }
            }
        }
        if widest <= 0.0 {
            return Ok(None);
        }
        Ok(Some(Grid {
            piece,
            outer,
            holes,
            ends: ends.clone(),
            origin,
            cell,
            nx,
            ny,
            raw,
            widest,
            free,
            clear,
            wall_sides: std::sync::OnceLock::new(),
        }))
    }

    /// The grid's width and height.
    fn span(&self) -> Vec2 {
        Vec2::new((self.nx - 1) as f64 * self.cell, (self.ny - 1) as f64 * self.cell)
    }

    fn node(&self, i: usize, j: usize) -> Vec2 {
        Vec2::new(self.origin.x + i as f64 * self.cell, self.origin.y + j as f64 * self.cell)
    }
}

impl<'a> Field<'a> {
    fn new(grid: &'a Grid<'a>, smooth: f64, stop: Stop) -> Result<Field<'a>, ToolpathError> {
        if !(smooth > 0.0 && smooth.is_finite()) {
            return Ok(Field { grid, smoothed: None, spans: spans_of(&grid.raw, grid.nx, grid.ny) });
        }
        let mut values = grid.raw.clone();
        smoothen(&mut values, &grid.free, grid.nx, grid.ny, smooth / grid.cell, stop)?;
        // Next to the wall and the islands the levels follow them as before (the first pass
        // within the stepover of the wall's corners, the last of the island's); the bends
        // round off from a smoothing radius out.
        for (((v, raw), clear), free) in values.iter_mut().zip(&grid.raw).zip(&grid.clear).zip(&grid.free) {
            if *free {
                let w = (clear / (SMOOTH_FADE * smooth)).clamp(0.0, 1.0);
                *v = raw + (*v - raw) * w;
            }
        }
        let spans = spans_of(&values, grid.nx, grid.ny);
        Ok(Field { grid, smoothed: Some(values), spans })
    }

    /// Whether the level `t` can run through a cell of block column `bi` in cell row `j`.
    fn may_hold(&self, bi: usize, j: usize, t: f64) -> bool {
        let across = (self.nx - 1).div_ceil(BLOCK);
        self.spans.get(j / BLOCK * across + bi).is_none_or(|(least, most)| *least <= t && *most > t)
    }

    /// `f` at `p`.
    fn value(&self, p: Vec2) -> f64 {
        if self.smoothed.is_none() {
            return value(&self.ends, &self.outer, &self.holes, p).0;
        }
        // Bilinear between the four nodes round `p`.
        let u = ((p.x - self.origin.x) / self.cell).clamp(0.0, (self.nx - 1) as f64);
        let v = ((p.y - self.origin.y) / self.cell).clamp(0.0, (self.ny - 1) as f64);
        let (i, j) = ((u.floor() as usize).min(self.nx - 2), (v.floor() as usize).min(self.ny - 2));
        let (fu, fv) = (u - i as f64, v - j as f64);
        let a = self.at(i, j) * (1.0 - fu) + self.at(i + 1, j) * fu;
        let b = self.at(i, j + 1) * (1.0 - fu) + self.at(i + 1, j + 1) * fu;
        a * (1.0 - fv) + b * fv
    }

    fn at(&self, i: usize, j: usize) -> f64 {
        self.smoothed.as_ref().unwrap_or(&self.raw)[j * self.nx + i]
    }
}

/// [`Field::spans`] of `values` on a grid of `nx` by `ny` nodes. A block with
/// a value that is no number is always looked through.
fn spans_of(values: &[f64], nx: usize, ny: usize) -> Vec<(f64, f64)> {
    let mut spans = Vec::new();
    for j in (0..ny.saturating_sub(1)).step_by(BLOCK) {
        for i in (0..nx.saturating_sub(1)).step_by(BLOCK) {
            let (mut least, mut most) = (f64::INFINITY, f64::NEG_INFINITY);
            for row in j..=(j + BLOCK).min(ny - 1) {
                for v in values.get(row * nx + i..=row * nx + (i + BLOCK).min(nx - 1)).unwrap_or(&[]) {
                    if v.is_nan() {
                        (least, most) = (f64::NEG_INFINITY, f64::INFINITY);
                    }
                    least = least.min(*v);
                    most = most.max(*v);
                }
            }
            spans.push((least, most));
        }
    }
    spans
}

/// The blend's field is smoothed over this many corner-rounding radii ([`blend_from_edge`]):
/// enough that the folds where wall corners and islands pull at once bend round (picture runs
/// 2026-12-11: 2 left visible kinks, 6 none).
const SMOOTH_ROUNDS: f64 = 6.0;

/// The smoothing fades in over this many smoothing radii from the wall and the islands: faster,
/// and the rounder passes just inside a stock corner take a bite past the engagement limit there
/// (picture runs 2026-12-11: 1 gave a warning at every stock corner, 2 none).
const SMOOTH_FADE: f64 = 2.0;

/// Most smoothing sweeps over the grid (nodes times sweeps), so a big piece stays quick.
const MAX_SMOOTH_WORK: f64 = 2.0e8;

/// The free nodes (on the floor between wall and islands) relaxed toward the mean of their four
/// neighbours, the rest held: heat spreading for about `radius` cells, so the field's folds
/// round off over that radius while the wall's and islands' levels stay where they are.
fn smoothen(values: &mut [f64], free: &[bool], nx: usize, ny: usize, radius: f64, stop: Stop) -> Result<(), ToolpathError> {
    // Jacobi sweeps spread a fold over about sqrt(sweeps) cells.
    let want = (radius * radius).ceil().max(1.0);
    let sweeps = want.min(MAX_SMOOTH_WORK / (nx * ny).max(1) as f64) as usize;
    // The held nodes read as the wall's 0 and the islands' 1 while smoothing (their own values
    // run on in millimetres past the loops, which would drag the floor's levels outward).
    let held: Vec<f64> = values.to_vec();
    for (v, &f) in values.iter_mut().zip(free) {
        if !f {
            *v = v.clamp(0.0, 1.0);
        }
    }
    let mut next = values.to_vec();
    for _ in 0..sweeps {
        stop.check()?;
        for j in 1..ny.saturating_sub(1) {
            for i in 1..nx - 1 {
                let k = j * nx + i;
                if free[k] {
                    next[k] = 0.25 * (values[k - 1] + values[k + 1] + values[k - nx] + values[k + nx]);
                }
            }
        }
        values.copy_from_slice(&next);
    }
    for ((v, &f), h) in values.iter_mut().zip(free).zip(held) {
        if !f {
            *v = h;
        }
    }
    Ok(())
}

/// `f` at `p` (below 0 outside the outer loop, above 1 inside an island, continuous across both)
/// and, inside the piece, the wall-to-island gap `dO + dI` there.
fn value(ends: &Ends, outer: &NearLoop, holes: &[NearLoop], p: Vec2) -> (f64, Option<f64>) {
    // Beyond a loop the run is to: above every level; beyond one it is from: below.
    let past = |to: bool, d: f64| if to { 1.0 + d } else { -d };
    let d_out = outer.distance(p);
    if !outer.contains(p) {
        return (past(ends.to_outer, d_out), None);
    }
    let (mut d_from, mut d_to) = if ends.to_outer { (f64::INFINITY, d_out) } else { (d_out, f64::INFINITY) };
    for (k, hole) in holes.iter().enumerate() {
        let to = ends.to_holes.get(k).copied().unwrap_or(true);
        let d = hole.distance(p);
        if hole.contains(p) {
            return (past(to, d), None);
        }
        if to {
            d_to = d_to.min(d);
        } else {
            d_from = d_from.min(d);
        }
    }
    let gap = d_from + d_to;
    if !(gap > 0.0 && gap.is_finite()) {
        return (0.0, None);
    }
    (d_from / gap, Some(gap))
}

/// The level set `set` ([`level_set`]) with its corners bent `round`, as loops, each proved inside the piece: no side of it
/// crosses or touches the wall's loop or an island's, and a corner of it lies on the floor, so
/// the whole loop does; every island lies inside the loops round the islands. `None` when a loop
/// leaves the piece or an island is left out.
fn level(piece: &Region2, field: &Field, set: &[Loop2], round: f64, stop: Stop) -> Result<Option<Vec<Loop2>>, ToolpathError> {
    stop.check()?;
    let outer_ccw = piece.outer.is_ccw();
    let mut loops = set.to_vec();
    if round > 0.0 {
        let mut out = Vec::new();
        for lp in set {
            match smoothed_loop(lp, round) {
                Some(r) => out.extend(r),
                None => return Ok(None),
            }
        }
        loops = out;
    }
    if loops.is_empty() {
        return Ok(None);
    }
    let walls = field
        .wall_sides
        .get_or_init(|| Sides::new(field, field.cell.max(1e-3) * 8.0, std::iter::once(&piece.outer).chain(piece.holes.iter()).map(|lp| (0, lp))));
    let on_floor = |q: Vec2| piece.outer.contains(q) && !piece.holes.iter().any(|hole| hole.contains(q));
    for lp in &loops {
        let Some(first) = lp.segs.first() else { return Ok(None) };
        if !on_floor(first.start()) {
            return Ok(None);
        }
        for seg in &lp.segs {
            let (p, q) = (seg.start(), seg.end());
            if walls.along(p, q).any(|(_, w)| line_hits_seg(p, q, w)) {
                return Ok(None);
            }
        }
    }
    // Higher `f` on each loop's left: a loop round the islands turns as the outer loop does, one
    // round a low point the other way. Each island inside an odd number of the former.
    for hole in piece.holes.iter().filter(|_| field.ends.plain()) {
        let Some(at) = hole.segs.first().map(|s| s.start()) else { continue };
        let inside = loops.iter().filter(|lp| lp.is_ccw() == outer_ccw && lp.contains(at)).count();
        if inside % 2 == 0 {
            return Ok(None);
        }
    }
    Ok(Some(loops))
}

/// `lp` bent round: its points, taken evenly along it, each moved to the Gaussian-weighted mean
/// of its neighbours over `sigma` (mm) of its length, so every kink and corner turns into a
/// curve about `sigma` round. The result is checked by the caller like any level.
fn smoothed_loop(lp: &Loop2, sigma: f64) -> Option<Vec<Loop2>> {
    if !(sigma.is_finite() && sigma > 0.0) {
        return None;
    }
    let raw: Vec<Vec2> = lp.polyline(THIN_TOL).iter().copied().collect();
    let total: f64 = (0..raw.len()).map(|i| raw[i].dist(raw[(i + 1) % raw.len()])).sum();
    let d = (sigma / 3.0).max(0.02);
    let n = (total / d).round() as usize;
    if raw.len() < 3 || !(12..=200_000).contains(&n) {
        return None;
    }
    // Even resampling.
    let step = total / n as f64;
    let mut even = Vec::with_capacity(n);
    let (mut i, mut seg_start) = (0usize, 0.0);
    for k in 0..n {
        let want = k as f64 * step;
        loop {
            let (a, b) = (raw[i % raw.len()], raw[(i + 1) % raw.len()]);
            let len = a.dist(b);
            if want <= seg_start + len || i >= 2 * raw.len() {
                let u = if len > 0.0 { ((want - seg_start) / len).clamp(0.0, 1.0) } else { 0.0 };
                even.push(a + (b - a) * u);
                break;
            }
            seg_start += len;
            i += 1;
        }
    }
    let half = ((3.0 * sigma / step).ceil() as usize).min(n / 2 - 1).max(1);
    let weights: Vec<f64> = (0..=half).map(|j| (-0.5 * (j as f64 * step / sigma).powi(2)).exp()).collect();
    let wsum: f64 = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
    let pts: Vec<Vec2> = (0..n)
        .map(|k| {
            let mut acc = even[k] * weights[0];
            for (j, w) in weights.iter().enumerate().skip(1) {
                acc += (even[(k + j) % n] + even[(k + n - j) % n]) * *w;
            }
            acc * (1.0 / wsum)
        })
        .collect();
    let pts = thinned(&pts, THIN_TOL);
    let m = pts.len();
    if m < 3 {
        return None;
    }
    Some(vec![Loop2 { segs: (0..m).map(|i| Seg2::Line { a: pts[i], b: pts[(i + 1) % m] }).collect() }])
}

/// Every side of `loops` in buckets `size` wide over the field's grid: a side within `size` of a
/// point is in the point's bucket or one next to it.
struct Sides {
    origin: Vec2,
    size: f64,
    nx: usize,
    ny: usize,
    /// Per bucket, its last side in `sides`, counted from 1; 0 for none. A pass's loops fill few of
    /// the buckets, and thousands of passes are asked about: an empty one costs nothing here.
    last: Vec<u32>,
    /// Each side with the one before it in its bucket, as in `last`.
    sides: Vec<(u32, (usize, Seg2))>,
}

impl Sides {
    fn new<'l>(field: &Field, size: f64, loops: impl Iterator<Item = (usize, &'l Loop2)>) -> Sides {
        let span = field.span();
        let (nx, ny) = (((span.x / size).ceil() as usize + 1).min(4096), ((span.y / size).ceil() as usize + 1).min(4096));
        let size = size.max(span.x / (nx - 1).max(1) as f64).max(span.y / (ny - 1).max(1) as f64);
        let mut sides = Sides { origin: field.origin, size, nx, ny, last: vec![0; nx * ny], sides: Vec::new() };
        for (tag, lp) in loops {
            for seg in &lp.segs {
                sides.push(tag, *seg);
            }
        }
        sides
    }

    fn push(&mut self, tag: usize, seg: Seg2) {
        let b = seg.bounds();
        let (i0, j0) = self.cell(b.min);
        let (i1, j1) = self.cell(b.max);
        for j in j0..=j1 {
            for i in i0..=i1 {
                let Ok(at) = u32::try_from(self.sides.len() + 1) else { return };
                let before = std::mem::replace(&mut self.last[j * self.nx + i], at);
                self.sides.push((before, (tag, seg)));
            }
        }
    }

    fn cell(&self, p: Vec2) -> (usize, usize) {
        let at = |v: f64, n: usize| ((v.max(0.0) / self.size) as usize).min(n - 1);
        (at(p.x - self.origin.x, self.nx), at(p.y - self.origin.y, self.ny))
    }

    /// The sides in bucket `k`.
    fn bucket(&self, k: usize) -> impl Iterator<Item = &(usize, Seg2)> {
        let mut at = self.last[k];
        std::iter::from_fn(move || {
            let (before, side) = self.sides.get((at as usize).checked_sub(1)?)?;
            at = *before;
            Some(side)
        })
    }

    /// The sides in `p`'s bucket and those next to it.
    fn around(&self, p: Vec2) -> impl Iterator<Item = &(usize, Seg2)> {
        let (ci, cj) = self.cell(p);
        let (nx, ny) = (self.nx, self.ny);
        (cj.saturating_sub(1)..=(cj + 1).min(ny - 1))
            .flat_map(move |y| (ci.saturating_sub(1)..=(ci + 1).min(nx - 1)).map(move |x| y * nx + x))
            .flat_map(|k| self.bucket(k))
    }

    /// The sides in every bucket the box of `p`-`q` meets, and those next to them.
    fn along(&self, p: Vec2, q: Vec2) -> impl Iterator<Item = &(usize, Seg2)> {
        let (i0, j0) = self.cell(Vec2::new(p.x.min(q.x), p.y.min(q.y)));
        let (i1, j1) = self.cell(Vec2::new(p.x.max(q.x), p.y.max(q.y)));
        let nx = self.nx;
        (j0.saturating_sub(1)..=(j1 + 1).min(self.ny - 1))
            .flat_map(move |y| (i0.saturating_sub(1)..=(i1 + 1).min(nx - 1)).map(move |x| y * nx + x))
            .flat_map(|k| self.bucket(k))
    }

    /// Whether a side lies within `d` (no more than the bucket size) of `p`.
    fn near(&self, p: Vec2, d: f64) -> bool {
        self.around(p).any(|(_, seg)| seg.distance_to(p) <= d)
    }

    /// [`Self::near`], the side in `held` asked before the others and the one found kept there: for
    /// points that come one beside another. How far that side is from `p`, when one lies within `d`:
    /// every point nearer `p` than what that leaves of `d` has it within `d` too.
    fn held_by<'a>(&'a self, p: Vec2, d: f64, held: &mut Option<&'a Seg2>) -> Option<f64> {
        if let Some(far) = held.map(|seg| seg.distance_to(p)).filter(|far| *far <= d) {
            return Some(far);
        }
        let found = self.around(p).map(|(_, seg)| (seg, seg.distance_to(p))).find(|(_, far)| *far <= d);
        *held = found.map(|(seg, _)| seg);
        found.map(|(_, far)| far)
    }
}

/// How many of the points that come next, `step` apart in a row, are surely no farther than `room`.
fn sure_steps(room: f64, step: f64) -> usize {
    ((room - 1e-9) / step.max(1e-9)).max(0.0) as usize
}

/// Whether every point of `a` lies within `s` of `b`: samples along `a` at most `h` apart, each
/// within `s - h/2` of `b` (a point between two samples is within `h/2` of one).
fn within(field: &Field, a: &[Loop2], b: &[Loop2], s: f64, h: f64) -> bool {
    let sides = Sides::new(field, s, b.iter().map(|lp| (0, lp)));
    let need = s - 0.5 * h;
    // A sample's nearest side is mostly the one before's: it is asked first.
    let mut held: Option<&Seg2> = None;
    a.iter().flat_map(|lp| lp.segs.iter()).all(|seg| {
        let n = (seg.length() / h).ceil().max(1.0) as usize;
        let step = seg.length() / n as f64;
        let mut i = 0;
        while i <= n {
            let Some(far) = sides.held_by(seg.point_at(i as f64 / n as f64), need, &mut held) else { return false };
            i += 1 + sure_steps(need - far, step);
        }
        true
    })
}

/// Whether a side of `b` crosses a side of `a`.
fn loops_cross(field: &Field, a: &[Loop2], b: &[Loop2], s: f64) -> bool {
    let sides = Sides::new(field, s, a.iter().map(|lp| (0, lp)));
    b.iter().flat_map(|lp| lp.segs.iter()).any(|seg| {
        let (p, q) = (seg.start(), seg.end());
        sides.along(p, q).any(|(_, o)| line_hits_seg(p, q, o))
    })
}

/// Whether two passes' level loops cross (fitted loops of close levels can).
fn passes_cross(field: &Field, levels: &[(f64, Vec<Loop2>)], s: f64, stop: Stop) -> Result<bool, ToolpathError> {
    let inner = levels.len().saturating_sub(1);
    let tagged = || levels.iter().enumerate().take(inner).skip(1).flat_map(|(k, (_, loops))| loops.iter().map(move |lp| (k, lp)));
    let sides = Sides::new(field, s, tagged());
    for (k, lp) in tagged() {
        stop.check()?;
        for seg in &lp.segs {
            let (p, q) = (seg.start(), seg.end());
            let hit = sides.around(p).chain(sides.around(q)).any(|(other, o)| *other != k && line_hits_seg(p, q, o));
            if hit {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The floor (mm², sampled) that no pass is proved to reach, counted up to just over
/// [`LEFTOVER_AREA`]. Every point of the piece must lie
/// within `r` of some pass (the wall's and the islands' loops included). Distance to a set of
/// loops moves no faster than the point does, so a grid sample `q` within `r - h·√2/2` of a pass
/// (`h` the spacing) proves every point of its cell within `r`. A sample outside the piece needs
/// no check: a piece point in its cell is that close to the piece's own edge, which is a pass.
/// No kernel calls: the blended loops have many sides, which the region offsets refuse.
fn cover_left(field: &Field, passes: &[Pass], r: f64, stop: Stop) -> Result<f64, ToolpathError> {
    let h = field.cell.min(0.25 * r);
    let need = r - h * std::f64::consts::FRAC_1_SQRT_2;
    let (lo, nx, ny) = (field.origin, (field.span().x / h).ceil() as usize + 1, (field.span().y / h).ceil() as usize + 1);
    if nx.saturating_mul(ny) > 4 * MAX_NODES {
        return Ok(f64::INFINITY);
    }
    let mut sides = Sides::new(field, r, std::iter::empty());
    // The passes stand a stepover apart, so nearly every point has one much nearer than `r`: that is
    // asked first, among far fewer sides.
    let close = (8.0 * field.cell).min(0.5 * r);
    let mut beside = Sides::new(field, close, std::iter::empty());
    for seg in passes.iter().flat_map(Pass::sides) {
        sides.push(0, *seg);
        beside.push(0, *seg);
    }
    let mut missed = 0usize;
    let mut held: Option<&Seg2> = None;
    for j in 0..ny {
        stop.check()?;
        let mut i = 0;
        while i < nx {
            let q = Vec2::new(lo.x + i as f64 * h, lo.y + j as f64 * h);
            i += 1;
            let far = beside.held_by(q, close.min(need), &mut held).or_else(|| sides.held_by(q, need, &mut held));
            if let Some(far) = far {
                i += sure_steps(need - far, h);
            } else if field.outer.contains(q) && !field.holes.iter().any(|hole| hole.contains(q)) {
                missed += 1;
                // Too much already: the caller asks no more than that.
                if missed as f64 * h * h > LEFTOVER_AREA {
                    return Ok(missed as f64 * h * h);
                }
            }
        }
    }
    Ok(missed as f64 * h * h)
}

/// The closed loops of `f = t` on the grid, each crossing put on the exact `f` by bisection along
/// its cell edge, thinned within [`THIN_TOL`], higher `f` on each loop's left.
fn level_set(field: &Field, t: f64, stop: Stop) -> Result<Vec<Loop2>, ToolpathError> {
    let (nx, ny) = (field.nx, field.ny);
    // Edge keys: horizontal edge (i, j)-(i+1, j) is `2 (j nx + i)`, vertical (i, j)-(i, j+1) is
    // `2 (j nx + i) + 1`.
    let h_edge = |i: usize, j: usize| 2 * (j * nx + i);
    let v_edge = |i: usize, j: usize| 2 * (j * nx + i) + 1;
    let mut next: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut points: std::collections::HashMap<usize, Vec2> = std::collections::HashMap::new();
    let mut crossing = |key: usize, a: (usize, usize), b: (usize, usize)| {
        points.entry(key).or_insert_with(|| refine(field, field.node(a.0, a.1), field.node(b.0, b.1), field.at(a.0, a.1), field.at(b.0, b.1), t));
    };
    for j in 0..ny - 1 {
        stop.check()?;
        for i in (0..nx - 1).step_by(BLOCK).filter(|i| field.may_hold(i / BLOCK, j, t)).flat_map(|i| i..(i + BLOCK).min(nx - 1)) {
            // Corners counter-clockwise from (i, j), and the edges after each.
            let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
            let above: [bool; 4] = corners.map(|(a, b)| field.at(a, b) > t);
            if above.iter().all(|a| *a) || above.iter().all(|a| !*a) {
                continue;
            }
            let edges = [h_edge(i, j), v_edge(i + 1, j), h_edge(i, j + 1), v_edge(i, j)];
            // Crossings in counter-clockwise order round the cell: (edge, going from above to below).
            let mut cs: Vec<(usize, bool)> = Vec::new();
            for (a, &edge) in edges.iter().enumerate() {
                let b = (a + 1) % 4;
                if above[a] != above[b] {
                    crossing(edge, corners[a], corners[b]);
                    cs.push((edge, above[a]));
                }
            }
            // A segment runs from a crossing going out of the higher side to one coming back in,
            // the higher side on its left. At a saddle the cell's middle says which pairs join.
            let middle = || {
                let c = field.node(i, j) + Vec2::new(0.5 * field.cell, 0.5 * field.cell);
                field.value(c) > t
            };
            let m = cs.len();
            if m == 2 {
                let (out_of, into) = if cs[0].1 { (cs[0].0, cs[1].0) } else { (cs[1].0, cs[0].0) };
                next.insert(out_of, into);
            } else if m == 4 {
                let joined_through_middle = middle();
                for q in 0..4 {
                    if cs[q].1 {
                        // Out of the higher side at q: on to the next crossing coming back in
                        // (cutting off the lower corner between) when the higher corners join
                        // through the middle, else back to the one before (cutting off this
                        // higher corner).
                        let to = if joined_through_middle { cs[(q + 1) % 4].0 } else { cs[(q + 3) % 4].0 };
                        next.insert(cs[q].0, to);
                    }
                }
            }
        }
    }
    // Join the segments into loops.
    let mut loops = Vec::new();
    let mut keys: Vec<usize> = next.keys().copied().collect();
    keys.sort_unstable();
    let mut used = std::collections::HashSet::new();
    for start in keys {
        if used.contains(&start) {
            continue;
        }
        let mut pts = Vec::new();
        let mut at = start;
        let closed = loop {
            if !used.insert(at) {
                break at == start;
            }
            let Some(p) = points.get(&at) else { break false };
            pts.push(*p);
            let Some(&to) = next.get(&at) else { break false };
            at = to;
        };
        // Crossings on a grid node meet twice: keep one.
        pts.dedup_by(|b, a| a.dist(*b) < MIN_SIDE);
        while pts.len() > 1 && pts[0].dist(pts[pts.len() - 1]) < MIN_SIDE {
            pts.pop();
        }
        if !closed || pts.len() < 3 {
            continue;
        }
        let thin = thinned(&pts, THIN_TOL);
        if thin.len() < 3 {
            continue;
        }
        let segs: Vec<Seg2> = (0..thin.len()).map(|k| Seg2::Line { a: thin[k], b: thin[(k + 1) % thin.len()] }).collect();
        loops.push(Loop2 { segs });
    }
    Ok(loops)
}

/// The point on `a`-`b` where `f = t`, by regula falsi on the exact `f` (`fa` and `fb` either side).
fn refine(field: &Field, a: Vec2, b: Vec2, fa: f64, fb: f64, t: f64) -> Vec2 {
    // Regula falsi, Illinois style: `f` is smooth along a cell edge, so a few steps put the
    // crossing within REFINE_TOL of the exact level; the bracket keeps it on the edge.
    let (mut lo, mut hi, mut glo, mut ghi) = (0.0_f64, 1.0_f64, fa - t, fb - t);
    let mut side = 0;
    let len = a.dist(b).max(1e-12);
    for _ in 0..60 {
        let mid = if (ghi - glo).abs() > 0.0 { (lo - glo * (hi - lo) / (ghi - glo)).clamp(lo, hi) } else { 0.5 * (lo + hi) };
        let g = field.value(a + (b - a) * mid) - t;
        if g == 0.0 || (hi - lo) * len < REFINE_TOL {
            return a + (b - a) * mid;
        }
        if (g > 0.0) == (glo > 0.0) {
            lo = mid;
            glo = g;
            if side == -1 {
                ghi *= 0.5;
            }
            side = -1;
        } else {
            hi = mid;
            ghi = g;
            if side == 1 {
                glo *= 0.5;
            }
            side = 1;
        }
    }
    a + (b - a) * (0.5 * (lo + hi))
}

/// The closed polygon `pts` with points dropped while every dropped point stays within `tol` of
/// the chord that replaces it (Douglas-Peucker, split at the two points farthest apart).
fn thinned(pts: &[Vec2], tol: f64) -> Vec<Vec2> {
    let n = pts.len();
    let far = (1..n).max_by(|&a, &b| pts[0].dist(pts[a]).total_cmp(&pts[0].dist(pts[b]))).unwrap_or(0);
    if far == 0 {
        return pts.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    let mut work = vec![(0, far), (far, n)];
    while let Some((a, b)) = work.pop() {
        let (pa, pb) = (pts[a], pts[b % n]);
        let mut worst = (0.0, a);
        for (k, p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d = Seg2::Line { a: pa, b: pb }.distance_to(*p);
            if d > worst.0 {
                worst = (d, k);
            }
        }
        if worst.0 > tol {
            keep[worst.1] = true;
            work.push((a, worst.1));
            work.push((worst.1, b));
        }
    }
    pts.iter().zip(keep).filter_map(|(p, k)| k.then_some(*p)).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 94 x 54 tool-centre piece with a round island of radius 13 off its middle, as the pocket
    /// test's 100 x 60 pocket round a boss of radius 10 makes it for a 6 mm tool.
    fn boss_piece() -> Region2 {
        let (a, b, c, d) = (Vec2::new(3.0, 3.0), Vec2::new(97.0, 3.0), Vec2::new(97.0, 57.0), Vec2::new(3.0, 57.0));
        let outer = Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] };
        Region2 { outer, holes: vec![Loop2::circle(Vec2::new(62.0, 28.0), 13.0).reversed()] }
    }

    /// A square ring whose edges have a bump every half mm, none the same (the stock's edge over a vise's
    /// jaws, 2026-12-26), with one round side.
    pub(crate) fn rough_piece() -> Region2 {
        let mut seed = 7u32;
        let mut rough = |half: f64| {
            let n = (4.0 * half) as usize;
            let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| Vec2::new(x, y) * half);
            let mut at: Vec<Vec2> = Vec::new();
            for k in 0..4 {
                let (a, b) = (corners[k], corners[(k + 1) % 4]);
                let out = Vec2::new((b - a).y, -(b - a).x) * (0.5 / half);
                for i in 0..n {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let bump = if i == 0 { 0.0 } else { f64::from((seed >> 16) & 0xff) / 255.0 * 0.4 };
                    at.push(a.lerp(b, i as f64 / n as f64) + out * bump);
                }
            }
            Loop2 { segs: (0..at.len()).map(|i| Seg2::Line { a: at[i], b: at[(i + 1) % at.len()] }).collect() }
        };
        let mut outer = rough(20.0);
        let (a, b) = (outer.segs[0].start(), outer.segs[0].end());
        outer.segs[0] = Seg2::Arc { center: a.lerp(b, 0.5), radius: 0.5 * a.dist(b), start: (a - b).angle(), sweep: std::f64::consts::PI };
        Region2 { outer, holes: vec![rough(9.0).reversed()] }
    }

    #[test]
    fn a_point_is_as_far_from_a_rough_loop_as_from_the_nearest_of_all_its_sides() {
        let piece = rough_piece();
        let loops = [&piece.outer, &piece.holes[0]].map(|lp| (lp, NearLoop::new(lp)));
        for i in 0..90 {
            for j in 0..90 {
                let p = Vec2::new(-24.0 + 0.5371 * f64::from(i), -24.0 + 0.5373 * f64::from(j));
                for (lp, near) in &loops {
                    let all = lp.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                    assert_eq!(near.distance(p), all, "{p:?}");
                    assert_eq!(near.contains(p), lp.contains(p), "{p:?}");
                }
            }
        }
    }

    #[test]
    fn a_level_is_found_whole_though_most_of_the_floor_is_passed_over() {
        let piece = rough_piece();
        let ends = Ends::islands(&piece);
        let grid = Grid::new(&piece, &ends, 0.8, Stop::NEVER).unwrap().unwrap();
        for smooth in [0.0, 1.0] {
            let field = Field::new(&grid, smooth, Stop::NEVER).unwrap();
            let everywhere = Field { grid: &grid, smoothed: field.smoothed.clone(), spans: Vec::new() };
            for t in [0.02, 0.3, 0.71, 0.98] {
                let (quick, whole) = (level_set(&field, t, Stop::NEVER).unwrap(), level_set(&everywhere, t, Stop::NEVER).unwrap());
                assert!(!whole.is_empty());
                assert_eq!(quick, whole, "at {t}");
            }
        }
    }

    #[test]
    fn a_pass_left_out_is_found_missing_and_the_steps_over_sure_points_miss_none() {
        let piece = rough_piece();
        let ends = Ends::islands(&piece);
        let grid = Grid::new(&piece, &ends, 0.8, Stop::NEVER).unwrap().unwrap();
        let field = Field::new(&grid, 0.0, Stop::NEVER).unwrap();
        let r = 1.0;
        let at = |t: f64| Pass { loops: level_set(&field, t, Stop::NEVER).unwrap(), ..Pass::default() };
        let all: Vec<Pass> = (0..=12).map(|k| at((0.01 + f64::from(k) / 12.0).min(0.99))).collect();
        assert_eq!(cover_left(&field, &all, r, Stop::NEVER).unwrap(), 0.0);
        let gap: Vec<Pass> = (0..=12).filter(|k| !(5..8).contains(k)).map(|k| at((0.01 + f64::from(k) / 12.0).min(0.99))).collect();
        assert!(cover_left(&field, &gap, r, Stop::NEVER).unwrap() > LEFTOVER_AREA);
        // Whether one level is within a distance of the next, against every side of it.
        let (a, b) = (at(0.4).loops, at(0.5).loops);
        let far = |q: Vec2| b.iter().flat_map(|lp| &lp.segs).map(|s| s.distance_to(q)).fold(f64::INFINITY, f64::min);
        let widest = a.iter().flat_map(|lp| &lp.segs).flat_map(|s| (0..=20).map(|i| s.point_at(f64::from(i) / 20.0))).map(far).fold(0.0, f64::max);
        let h = 0.05;
        assert!(within(&field, &a, &b, widest + h, h));
        assert!(!within(&field, &a, &b, widest - h, h));
    }

    #[test]
    fn every_pass_is_within_the_stepover_of_what_was_cut_before_it() {
        // Checked by brute force here, apart from the bucketed checks the blend makes: in cutting
        // order (one pass in from the island out to the wall, the island's loop last), each side
        // of a pass after the first, sampled every 0.05 mm, within the stepover of a side cut
        // before it.
        let s = 2.4;
        let made = passes(&boss_piece(), 3.0, s, 0.0, 0.0, 0.0, Stop::NEVER).unwrap().unwrap();
        let last = made.len() - 1;
        let order: Vec<usize> = (0..last).rev().chain([last]).collect();
        let mut cut: Vec<Seg2> = Vec::new();
        for (n, &k) in order.iter().enumerate() {
            let pass = &made[k];
            if n > 0 {
                for seg in pass.sides() {
                    let m = (seg.length() / 0.05).ceil().max(1.0) as usize;
                    for i in 0..=m {
                        let q = seg.point_at(i as f64 / m as f64);
                        let d = cut.iter().map(|c| c.distance_to(q)).fold(f64::INFINITY, f64::min);
                        assert!(d <= s + 1e-9, "pass {k}: {q:?} stands {d:.3} off the floor cut before it");
                    }
                }
            }
            cut.extend(pass.sides().copied());
        }
    }
}
