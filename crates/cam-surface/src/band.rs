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

use cad_geom::det::DetMath;
use cad_values::Seg2;

use crate::outline::fit_band;
use crate::parallel;
use crate::steep::Split;
use crate::{Stop, SurfaceError};

/// A band along the steep edges of each shallow area, `width` mm wide (the operation's share
/// times the tool's diameter), finished before the parallel passes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeBand {
    /// The band's width, mm (flat, from the edge of the steep part); infinite, the passes follow the
    /// edge all the way in, and parallel ones only fill what those leave.
    pub width: f64,
    /// The tool's diameter, mm: parallel pieces shorter than `max(D/2, 2w)` are left out where
    /// other passes cover their ground (George: no micro moves).
    pub tool_diameter: f64,
}

/// Most corners of the band's distance grid (memory bound); a coarser cell is taken to fit.
pub const MAX_BAND_CORNERS: usize = 4_000_000;

/// Most loops added past the band to fill narrow pieces (each is one step further out).
const MAX_EXTRA_LOOPS: usize = 64;

/// Distance (mm) from each corner of an `n` x `m` grid of cell `cell` to the nearest marked
/// corner (infinite when none is marked): the exact distance between corners, by two passes of
/// the lower envelope of parabolas (Felzenszwalb and Huttenlocher's distance transform).
fn distance_to(marked: &[bool], n: usize, m: usize, cell: f64) -> Vec<f64> {
    const FAR: f64 = 1e20;
    let mut g: Vec<f64> = marked.iter().map(|&x| if x { 0.0 } else { FAR }).collect();
    // Along each row (fixed a, over b), then along each column (fixed b, over a).
    let mut line = Vec::new();
    for a in 0..n {
        line.clear();
        line.extend((0..m).map(|b| g[a * m + b]));
        let out = envelope(&line);
        for b in 0..m {
            g[a * m + b] = out[b];
        }
    }
    for b in 0..m {
        line.clear();
        line.extend((0..n).map(|a| g[a * m + b]));
        let out = envelope(&line);
        for a in 0..n {
            g[a * m + b] = out[a];
        }
    }
    g.iter().map(|&v| if v >= FAR { f64::INFINITY } else { v.sqrt() * cell }).collect()
}

/// One pass of the squared distance transform: `out[q] = min_p (q - p)^2 + f[p]`.
fn envelope(f: &[f64]) -> Vec<f64> {
    let n = f.len();
    let mut out = vec![0.0; n];
    if n == 0 {
        return out;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    let cross = |q: usize, p: usize| ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * (q as f64 - p as f64));
    for q in 1..n {
        let mut s = cross(q, v[k]);
        while s <= z[k] {
            if k == 0 {
                break;
            }
            k -= 1;
            s = cross(q, v[k]);
        }
        if s <= z[k] {
            // k == 0 and q replaces it.
            v[0] = q;
            z[0] = f64::NEG_INFINITY;
            z[1] = f64::INFINITY;
            continue;
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    let mut k = 0usize;
    for (q, o) in out.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let dq = q as f64 - v[k] as f64;
        *o = dq * dq + f[v[k]];
    }
    out
}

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
    /// The steep part's exact edge (shallow side on its left): ground past it is the steep
    /// contours', never a reason for a parallel pass.
    edge: Box<SegIndex>,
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
    /// The distance from `p` to the nearest piece within `r`, and whether `p` lies on that
    /// piece's left (judged at the piece's nearest point; at a shared corner, by the piece whose
    /// line it is farther from, which is the side of the corner it lies on).
    pub(crate) fn nearest_side(&self, p: [f64; 2], r: f64) -> Option<(f64, bool)> {
        let (i0, j0) = self.bucket([p[0] - r, p[1] - r]);
        let (i1, j1) = self.bucket([p[0] + r, p[1] + r]);
        let mut best: Option<(f64, f64, bool)> = None;
        for i in i0..=i1 {
            for j in j0..=j1 {
                for &k in &self.buckets[i * self.ny + j] {
                    let (a, b, _) = self.segs[k as usize];
                    let d = to_segment(p, a, b);
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let len = dx.det_hypot(dy);
                    if !(len > 0.0) {
                        continue;
                    }
                    let cross = (dx * (p[1] - a[1]) - dy * (p[0] - a[0])) / len;
                    let better = match best {
                        None => true,
                        Some((bd, bc, _)) => d < bd - 1e-12 || (d <= bd + 1e-12 && cross.abs() > bc.abs()),
                    };
                    if better {
                        best = Some((d, cross, cross > 0.0));
                    }
                }
            }
        }
        best.filter(|b| b.0 <= r).map(|(d, _, left)| (d, left))
    }

    /// The pieces that may be within `r` of `p`, with whose they are.
    pub(crate) fn around(&self, p: [f64; 2], r: f64) -> impl Iterator<Item = ([f64; 2], [f64; 2], u32)> + '_ {
        let (i0, j0) = self.bucket([p[0] - r, p[1] - r]);
        let (i1, j1) = self.bucket([p[0] + r, p[1] + r]);
        (i0..=i1).flat_map(move |i| (j0..=j1).flat_map(move |j| self.buckets[i * self.ny + j].iter().map(|&k| self.segs[k as usize])))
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
    (p[0] - a[0] - t * dx).det_hypot(p[1] - a[1] - t * dy)
}

