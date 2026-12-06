//! Steep and shallow's edge band, shown to George as "Blend" (plan `cam-plan/Plan - Steep and
//! shallow scallop band (2026-12-06).md`, Verify Vera's checks). George, 2026-12-06: "I would like
//! for the first few passes in radiuses when you're using a shallow with a parallel to do a
//! scallop, and then finish the main surface with a parallel."
//!
//! **Distance from the edge.** `d` at each corner of a grid finer than the split's is the exact
//! flat distance to the nearest steep cell (fillets, chamfers, walls: George's priority). It is
//! measured to the cells' squares themselves, so it has no error of its own; the outer boundary
//! does not start a band.
//!
//! **Loops.** Pass `k` is the level set `d = e + k·(w − 2δ)` read by marching squares, with the
//! side nearer the edge on the left (so the uncut side, away from the edge, is on the right: the
//! cutter climbs). `e` is half a split cell, so the first loop is off the cells' staircase; `δ`
//! (half the band cell, the drift inside a cell, half the tolerance) keeps neighbouring loops at
//! most `w` apart once read and fitted. Closed loops are fitted with lines and arcs within half
//! the tolerance (taking out the staircase, which would leave marks). Every loop is then clipped
//! to the shallow area and the boundary: a loop the boundary cuts becomes open runs.
//!
//! **Where the parallel passes go** is decided from the drawn runs, not from levels: a point is
//! in `P` when it is farther than `w/2` from every run, and a parallel pass is kept wherever a
//! point of `P` lies within `w/2` of it across the pass. So every point of the shallow area is
//! within `w/2` of a run or of a pass, wherever the band ends early. [`Band::covered`] checks it
//! after the fact.
//!
//! This only places passes in XY. Heights, every move's proof, links and the last check are the
//! shallow side's as before, so a badly placed loop costs finish, never a gouge.

use cad_values::Seg2;

use crate::outline::fit_band;
use crate::parallel;
use crate::steep::Split;
use crate::{Stop, SurfaceError};

/// A band along the steep edges of each shallow area, `width` mm wide (the operation's share
/// times the tool's diameter), finished before the parallel passes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeBand {
    /// The band's width, mm (flat, from the edge of the steep part).
    pub width: f64,
    /// The tool's diameter, mm: parallel pieces shorter than `max(D/2, 2w)` are left out where
    /// other passes cover their ground (George: no micro moves).
    pub tool_diameter: f64,
}

/// Most corners of the band's distance grid (memory bound); a coarser cell is taken to fit.
pub const MAX_BAND_CORNERS: usize = 4_000_000;

/// The band's passes in XY and what the parallel side needs to know about them.
pub(crate) struct Band {
    /// Runs in cutting order; a run whose last point is its first is a closed loop.
    pub(crate) runs: Vec<Vec<[f64; 2]>>,
    /// The band grid's cell.
    pub(crate) cell: f64,
    /// Every run's pieces, for distances.
    pub(crate) index: SegIndex,
    /// Parallel pieces shorter than this are taken out where other passes cover their ground.
    pub(crate) min_run: f64,
}

/// What [`plan`] gives: the band, or the reason none was made.
pub(crate) enum Planned {
    Band(Band),
    /// The area is too big for a grid fine enough to keep the loops `w` apart: no band.
    TooCoarse,
}

/// Segments in buckets for distances within a radius.
pub(crate) struct SegIndex {
    origin: [f64; 2],
    size: f64,
    nx: usize,
    ny: usize,
    buckets: Vec<Vec<u32>>,
    segs: Vec<([f64; 2], [f64; 2], u32)>,
}

impl SegIndex {
    pub(crate) fn new(min: [f64; 2], max: [f64; 2], size: f64) -> Self {
        let size = size.max(1e-3);
        let nx = (((max[0] - min[0]) / size).ceil() as usize + 1).min(4096);
        let ny = (((max[1] - min[1]) / size).ceil() as usize + 1).min(4096);
        let size = size.max((max[0] - min[0]) / (nx - 1).max(1) as f64).max((max[1] - min[1]) / (ny - 1).max(1) as f64);
        SegIndex { origin: min, size, nx, ny, buckets: vec![Vec::new(); nx * ny], segs: Vec::new() }
    }
    fn bucket(&self, p: [f64; 2]) -> (usize, usize) {
        let i = ((p[0] - self.origin[0]) / self.size).floor().clamp(0.0, (self.nx - 1) as f64) as usize;
        let j = ((p[1] - self.origin[1]) / self.size).floor().clamp(0.0, (self.ny - 1) as f64) as usize;
        (i, j)
    }
    /// Adds the polyline `pts` as pieces owned by `owner`.
    pub(crate) fn add(&mut self, pts: &[[f64; 2]], owner: u32) {
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let k = self.segs.len() as u32;
            self.segs.push((a, b, owner));
            let (i0, j0) = self.bucket([a[0].min(b[0]), a[1].min(b[1])]);
            let (i1, j1) = self.bucket([a[0].max(b[0]), a[1].max(b[1])]);
            for i in i0..=i1 {
                for j in j0..=j1 {
                    self.buckets[i * self.ny + j].push(k);
                }
            }
        }
    }
    /// The distance from `p` to the nearest piece not skipped, when at most `r`; else infinity.
    pub(crate) fn near(&self, p: [f64; 2], r: f64, skip: &dyn Fn(u32) -> bool) -> f64 {
        let (i0, j0) = self.bucket([p[0] - r, p[1] - r]);
        let (i1, j1) = self.bucket([p[0] + r, p[1] + r]);
        let mut best = f64::INFINITY;
        for i in i0..=i1 {
            for j in j0..=j1 {
                for &k in &self.buckets[i * self.ny + j] {
                    let (a, b, owner) = self.segs[k as usize];
                    if skip(owner) {
                        continue;
                    }
                    best = best.min(to_segment(p, a, b));
                }
            }
        }
        if best <= r { best } else { f64::INFINITY }
    }
}

/// Distance from `p` to the segment `a`-`b`.
pub(crate) fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// The band for the split `sp` inside `region`: `w` the shallow stepover, `tol` the tolerance,
/// `climb` whether the uncut side goes on the right (else the left).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan(
    region: &[Vec<[f64; 2]>],
    sp: &Split,
    band: &EdgeBand,
    w: f64,
    tol: f64,
    climb: bool,
    stop: Stop,
) -> Result<Planned, SurfaceError> {
    for (name, v) in [("edge band width", band.width), ("tool diameter", band.tool_diameter)] {
        if !(v.is_finite() && v >= 0.0) {
            return Err(SurfaceError::Parameter { name, value: v });
        }
    }
    let span = [sp.n as f64 * sp.cell, sp.m as f64 * sp.cell];
    // The cell that keeps δ at most w/4, so the loops are drawn at least w/2 apart.
    let mut cb = sp.cell.min((0.5 * w - tol) / (1.0 + std::f64::consts::SQRT_2));
    if !(cb > 0.0) {
        return Ok(Planned::TooCoarse);
    }
    while ((span[0] / cb).ceil() + 1.0) * ((span[1] / cb).ceil() + 1.0) > MAX_BAND_CORNERS as f64 {
        cb *= 1.25;
    }
    let delta = 0.5 * cb * (1.0 + std::f64::consts::SQRT_2) + 0.5 * tol;
    let step = w - 2.0 * delta;
    if !(step >= 0.25 * w) {
        return Ok(Planned::TooCoarse);
    }
    let e = 0.5 * sp.cell;
    let count = ((band.width / step).ceil() as usize).max(1);
    let levels: Vec<f64> = (0..count).map(|k| e + k as f64 * step).collect();
    let reach = levels.last().copied().unwrap_or(e) + 2.0 * cb + sp.cell;
    let nb = ((span[0] / cb).ceil() as usize).max(1);
    let mb = ((span[1] / cb).ceil() as usize).max(1);
    let corner = |i: usize, j: usize| [sp.origin[0] + i as f64 * cb, sp.origin[1] + j as f64 * cb];

    // The steep part's edge, smoothed: the outline of the steep cells (read through the cells'
    // middles, so its corners are cut) fitted with lines and arcs within a cell. The cells
    // themselves are a staircase, and loops measured from a staircase wave with it (the first
    // pictures for George showed it). `d` is the exact distance to that edge, zero in a steep
    // cell. Only where passes go depends on it: coverage rests on the drawn runs.
    let edge = steep_edge(sp, tol);
    let mut d = vec![f64::INFINITY; (nb + 1) * (mb + 1)];
    for a in 0..=nb {
        stop.check()?;
        for b in 0..=mb {
            let p = corner(a, b);
            let k = a * (mb + 1) + b;
            d[k] = if sp.index_of(p).is_some_and(|c| !sp.shallow[c]) { 0.0 } else { edge.near(p, reach, &|_| false) };
        }
    }

    // Each level's loops, fitted, clipped to the shallow area and the boundary, oriented.
    let mut by_level: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
    for &level in &levels {
        stop.check()?;
        let mut runs = Vec::new();
        for (pts, closed) in contours(&d, nb, mb, level, &corner) {
            let line = if closed && pts.len() >= 3 { sampled(&fit_band(&pts, 0.5 * tol, 0.5 * tol).segs, tol) } else { pts };
            let line = if closed { closed_up(line) } else { line };
            for mut run in clip(region, sp, &densified(&line, cb), closed) {
                if !climb {
                    run.reverse();
                }
                if length(&run) > tol {
                    runs.push(run);
                }
            }
        }
        by_level.push(runs);
    }

    // Edge inwards, level by level; in a level the next run is the one starting nearest.
    let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut at: Option<[f64; 2]> = None;
    for mut level in by_level {
        while !level.is_empty() {
            let pick = |run: &Vec<[f64; 2]>| at.map_or(0.0, |p| start_distance(run, p));
            let Some(k) = (0..level.len()).min_by(|&x, &y| pick(&level[x]).total_cmp(&pick(&level[y]))) else { break };
            let mut run = level.swap_remove(k);
            if let Some(p) = at
                && is_closed(&run)
            {
                run = rotated_to(run, p);
            }
            at = run.last().copied();
            runs.push(run);
        }
    }

    let max = [sp.origin[0] + span[0], sp.origin[1] + span[1]];
    let mut index = SegIndex::new(sp.origin, max, w);
    for (k, run) in runs.iter().enumerate() {
        index.add(run, k as u32);
    }
    let min_run = (0.5 * band.tool_diameter).max(2.0 * w);
    Ok(Planned::Band(Band { runs, cell: cb, index, min_run }))
}