/// The band for the split `sp` inside `region`: `w` the shallow stepover, `tol` the tolerance,
/// `climb` whether the uncut side goes on the right (else the left), `both` whether open runs may be
/// cut either way, `steepness` the part's own (to place the steep edge exactly; `None` reads it
/// from the cells), `bare` where the steep contours leave a strip along that edge, `undipped` a
/// loop as it is cut, straight past the outside corners the tool only rolls over: what the parallel
/// passes find covered is what these loops really run over.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan(
    region: &[Vec<[f64; 2]>],
    sp: &Split,
    band: &EdgeBand,
    w: f64,
    tol: f64,
    climb: bool,
    both: bool,
    steepness: Option<Steepness>,
    bare: Option<Bare>,
    undipped: Option<Undipped>,
    stop: Stop,
) -> Result<Planned, SurfaceError> {
    for (name, v) in [("edge band width", band.width), ("tool diameter", band.tool_diameter)] {
        if !(v >= 0.0) || v.is_infinite() && name != "edge band width" {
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
    // All the way in, the passes are as many as straight rows would be: what a loop strays from its
    // level is far under that bound but where two sides meet, and the parallel passes see to that.
    let step = if band.width.is_finite() { w - 2.0 * delta } else { w - 0.2 * cb - tol };
    if !(step >= 0.25 * w) {
        return Ok(Planned::TooCoarse);
    }
    let e = 0.5 * sp.cell;
    let count = ((band.width / step).ceil() as usize).max(1);
    // (None farther in than the area is wide.)
    let count = count.min((span[0].det_hypot(span[1]) / step).ceil() as usize + 1);
    let mut levels: Vec<f64> = (0..count).map(|k| e + k as f64 * step).collect();
    let mut last = levels.last().copied().unwrap_or(e);
    // Parallel pieces narrower than this get loops instead (George, 2026-12-07: "steep and
    // shallow needs 3 splits"; short parallel passes in a strip should be Blend loops).
    let min_run = (0.5 * band.tool_diameter).max(2.0 * w);
    // Far enough to measure a narrow piece beyond the band to its far side.
    let reach = last + 0.5 * w + 0.5 * min_run + 2.0 * cb + sp.cell;
    let nb = ((span[0] / cb).ceil() as usize).max(1);
    let mb = ((span[1] / cb).ceil() as usize).max(1);
    let corner = |i: usize, j: usize| [sp.origin[0] + i as f64 * cb, sp.origin[1] + j as f64 * cb];

    // The steep part's edge, smoothed: the outline of the steep cells (read through the cells'
    // middles, so its corners are cut) fitted with lines and arcs within a cell. The cells
    // themselves are a staircase, and loops measured from a staircase wave with it (the first
    // pictures for George showed it). `d` is the exact distance to that edge, zero in a steep
    // cell. Only where passes go depends on it: coverage rests on the drawn runs.
    let (edge, outlines) = steep_edge(sp, tol, steepness, stop)?;
    let mut d = vec![f64::INFINITY; (nb + 1) * (mb + 1)];
    for a in 0..=nb {
        stop.check()?;
        for b in 0..=mb {
            let p = corner(a, b);
            let k = a * (mb + 1) + b;
            // The shallow side is on the edge's left. Inside a steep cell the exact edge may still
            // lie further in, so the side, not the cell's mark, says whether the point is steep:
            // zeroing whole cells pulled the loops onto the cells' staircase (the waves).
            let in_steep = sp.index_of(p).is_some_and(|c| !sp.shallow[c]);
            d[k] = match edge.nearest_side(p, reach) {
                Some((dist, true)) => dist,
                Some((_, false)) => 0.0,
                None if in_steep => 0.0,
                None => f64::INFINITY,
            };
        }
    }

    // Levels past the place farthest in have no loops.
    let farthest = d.iter().copied().filter(|v| v.is_finite()).fold(0.0, f64::max);
    if let Some(past) = levels.iter().position(|&l| l > farthest) {
        levels.truncate((past + 1).max(1));
        last = levels.last().copied().unwrap_or(e);
    }

    // Each level's loops, fitted, clipped to the shallow side and the boundary, oriented. The
    // shallow side is the shallow cells and, in a steep-marked cell, the exact edge's left: the
    // first loop runs inside cells marked steep by a corner, and clipping it to the cells' marks
    // broke it into scraps.
    let shallow = |p: [f64; 2]| sp.shallow_at(p) || matches!(edge.nearest_side(p, reach), Some((_, true)));

    // Three zones: what the band leaves for parallel passes, in pieces; a piece narrower than
    // `min_run` across (twice its deepest point's distance to its own edge) gets more loops, at
    // the band's step, out to its far side, and parallel leaves it (its passes would all be
    // short). Only where loops go depends on this: coverage still rests on the drawn runs.
    let corners = (nb + 1) * (mb + 1);
    let mut open = vec![false; corners];
    for a in 0..=nb {
        stop.check()?;
        for b in 0..=mb {
            let k = a * (mb + 1) + b;
            let p = corner(a, b);
            open[k] = d[k] > last + 0.5 * w && parallel::inside(region, p, p) && shallow(p);
        }
    }
    let inner = distance_to(&open.iter().map(|o| !o).collect::<Vec<_>>(), nb + 1, mb + 1, cb);
    let mut narrow = vec![false; corners];
    let mut far = last;
    let mut seen = vec![false; corners];
    for start in 0..corners {
        if !open[start] || seen[start] {
            continue;
        }
        // One piece (corners joined across their four sides).
        let mut piece = vec![start];
        seen[start] = true;
        let mut i = 0;
        while i < piece.len() {
            let k = piece[i];
            i += 1;
            let (a, b) = (k / (mb + 1), k % (mb + 1));
            let next = [(a > 0).then(|| k - (mb + 1)), (a < nb).then(|| k + mb + 1), (b > 0).then(|| k - 1), (b < mb).then(|| k + 1)];
            for q in next.into_iter().flatten() {
                if open[q] && !seen[q] {
                    seen[q] = true;
                    piece.push(q);
                }
            }
        }
        let deepest = piece.iter().map(|&k| inner[k]).fold(0.0, f64::max);
        let measured = piece.iter().all(|&k| d[k].is_finite());
        if measured && 2.0 * deepest < min_run {
            for &k in &piece {
                narrow[k] = true;
                far = far.max(d[k]);
            }
        }
    }
    // The extra loops run in the narrow pieces and the band's last step before them (so no gap
    // opens between the band's last loop and the first extra one).
    let to_narrow = distance_to(&narrow, nb + 1, mb + 1, cb);
    let near_narrow = |p: [f64; 2]| {
        let a = ((p[0] - sp.origin[0]) / cb).round();
        let b = ((p[1] - sp.origin[1]) / cb).round();
        a >= 0.0 && b >= 0.0 && (a as usize) <= nb && (b as usize) <= mb && to_narrow[a as usize * (mb + 1) + b as usize] <= w + cb
    };
    let extra_from = levels.len();
    if far > last {
        let mut k = extra_from;
        while e + k as f64 * step <= far && k < extra_from + MAX_EXTRA_LOOPS {
            levels.push(e + k as f64 * step);
            k += 1;
        }
    }
    let in_narrow = |p: [f64; 2]| shallow(p) && near_narrow(p);

    let mut by_level: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
    if let Some(bare) = bare {
        let past: Vec<Vec<[f64; 2]>> = match undipped {
            Some(f) => outlines.iter().map(|o| f(o.clone(), stop)).collect::<Result<_, _>>()?,
            None => outlines.clone(),
        };
        let runs = past_the_edge(region, &past, e, w, min_run, band.tool_diameter, climb, bare, stop)?;
        by_level.push(match undipped {
            Some(f) => runs.into_iter().map(|run| f(run, stop)).collect::<Result<_, _>>()?,
            None => runs,
        });
    }
    for (index, &level) in levels.iter().enumerate() {
        stop.check()?;
        let mut runs = Vec::new();
        let side: &dyn Fn([f64; 2]) -> bool = if index < extra_from { &shallow } else { &in_narrow };
        for (pts, closed) in contours(&d, nb, mb, level, &corner, &linear) {
            let line = if closed && pts.len() >= 3 { sampled(&fit_band(&pts, 0.5 * tol, 0.5 * tol).segs, tol) } else { pts };
            let line = if closed { closed_up(line) } else { line };
            for mut run in clip(region, side, &densified(&line, cb), closed) {
                if !climb {
                    run.reverse();
                }
                if length(&run) > tol {
                    runs.push(match undipped {
                        Some(f) => f(run, stop)?,
                        None => run,
                    });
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
            // Both ways, an open run may start at either end: along a fillet the next loop comes back
            // where this one went, not from the far end again.
            let back = |run: &Vec<[f64; 2]>| both && !is_closed(run) && at.is_some_and(|p| end_distance(run, p) < start_distance(run, p));
            let pick = |run: &Vec<[f64; 2]>| at.map_or(0.0, |p| if back(run) { end_distance(run, p) } else { start_distance(run, p) });
            let Some(k) = (0..level.len()).min_by(|&x, &y| pick(&level[x]).total_cmp(&pick(&level[y]))) else { break };
            let mut run = level.swap_remove(k);
            if back(&run) {
                run.reverse();
            }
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
    Ok(Planned::Band(Band { runs, cell: cb, index, min_run, edge: Box::new(edge) }))
}

impl Band {
    /// Whether a parallel pass may cut at `q` (pass direction `dir`, unit): some point across the
    /// pass within `w/2` of `q` is on the shallow side of the steep edge and farther than `w/2`
    /// from every run (in `P`), so this pass is the nearest cover for it.
    pub(crate) fn parallel_at(&self, region: &[Vec<[f64; 2]>], sp: &Split, q: [f64; 2], dir: [f64; 2], w: f64) -> bool {
        if self.runs.is_empty() {
            return true;
        }
        let n = [-dir[1], dir[0]];
        let half = 0.5 * w;
        let k = (half / self.cell).ceil().max(1.0) as i32;
        let open = |p: [f64; 2]| {
            // Ground on the steep side of the edge (the shallow cells reach a little past it)
            // is not the parallel passes' to cover: it left short stubs at a wall's foot. Too far
            // from the edge to tell by it, the cell's own mark says so: read as shallow there, a
            // fine stepover left a row of stubs up a big fillet.
            let steep_side = match self.edge.nearest_side(p, half + self.cell) {
                Some((_, shallow)) => !shallow,
                None => sp.index_of(p).is_some_and(|k| !sp.shallow[k]),
            };
            !steep_side && self.index.near(p, half, &|_| false) > half
        };
        // Ground outside the boundary is nobody's to cover.
        open(q)
            || (-k..=k).any(|i| {
                let t = half * i as f64 / k as f64;
                let p = [q[0] + t * n[0], q[1] + t * n[1]];
                open(p) && parallel::inside(region, p, p)
            })
    }
}

/// How steep the part is at a point for the tool, over the steep slope's (1 on the edge): the
/// tip height's slope there, read from exact drops.
pub(crate) type Steepness<'a> = &'a (dyn Fn([f64; 2], Stop) -> Result<f64, SurfaceError> + Sync);

/// Where the steep contours leave a strip bare beside the steep edge: from the first loop, at the
/// first point, up the steep side along the second (unit, seen from above), how far off passes
/// should go to close it.
pub(crate) type Bare<'a> = &'a (dyn Fn([f64; 2], [f64; 2], Stop) -> Result<Vec<f64>, SurfaceError> + Sync);

/// A loop seen from above without the dips round outside corners where the tool only rolls over a
/// sharp edge.
pub(crate) type Undipped<'a> = &'a dyn Fn(Vec<[f64; 2]>, Stop) -> Result<Vec<[f64; 2]>, SurfaceError>;

/// How far (in stepovers) one place of a loop past the edge may be from the next, off the edge.
const PAST_EDGE_STEP: f64 = 0.35;

/// Loops just past the steep edge, on its steep side, where `bare` says the contours lie too far
/// apart: on a fillet contours a stepdown apart are up to two stepovers apart over the part where
/// it is least steep, and left a strip along the whole fillet. In
/// stretches at least `min_run` long, gaps shorter than the `tool` is wide cut through, so a loop goes
/// on round a corner instead of lifting over it. `e`: how far off the edge
/// the first loop runs.
#[allow(clippy::too_many_arguments)]
fn past_the_edge(
    region: &[Vec<[f64; 2]>],
    outlines: &[Vec<[f64; 2]>],
    e: f64,
    w: f64,
    min_run: f64,
    tool: f64,
    climb: bool,
    bare: Bare,
    stop: Stop,
) -> Result<Vec<Vec<[f64; 2]>>, SurfaceError> {
    let mut out = Vec::new();
    for outline in outlines {
        stop.check()?;
        let closed = is_closed(outline);
        let edge = densified(outline, 0.5 * w);
        let Some(last) = edge.len().checked_sub(1).filter(|&l| l >= 2) else { continue };
        // At each point of the edge: on the first loop, and the way up the steep side, square to
        // the edge.
        let square = |i: usize| -> Option<([f64; 2], [f64; 2])> {
            let before = i.checked_sub(1).unwrap_or(if closed { last - 1 } else { 0 });
            let after = if i < last { i + 1 } else { [last, 1][usize::from(closed)] };
            let (a, b, p) = (edge.get(before)?, edge.get(after)?, edge.get(i)?);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.det_hypot(dy);
            // The shallow side is on the edge's left.
            let up = [dy / len, -dx / len];
            (len > 0.0).then(|| ([p[0] - e * up[0], p[1] - e * up[1]], up))
        };
        let flag = stop.flag();
        let asked = solidcraft_cam_par::try_map(edge.len(), |i| {
            let stop = Stop::quiet(flag);
            stop.check()?;
            match square(i) {
                Some((on, up)) if parallel::inside(region, on, on) => bare(on, up, stop),
                _ => Ok(Vec::new()),
            }
        })?;
        // Joined into loops: each place to the loop that was about as far off the edge just before,
        // over a short stretch with none.
        let long = (2.0 * min_run.max(tool) / w).ceil() as usize;
        let mut runs: Vec<Vec<(usize, f64)>> = Vec::new();
        for (i, offs) in asked.iter().enumerate() {
            for &off in offs {
                let before =
                    runs.iter_mut().find(|r| r.last().is_some_and(|&(k, o)| k < i && i - k <= long && (o - off).abs() <= PAST_EDGE_STEP * w));
                match before {
                    Some(r) => {
                        if let Some(&(k, o)) = r.last() {
                            let share = |j: usize| (j - k) as f64 / (i - k) as f64;
                            r.extend((k + 1..i).map(|j| (j, o + share(j) * (off - o))));
                        }
                        r.push((i, off));
                    }
                    None => runs.push(vec![(i, off)]),
                }
            }
        }
        for run in runs {
            let mut pts: Vec<[f64; 2]> = run
                .iter()
                .filter_map(|&(i, off)| square(i).map(|(on, up)| [on[0] + off * up[0], on[1] + off * up[1]]))
                .filter(|&p| parallel::inside(region, p, p))
                .collect();
            if closed && run.first().is_some_and(|r| r.0 == 0) && run.last().is_some_and(|r| r.0 == last) {
                pts = closed_up(pts);
            }
            // The loops have the shallow side on their right.
            if climb {
                pts.reverse();
            }
            if length(&pts) >= min_run {
                out.push(pts);
            }
        }
    }
    Ok(out)
}

/// Halvings when placing the steep edge across the cells' outline.
const EDGE_HALVINGS: u32 = 8;

/// Polylines.
type Lines = Vec<Vec<[f64; 2]>>;

/// The steep part's outline as polylines, and in an index for distances. Marching squares on the
/// cells' marks (read at their middles) say where the outline runs and in which order; each of
/// its points is then moved, square to the outline, to where the part's own steepness reads 1,
/// found by halving on exact drops (George, 2026-12-06: loops measured from the cells'
/// staircase came out "really wiggly"). Moving each point along its own normal keeps the
/// points in order (placing them along the grid's pairs did not: neighbouring points swapped
/// and the edge zigzagged). A point the steepness does not change sign near stays put.
fn steep_edge(sp: &Split, tol: f64, steepness: Option<Steepness>, stop: Stop) -> Result<(SegIndex, Lines), SurfaceError> {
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
    let mut lines = Vec::new();
    for (mut pts, closed) in contours(&v, n, m, 0.5, &middle, &linear) {
        if let Some(steep) = steepness {
            stop.check()?;
            let flag = stop.flag();
            let k = pts.len();
            let at = |i: usize| pts.get(if closed { i % k } else { i.min(k - 1) }).copied().unwrap_or([0.0, 0.0]);
            let moved = solidcraft_cam_par::try_map(k, |i| {
                let stop = Stop::quiet(flag);
                let p = at(i);
                let (a, b) = (if i == 0 && !closed { p } else { at(i + k - 1) }, at(i + 1));
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len = dx.det_hypot(dy);
                if !(len > 0.0) {
                    return Ok(p);
                }
                // The shallow side is on the left: search from a cell and a half into the
                // steep side to as far out, nearest the outline first.
                let nrm = [-dy / len * sp.cell, dx / len * sp.cell];
                let on = |t: f64| [p[0] + t * nrm[0], p[1] + t * nrm[1]];
                let g = |t: f64| steep(on(t), stop).map(|x| x - 1.0);
                const STEPS: usize = 12;
                let t_of = |j: usize| -1.5 + 0.25 * j as f64;
                // Asked nearest the outline first, each place once, and no further than the answer.
                let mut nearest: [usize; STEPS] = std::array::from_fn(|j| j);
                nearest.sort_by(|&x, &y| (t_of(x) + 0.125).abs().total_cmp(&(t_of(y) + 0.125).abs()));
                let mut vals = [None; STEPS + 1];
                let mut found = None;
                for j in nearest {
                    for (k, val) in vals.iter_mut().enumerate().skip(j).take(2) {
                        if val.is_none() {
                            *val = Some(g(t_of(k))?);
                        }
                    }
                    if vals[j].is_some_and(|v| v > 0.0) && vals[j + 1].is_some_and(|v| v <= 0.0) {
                        found = Some(j);
                        break;
                    }
                }
                let Some(j) = found else {
                    return Ok(p);
                };
                let (mut lo, mut hi) = (t_of(j), t_of(j + 1));
                for _ in 0..EDGE_HALVINGS {
                    let mid = 0.5 * (lo + hi);
                    if g(mid)? > 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                Ok(on(0.5 * (lo + hi)))
            })?;
            pts = moved;
        }
        // The shallow side is on the outline's left. Placed exactly, the outline is only fitted
        // within the tolerance; else the fit may cut into the steep cells by half a cell but
        // barely out over the shallow ground, so the first loop stays near the edge.
        let (take_in, leave_out) = if steepness.is_some() { (tol, tol) } else { (0.1 * sp.cell, 0.5 * sp.cell) };
        let line = if closed && pts.len() >= 3 { closed_up(sampled(&fit_band(&pts, take_in, leave_out).segs, tol)) } else { pts };
        index.add(&line, 0);
        lines.push(line);
    }
    Ok((index, lines))
}

/// Marching squares on the corner values `d - level`: polylines with the near side (below the
/// level) on their left, each with whether it closes on itself.
fn contours(
    d: &[f64],
    nb: usize,
    mb: usize,
    level: f64,
    corner: &dyn Fn(usize, usize) -> [f64; 2],
    cross: &dyn Fn([f64; 2], f64, [f64; 2], f64) -> [f64; 2],
) -> Vec<(Vec<[f64; 2]>, bool)> {
    use std::collections::HashMap;
    let v = |i: usize, j: usize| d[i * (mb + 1) + j] - level;
    let h = |i: usize, j: usize| 2 * (i * (mb + 1) + j) as u64;
    let vt = |i: usize, j: usize| 2 * (i * (mb + 1) + j) as u64 + 1;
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
                // Which way the piece runs comes from the cell's own linear crossings: a placed
                // crossing may lie past the cell's edge, and judged from it the side could flip
                // (the chains then broke into two-point pieces).
                let lin = |k: usize| linear(c[k], val[k], c[(k + 1) % 4], val[(k + 1) % 4]);
                let (la, lb) = (lin(a), lin(b));
                let side = (lb[0] - la[0]) * (c[cut][1] - la[1]) - (lb[1] - la[1]) * (c[cut][0] - la[0]);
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

/// Where the level crosses from `p` (value `a`) to `q` (value `b`), read linearly.
fn linear(p: [f64; 2], a: f64, q: [f64; 2], b: f64) -> [f64; 2] {
    let t = if a.is_finite() && b.is_finite() && a != b { (a / (a - b)).clamp(0.0, 1.0) } else { 0.5 };
    [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]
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
                let step = if r > 0.125 * tol { 2.0 * (1.0 - 0.125 * tol / r).det_acos() } else { sweep.abs() };
                let n = ((sweep.abs() / step.max(1e-6)).ceil() as usize).clamp(1, 100_000);
                for k in 0..=n {
                    let t = start + sweep * k as f64 / n as f64;
                    out.push([center.x + r * t.det_cos(), center.y + r * t.det_sin()]);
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
    out.dedup_by(|a, b| (a[0] - b[0]).det_hypot(a[1] - b[1]) < 1e-12);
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
            let n = ((p[0] - q[0]).det_hypot(p[1] - q[1]) / max).ceil().max(1.0) as usize;
            for i in 1..n {
                let t = i as f64 / n as f64;
                out.push([q[0] + t * (p[0] - q[0]), q[1] + t * (p[1] - q[1])]);
            }
        }
        out.push(p);
    }
    out
}

/// The runs of `line` whose pieces stay in the region and on the shallow side. A closed line
/// kept whole stays closed.
fn clip(region: &[Vec<[f64; 2]>], shallow: &dyn Fn([f64; 2]) -> bool, line: &[[f64; 2]], closed: bool) -> Vec<Vec<[f64; 2]>> {
    let n = line.len();
    if n < 2 {
        return Vec::new();
    }
    let ok: Vec<bool> = line.windows(2).map(|w| shallow(w[0]) && shallow(w[1]) && parallel::inside(region, w[0], w[1])).collect();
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
    run.windows(2).map(|w| (w[1][0] - w[0][0]).det_hypot(w[1][1] - w[0][1])).sum()
}

/// From `p` to the end of an open run.
fn end_distance(run: &[[f64; 2]], p: [f64; 2]) -> f64 {
    run.last().map_or(f64::INFINITY, |q| (q[0] - p[0]).det_hypot(q[1] - p[1]))
}

fn start_distance(run: &[[f64; 2]], p: [f64; 2]) -> f64 {
    if is_closed(run) {
        run.iter().map(|q| (q[0] - p[0]).det_hypot(q[1] - p[1])).fold(f64::INFINITY, f64::min)
    } else {
        run.first().map_or(f64::INFINITY, |q| (q[0] - p[0]).det_hypot(q[1] - p[1]))
    }
}

/// A closed run started at its point nearest `p`.
fn rotated_to(run: Vec<[f64; 2]>, p: [f64; 2]) -> Vec<[f64; 2]> {
    let body = &run[..run.len() - 1];
    let Some(k) = (0..body.len()).min_by(|&a, &b| {
        let da = (body[a][0] - p[0]).det_hypot(body[a][1] - p[1]);
        let db = (body[b][0] - p[0]).det_hypot(body[b][1] - p[1]);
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
        let Planned::Band(b) = plan(&region(), &split(), &band, 1.0, 0.01, true, false, None, None, None, Stop::NEVER).unwrap() else {
            panic!("no band")
        };
        assert!(b.runs.len() >= 3, "{} runs", b.runs.len());
        // Each run is closed and keeps its own distance from the square (to the band cell, the
        // tolerance and a split cell, the smoothed edge cutting the square's corners), and
        // runs counter-clockwise round it (the square on the left).
        let to_square = |p: [f64; 2]| (8.0 - p[0]).max(p[0] - 12.0).max(0.0).det_hypot((8.0 - p[1]).max(p[1] - 12.0).max(0.0));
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
        let Planned::Band(c) = plan(&region(), &split(), &band, 1.0, 0.01, false, false, None, None, None, Stop::NEVER).unwrap() else { panic!() };
        let area: f64 = c.runs[0].windows(2).map(|w| w[0][0] * w[1][1] - w[1][0] * w[0][1]).sum();
        assert!(area < 0.0);
    }

    #[test]
    fn a_loop_the_boundary_cuts_becomes_open_runs_inside_it() {
        // The boundary passes 1.5 off the square's right side: the outer loops cross it.
        let region = vec![vec![[0.5, 0.5], [13.5, 0.5], [13.5, 19.5], [0.5, 19.5]]];
        let band = EdgeBand { width: 3.0, tool_diameter: 10.0 };
        let Planned::Band(b) = plan(&region, &split(), &band, 1.0, 0.01, true, false, None, None, None, Stop::NEVER).unwrap() else { panic!() };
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
        let Planned::Band(b) = plan(&region(), &split(), &band, 1.0, 0.01, true, false, None, None, None, Stop::NEVER).unwrap() else { panic!() };
        // Along y = 10, from the square's side outwards: no pass inside the band, passes past it.
        assert!(!b.parallel_at(&region(), &split(), [12.6, 10.0], [0.0, 1.0], 1.0));
        assert!(b.parallel_at(&region(), &split(), [18.0, 10.0], [0.0, 1.0], 1.0));
    }
}

#[cfg(test)]
mod round_tests {
    use super::*;

    #[test]
    fn loops_round_a_round_steep_part_are_round() {
        // George (2026-12-06): the Blend loops were "really wiggly". Steep inside radius 5.3 round (10, 10), cells of 0.5.
        let (n, m, cell) = (40, 40, 0.5);
        let c = [10.0, 10.0];
        let r0 = 5.3;
        let mid = |k: usize| [(k / m) as f64 * cell + 0.5 * cell, (k % m) as f64 * cell + 0.5 * cell];
        let shallow: Vec<bool> = (0..n * m)
            .map(|k| {
                // Like the real split: a cell is steep if any corner is.
                let p = mid(k);
                let near = (p[0] - c[0]).abs().max(0.0).det_hypot((p[1] - c[1]).abs()) - 0.5 * cell * std::f64::consts::SQRT_2;
                near > r0
            })
            .collect();
        let sp = Split::for_tests([0.0, 0.0], cell, n, m, shallow);
        let steep = move |p: [f64; 2], _s: Stop| -> Result<f64, SurfaceError> { Ok(r0 / (p[0] - c[0]).det_hypot(p[1] - c[1]).max(1e-9)) };
        let (edge, _) = steep_edge(&sp, 0.01, Some(&steep), Stop::NEVER).unwrap();
        let mut worst: f64 = 0.0;
        for a in 0..360 {
            let t = (a as f64).to_radians();
            let p = [c[0] + 8.0 * t.det_cos(), c[1] + 8.0 * t.det_sin()];
            if let Some((dist, _)) = edge.nearest_side(p, 5.0) {
                worst = worst.max((dist - (8.0 - r0)).abs());
            }
        }
        let mut bad = 0;
        for a in 0..720 {
            let t = (a as f64 * 0.5).to_radians();
            for r in [4.0, 6.0, 7.0, 8.5] {
                let p = [c[0] + r * t.det_cos(), c[1] + r * t.det_sin()];
                let got = edge.nearest_side(p, 5.0);
                let ok = match got {
                    Some((dd, side)) => side == (r > r0) && (dd - (r - r0).abs()).abs() < 0.05,
                    None => false,
                };
                if !ok {
                    bad += 1;
                }
            }
        }
        assert_eq!(bad, 0, "points read on the wrong side or at the wrong distance");
        let region = vec![vec![[0.25, 0.25], [19.75, 0.25], [19.75, 19.75], [0.25, 19.75]]];
        let band = EdgeBand { width: 3.0, tool_diameter: 10.0 };
        let Planned::Band(b) = plan(&region, &sp, &band, 1.0, 0.01, true, false, Some(&steep), None, None, Stop::NEVER).unwrap() else { panic!() };
        for run in &b.runs {
            let rr: Vec<f64> = run.iter().map(|p| (p[0] - c[0]).det_hypot(p[1] - c[1])).collect();
            let lo = rr.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = rr.iter().copied().fold(0.0, f64::max);
            // Round to the fit (half the tolerance each way) and the edge's own fit.
            assert!(hi - lo < 0.03, "loop wavy: radius {lo:.3}..{hi:.3}");
            assert!(is_closed(run));
        }
        assert!(b.runs.len() >= 3, "{} loops", b.runs.len());
        assert!(worst < 0.05, "edge off a circle by {worst}");
    }

    #[test]
    fn a_strip_too_narrow_for_long_parallel_passes_is_filled_with_loops() {
        // Steep from x = 0 to 4 and from 13 to 20: a shallow strip 9 wide. The band (2 wide from
        // each side) leaves about 5 between, under min_run = max(D/2, 2w) for a 12 mm tool: the
        // loops go on to the strip's middle. For a 2 mm tool (min_run 2) the middle is left to
        // the parallel passes.
        let (n, m) = (20, 20);
        let shallow: Vec<bool> = (0..n * m).map(|k| (4..13).contains(&(k / m))).collect();
        let sp = Split::for_tests([0.0, 0.0], 1.0, n, m, shallow);
        let w = 1.0;
        let strip_region = vec![vec![[0.5, 0.5], [19.5, 0.5], [19.5, 19.5], [0.5, 19.5]]];
        let middle: Vec<[f64; 2]> = (0..=10).flat_map(|i| (0..=10).map(move |j| [6.5 + 0.4 * i as f64, 4.0 + 1.2 * j as f64])).collect();
        let covered = |b: &Band| middle.iter().filter(|&&p| b.index.near(p, 0.5 * w + b.cell + 0.02, &|_| false).is_finite()).count();
        let wide = EdgeBand { width: 2.0, tool_diameter: 12.0 };
        let Planned::Band(b) = plan(&strip_region, &sp, &wide, w, 0.01, true, false, None, None, None, Stop::NEVER).unwrap() else {
            panic!("no band")
        };
        assert_eq!(covered(&b), middle.len(), "loops fill the narrow strip");
        let small = EdgeBand { width: 2.0, tool_diameter: 2.0 };
        let Planned::Band(c) = plan(&strip_region, &sp, &small, w, 0.01, true, false, None, None, None, Stop::NEVER).unwrap() else {
            panic!("no band")
        };
        assert!(covered(&c) < middle.len() / 2, "the strip's middle stays parallel: {} of {}", covered(&c), middle.len());
        assert!(c.runs.len() < b.runs.len());
    }

    #[test]
    fn distances_to_marked_corners_are_exact() {
        // A 7 x 5 grid of cell 0.5 with two marked corners.
        let (n, m) = (7, 5);
        let mut marked = vec![false; n * m];
        marked[m + 1] = true;
        marked[5 * m + 4] = true;
        let d = distance_to(&marked, n, m, 0.5);
        for a in 0..n {
            for b in 0..m {
                let want = [(1.0, 1.0), (5.0, 4.0)]
                    .iter()
                    .map(|&(x, y): &(f64, f64)| (a as f64 - x).det_hypot(b as f64 - y) * 0.5)
                    .fold(f64::INFINITY, f64::min);
                assert!((d[a * m + b] - want).abs() < 1e-9, "{a} {b}: {} vs {want}", d[a * m + b]);
            }
        }
        assert!(distance_to(&[false; 6], 2, 3, 1.0).iter().all(|v| v.is_infinite()));
    }
}