impl Band {
    /// Whether a parallel pass may cut at `q` (pass direction `dir`, unit): some point across the
    /// pass within `w/2` of `q` is farther than `w/2` from every run (in `P`), so this pass is the
    /// nearest cover for it.
    pub(crate) fn parallel_at(&self, q: [f64; 2], dir: [f64; 2], w: f64) -> bool {
        if self.runs.is_empty() {
            return true;
        }
        let n = [-dir[1], dir[0]];
        let half = 0.5 * w;
        let k = (half / self.cell).ceil().max(1.0) as i32;
        (-k..=k).any(|i| {
            let t = half * i as f64 / k as f64;
            let p = [q[0] + t * n[0], q[1] + t * n[1]];
            self.index.near(p, half, &|_| false) > half
        })
    }
}

/// The steep cells' outline as fitted polylines, in an index for distances.
fn steep_edge(sp: &Split, tol: f64) -> SegIndex {
    // The mask at the cells' middles, with a ring of shallow round it so every outline closes.
    let (n, m) = (sp.n + 2, sp.m + 2);
    let mut v = vec![0.0; (n + 1) * (m + 1)];
    for i in 0..sp.n {
        for j in 0..sp.m {
            if !sp.shallow[i * sp.m + j] {
                v[(i + 1) * (m + 1) + j + 1] = 1.0;
            }
        }
    }
    let middle = |i: usize, j: usize| [sp.origin[0] + (i as f64 - 0.5) * sp.cell, sp.origin[1] + (j as f64 - 0.5) * sp.cell];
    let lo = middle(0, 0);
    let hi = middle(n, m);
    let mut index = SegIndex::new(lo, hi, 2.0 * sp.cell);
    for (pts, closed) in contours(&v, n, m, 0.5, &middle) {
        // The shallow side is on the outline's left: the fit may cut into the steep cells by half
        // a cell but barely out over the shallow ground, so the first loop stays near the edge.
        let line = if closed && pts.len() >= 3 { closed_up(sampled(&fit_band(&pts, 0.1 * sp.cell, 0.5 * sp.cell).segs, tol)) } else { pts };
        index.add(&line, 0);
    }
    index
}

/// Marching squares on the corner values `d - level`: polylines with the near side (below the
/// level) on their left, each with whether it closes on itself.
fn contours(d: &[f64], nb: usize, mb: usize, level: f64, corner: &dyn Fn(usize, usize) -> [f64; 2]) -> Vec<(Vec<[f64; 2]>, bool)> {
    use std::collections::HashMap;
    let v = |i: usize, j: usize| d[i * (mb + 1) + j] - level;
    let h = |i: usize, j: usize| 2 * (i * (mb + 1) + j) as u64;
    let vt = |i: usize, j: usize| 2 * (i * (mb + 1) + j) as u64 + 1;
    let cross = |p: [f64; 2], a: f64, q: [f64; 2], b: f64| {
        let t = if a.is_finite() && b.is_finite() && a != b { (a / (a - b)).clamp(0.0, 1.0) } else { 0.5 };
        [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]
    };
    // (from edge, to edge, from point, to point)
    let mut segs: Vec<(u64, u64, [f64; 2], [f64; 2])> = Vec::new();
    for i in 0..nb {
        for j in 0..mb {
            let c = [corner(i, j), corner(i + 1, j), corner(i + 1, j + 1), corner(i, j + 1)];
            let val = [v(i, j), v(i + 1, j), v(i + 1, j + 1), v(i, j + 1)];
            let neg = val.map(|x| x < 0.0);
            if neg.iter().all(|&b| b) || neg.iter().all(|&b| !b) {
                continue;
            }
            // Edge k runs from corner k to corner k + 1 (counter-clockwise round the cell).
            let ids = [h(i, j), vt(i + 1, j), h(i, j + 1), vt(i, j)];
            let at = |k: usize| cross(c[k], val[k], c[(k + 1) % 4], val[(k + 1) % 4]);
            let crossed: Vec<usize> = (0..4).filter(|&k| neg[k] != neg[(k + 1) % 4]).collect();
            // Pairs of crossed edges, each with the corner it cuts off.
            let pairs: Vec<(usize, usize, usize)> = if crossed.len() == 4 {
                let centre = 0.25 * val.iter().sum::<f64>();
                if (centre < 0.0) == neg[0] { vec![(0, 1, 1), (2, 3, 3)] } else { vec![(3, 0, 0), (1, 2, 2)] }
            } else if let [a, b] = crossed[..] {
                // Any corner off the line tells the sides apart: the first on the near side.
                let cut = (0..4).find(|&k| neg[k]).unwrap_or(0);
                vec![(a, b, cut)]
            } else {
                Vec::new()
            };
            for (a, b, cut) in pairs {
                let (pa, pb) = (at(a), at(b));
                let side = (pb[0] - pa[0]) * (c[cut][1] - pa[1]) - (pb[1] - pa[1]) * (c[cut][0] - pa[0]);
                // The near side (negative) on the left.
                if (side > 0.0) == neg[cut] {
                    segs.push((ids[a], ids[b], pa, pb));
                } else {
                    segs.push((ids[b], ids[a], pb, pa));
                }
            }
        }
    }
    let mut from: HashMap<u64, usize> = HashMap::with_capacity(segs.len());
    let mut ends: HashMap<u64, usize> = HashMap::with_capacity(segs.len());
    for (k, s) in segs.iter().enumerate() {
        from.insert(s.0, k);
        ends.insert(s.1, k);
    }
    let mut used = vec![false; segs.len()];
    let mut out = Vec::new();
    let walk = |start: usize, used: &mut Vec<bool>| -> (Vec<[f64; 2]>, bool) {
        let mut pts = vec![segs[start].2];
        let mut k = start;
        loop {
            used[k] = true;
            pts.push(segs[k].3);
            match from.get(&segs[k].1) {
                Some(&next) if next == start => return (pts, true),
                Some(&next) if !used[next] => k = next,
                _ => return (pts, false),
            }
        }
    };
    // Open chains first (from a piece nothing runs into), then the closed ones.
    for k in 0..segs.len() {
        if !used[k] && !ends.contains_key(&segs[k].0) {
            out.push(walk(k, &mut used));
        }
    }
    for k in 0..segs.len() {
        if !used[k] {
            let (mut pts, closed) = walk(k, &mut used);
            if closed {
                pts.pop();
            }
            out.push((pts, closed));
        }
    }
    out
}

/// Points along fitted pieces: an arc's chords stand off it by at most an eighth of `tol`.
fn sampled(segs: &[Seg2], tol: f64) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = Vec::new();
    for s in segs {
        match s {
            Seg2::Line { a, b } => {
                out.push([a.x, a.y]);
                out.push([b.x, b.y]);
            }
            Seg2::Arc { center, radius, start, sweep } => {
                let r = *radius;
                let step = if r > 0.125 * tol { 2.0 * (1.0 - 0.125 * tol / r).acos() } else { sweep.abs() };
                let n = ((sweep.abs() / step.max(1e-6)).ceil() as usize).clamp(1, 100_000);
                for k in 0..=n {
                    let t = start + sweep * k as f64 / n as f64;
                    out.push([center.x + r * t.cos(), center.y + r * t.sin()]);
                }
            }
            // The fit makes lines and arcs only; any other piece is taken by its ends.
            other => {
                use solidcraft_math::prelude::*;
                let (a, b) = (other.start(), other.end());
                out.push([a.x, a.y]);
                out.push([b.x, b.y]);
            }
        }
    }
    out.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-12);
    out
}

fn closed_up(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if let (Some(&f), Some(&l)) = (pts.first(), pts.last())
        && f != l
    {
        pts.push(f);
    }
    pts
}

fn is_closed(run: &[[f64; 2]]) -> bool {
    run.len() > 2 && run.first() == run.last()
}

/// Pieces no longer than `max`, so clipping is that fine.
fn densified(pts: &[[f64; 2]], max: f64) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for (k, &p) in pts.iter().enumerate() {
        if let Some(&q) = k.checked_sub(1).and_then(|i| pts.get(i)) {
            let n = ((p[0] - q[0]).hypot(p[1] - q[1]) / max).ceil().max(1.0) as usize;
            for i in 1..n {
                let t = i as f64 / n as f64;
                out.push([q[0] + t * (p[0] - q[0]), q[1] + t * (p[1] - q[1])]);
            }
        }
        out.push(p);
    }
    out
}

/// The runs of `line` whose pieces stay in the region and in the shallow area (grown). A closed
/// line kept whole stays closed.
fn clip(region: &[Vec<[f64; 2]>], sp: &Split, line: &[[f64; 2]], closed: bool) -> Vec<Vec<[f64; 2]>> {
    let n = line.len();
    if n < 2 {
        return Vec::new();
    }
    let ok: Vec<bool> = line.windows(2).map(|w| sp.shallow_at(w[0]) && sp.shallow_at(w[1]) && parallel::inside(region, w[0], w[1])).collect();
    if closed && ok.iter().all(|&b| b) {
        return vec![line.to_vec()];
    }
    // Start after a dropped piece, so a closed line's run across its seam stays one run.
    let first = if closed { ok.iter().position(|&b| !b).map_or(0, |k| k + 1) } else { 0 };
    let pieces = ok.len();
    let mut out = Vec::new();
    let mut run: Vec<[f64; 2]> = Vec::new();
    for s in 0..pieces {
        let k = if closed { (first + s) % pieces } else { s };
        if ok[k] {
            if run.is_empty() {
                run.push(line[k]);
            }
            run.push(line[k + 1]);
        } else if !run.is_empty() {
            out.push(std::mem::take(&mut run));
        }
    }
    if !run.is_empty() {
        out.push(run);
    }
    out
}

fn length(run: &[[f64; 2]]) -> f64 {
    run.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum()
}

fn start_distance(run: &[[f64; 2]], p: [f64; 2]) -> f64 {
    if is_closed(run) {
        run.iter().map(|q| (q[0] - p[0]).hypot(q[1] - p[1])).fold(f64::INFINITY, f64::min)
    } else {
        run.first().map_or(f64::INFINITY, |q| (q[0] - p[0]).hypot(q[1] - p[1]))
    }
}

/// A closed run started at its point nearest `p`.
fn rotated_to(run: Vec<[f64; 2]>, p: [f64; 2]) -> Vec<[f64; 2]> {
    let body = &run[..run.len() - 1];
    let Some(k) = (0..body.len()).min_by(|&a, &b| {
        let da = (body[a][0] - p[0]).hypot(body[a][1] - p[1]);
        let db = (body[b][0] - p[0]).hypot(body[b][1] - p[1]);
        da.total_cmp(&db)
    }) else {
        return run;
    };
    let mut out: Vec<[f64; 2]> = body[k..].iter().chain(body[..k].iter()).copied().collect();
    out.push(body[k]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells of 1 on 0..20 square, steep in the middle 8..12 square: the first level wraps it.
    fn split() -> Split {
        let (n, m) = (20, 20);
        let shallow: Vec<bool> = (0..n * m).map(|k| !((8..12).contains(&(k / m)) && (8..12).contains(&(k % m)))).collect();
        Split::for_tests([0.0, 0.0], 1.0, n, m, shallow)
    }

    fn region() -> Vec<Vec<[f64; 2]>> {
        vec![vec![[0.5, 0.5], [19.5, 0.5], [19.5, 19.5], [0.5, 19.5]]]
    }

    #[test]
    fn loops_wrap_the_steep_square_at_their_levels_with_the_edge_on_the_left() {
        let band = EdgeBand { width: 3.0, tool_diameter: 10.0 };
        let Planned::Band(b) = plan(&region(), &split(), &band, 1.0, 0.01, true, Stop::NEVER).unwrap() else { panic!("no band") };
        assert!(b.runs.len() >= 3, "{} runs", b.runs.len());
        // Each run is closed and keeps its own distance from the square (to the band cell, the
        // tolerance and a split cell, the smoothed edge cutting the square's corners), and
        // runs counter-clockwise round it (the square on the left).
        let to_square = |p: [f64; 2]| (8.0 - p[0]).max(p[0] - 12.0).max(0.0).hypot((8.0 - p[1]).max(p[1] - 12.0).max(0.0));
        for run in &b.runs {
            assert!(is_closed(run));
            let d0 = to_square(run[0]);
            for &p in run {
                assert!((to_square(p) - d0).abs() <= b.cell + 0.01 + 1.0, "{p:?}: {} vs {d0}", to_square(p));
            }
            let area: f64 = run.windows(2).map(|w| w[0][0] * w[1][1] - w[1][0] * w[0][1]).sum();
            assert!(area > 0.0, "clockwise round the steep square");
        }
        // Conventional runs the other way.
        let Planned::Band(c) = plan(&region(), &split(), &band, 1.0, 0.01, false, Stop::NEVER).unwrap() else { panic!() };
        let area: f64 = c.runs[0].windows(2).map(|w| w[0][0] * w[1][1] - w[1][0] * w[0][1]).sum();
        assert!(area < 0.0);
    }

    #[test]
    fn a_loop_the_boundary_cuts_becomes_open_runs_inside_it() {
        // The boundary passes 1.5 off the square's right side: the outer loops cross it.
        let region = vec![vec![[0.5, 0.5], [13.5, 0.5], [13.5, 19.5], [0.5, 19.5]]];
        let band = EdgeBand { width: 3.0, tool_diameter: 10.0 };
        let Planned::Band(b) = plan(&region, &split(), &band, 1.0, 0.01, true, Stop::NEVER).unwrap() else { panic!() };
        assert!(b.runs.iter().any(|r| !is_closed(r)), "no open run");
        for run in &b.runs {
            for &p in run {
                assert!(p[0] <= 13.5 + 1e-9, "{p:?} past the boundary");
            }
        }
    }

    #[test]
    fn parallel_passes_stay_off_the_band_but_reach_its_last_loop() {
        let band = EdgeBand { width: 3.0, tool_diameter: 10.0 };
        let Planned::Band(b) = plan(&region(), &split(), &band, 1.0, 0.01, true, Stop::NEVER).unwrap() else { panic!() };
        // Along y = 10, from the square's side outwards: no pass inside the band, passes past it.
        assert!(!b.parallel_at([12.6, 10.0], [0.0, 1.0], 1.0));
        assert!(b.parallel_at([18.0, 10.0], [0.0, 1.0], 1.0));
    }
}
