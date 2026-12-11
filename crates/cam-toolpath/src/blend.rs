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
/// A dropped stretch of a pass shorter than this many stepovers (or than `fill`, what a new entry
/// costs) is cut after all.
const SHORT_GAP: f64 = 4.0;
/// A side of a blended pass is cut when some point of it stands further than this share of the
/// stepover off the floor already cut.
const KEEP_SHARE: f64 = 0.75;

/// One pass: the closed loops cut, the open runs cut (stretches of a blended pass where it takes
/// real material, the rest of it lying close to floor already cut), and, for an offset ring, the
/// region it bounds (the floor still to cut when the tool reaches it, islands as holes; empty for
/// a blended pass).
#[derive(Clone, Debug, Default)]
pub(crate) struct Pass {
    pub bounded: Vec<Region2>,
    pub loops: Vec<Loop2>,
    pub runs: Vec<Vec<Seg2>>,
}

impl Pass {
    /// Every side the pass cuts.
    fn sides(&self) -> impl Iterator<Item = &Seg2> {
        self.loops.iter().flat_map(|lp| lp.segs.iter()).chain(self.runs.iter().flatten())
    }
}

/// The passes of `piece` (a piece of the tool-centre region with at least one island), the wall's
/// first and the islands' last (`fill`: the length of cut a new entry costs, below which a dropped
/// stretch is cut anyway): every pass within the stepover `s` of the next both ways (a
/// level added between two that stand further apart anywhere, corners included), no two passes
/// crossing, and every floor point within `r` of a pass. `None` when that can't be had (the
/// caller cuts the piece in offset rings).
pub(crate) fn passes(piece: &Region2, r: f64, s: f64, fill: f64, stop: Stop) -> Result<Option<Vec<Pass>>, ToolpathError> {
    if piece.holes.is_empty() || !(s.is_finite() && s > 0.0 && r.is_finite() && r > 0.0) {
        return Ok(None);
    }
    let Some(field) = Field::new(piece, s, stop)? else { return Ok(None) };
    let n0 = ((field.widest / s).ceil() as usize).max(1);
    if n0 > MAX_PASSES {
        return Ok(None);
    }
    // From the wall's loop inward, each next level as far on as keeps it within the stepover of
    // the last both ways (Vera and Ben on the plan: the level sets spread where the wall and the
    // island don't face each other, and the wall's sharp corners stand off the rounded passes
    // inside them), the islands' loops last.
    let h = (s / 16.0).min(field.cell);
    let mut levels: Vec<(f64, Vec<Loop2>)> = vec![(0.0, vec![piece.outer.clone()])];
    let mut step = 1.0 / n0 as f64;
    while let Some((ta, la)) = levels.last() {
        stop.check()?;
        let ta = *ta;
        if ta >= 1.0 {
            break;
        }
        let tb = (ta + step).min(1.0);
        let lb = if tb >= 1.0 { Some(piece.holes.clone()) } else { level(piece, &field, tb, stop)? };
        let ok = lb.as_ref().is_some_and(|lb| within(&field, la, lb, s, h) && within(&field, lb, la, s, h));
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
    // Cut only where the passes take real material; the whole loops when that can't be had.
    let made = match trimmed(&field, &levels, s, h, fill) {
        Some(made) => made,
        None => levels.into_iter().map(|(_, loops)| Pass { loops, ..Pass::default() }).collect(),
    };
    if cover_left(&field, &made, r, stop)? > LEFTOVER_AREA {
        return Ok(None);
    }
    Ok(Some(made))
}

/// `f` on a grid over the piece, and the widest wall-to-island gap seen.
struct Field<'a> {
    piece: &'a Region2,
    /// The piece's loops as polygons for the inside tests (as [`Loop2Geom::contains`] makes them,
    /// once).
    outer_ring: solidcraft_math::Ring<Vec2>,
    hole_rings: Vec<solidcraft_math::Ring<Vec2>>,
    origin: Vec2,
    cell: f64,
    nx: usize,
    ny: usize,
    values: Vec<f64>,
    widest: f64,
}

impl<'a> Field<'a> {
    fn new(piece: &'a Region2, s: f64, stop: Stop) -> Result<Option<Field<'a>>, ToolpathError> {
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
        let outer_ring = piece.outer.polyline(INSIDE_TOL);
        let hole_rings: Vec<_> = piece.holes.iter().map(|h| h.polyline(INSIDE_TOL)).collect();
        let (nx, ny) = ((w / cell).ceil() as usize + 5, (h / cell).ceil() as usize + 5);
        let mut values = vec![0.0; nx * ny];
        let mut widest: f64 = 0.0;
        for j in 0..ny {
            stop.check()?;
            for i in 0..nx {
                let p = Vec2::new(origin.x + i as f64 * cell, origin.y + j as f64 * cell);
                let (v, gap) = value(piece, &outer_ring, &hole_rings, p);
                values[j * nx + i] = v;
                if let Some(g) = gap {
                    widest = widest.max(g);
                }
            }
        }
        if widest <= 0.0 {
            return Ok(None);
        }
        Ok(Some(Field { piece, outer_ring, hole_rings, origin, cell, nx, ny, values, widest }))
    }

    /// The grid's width and height.
    fn span(&self) -> Vec2 {
        Vec2::new((self.nx - 1) as f64 * self.cell, (self.ny - 1) as f64 * self.cell)
    }

    /// `f` at `p`.
    fn value(&self, p: Vec2) -> f64 {
        value(self.piece, &self.outer_ring, &self.hole_rings, p).0
    }

    fn at(&self, i: usize, j: usize) -> f64 {
        self.values[j * self.nx + i]
    }

    fn node(&self, i: usize, j: usize) -> Vec2 {
        Vec2::new(self.origin.x + i as f64 * self.cell, self.origin.y + j as f64 * self.cell)
    }
}

/// `f` at `p` (below 0 outside the outer loop, above 1 inside an island, continuous across both)
/// and, inside the piece, the wall-to-island gap `dO + dI` there.
fn value(piece: &Region2, outer: &solidcraft_math::Ring<Vec2>, holes: &[solidcraft_math::Ring<Vec2>], p: Vec2) -> (f64, Option<f64>) {
    let d_out = piece.outer.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    if !outer.contains(p) {
        return (-d_out, None);
    }
    let mut d_in = f64::INFINITY;
    for (hole, ring) in piece.holes.iter().zip(holes) {
        let d = hole.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
        if ring.contains(p) {
            return (1.0 + d, None);
        }
        d_in = d_in.min(d);
    }
    let gap = d_out + d_in;
    if !(gap > 0.0) {
        return (0.0, None);
    }
    (d_out / gap, Some(gap))
}

/// The level set `f = t` (`0 < t < 1`) as loops, each proved inside the piece: no side of it
/// crosses or touches the wall's loop or an island's, and a corner of it lies on the floor, so
/// the whole loop does; every island lies inside the loops round the islands. `None` when a loop
/// leaves the piece or an island is left out.
fn level(piece: &Region2, field: &Field, t: f64, stop: Stop) -> Result<Option<Vec<Loop2>>, ToolpathError> {
    stop.check()?;
    let outer_ccw = piece.outer.is_ccw();
    let loops = level_set(field, t, stop)?;
    if loops.is_empty() {
        return Ok(None);
    }
    let walls = Sides::new(field, field.cell.max(1e-3) * 8.0, std::iter::once(&piece.outer).chain(piece.holes.iter()).map(|lp| (0, lp)));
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
    for hole in &piece.holes {
        let Some(at) = hole.segs.first().map(|s| s.start()) else { continue };
        let inside = loops.iter().filter(|lp| lp.is_ccw() == outer_ccw && lp.contains(at)).count();
        if inside % 2 == 0 {
            return Ok(None);
        }
    }
    Ok(Some(loops))
}

/// Every side of `loops` in buckets `size` wide over the field's grid: a side within `size` of a
/// point is in the point's bucket or one next to it.
struct Sides {
    origin: Vec2,
    size: f64,
    nx: usize,
    ny: usize,
    buckets: Vec<Vec<(usize, Seg2)>>,
}

impl Sides {
    fn new<'l>(field: &Field, size: f64, loops: impl Iterator<Item = (usize, &'l Loop2)>) -> Sides {
        let span = field.span();
        let (nx, ny) = (((span.x / size).ceil() as usize + 1).min(4096), ((span.y / size).ceil() as usize + 1).min(4096));
        let size = size.max(span.x / (nx - 1).max(1) as f64).max(span.y / (ny - 1).max(1) as f64);
        let mut sides = Sides { origin: field.origin, size, nx, ny, buckets: vec![Vec::new(); nx * ny] };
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
                self.buckets[j * self.nx + i].push((tag, seg));
            }
        }
    }

    /// The distance from `p` to the nearest side, or the bucket size when none is nearer.
    fn distance(&self, p: Vec2) -> f64 {
        self.around(p).map(|(_, seg)| seg.distance_to(p)).fold(self.size, f64::min)
    }

    fn cell(&self, p: Vec2) -> (usize, usize) {
        let at = |v: f64, n: usize| ((v.max(0.0) / self.size) as usize).min(n - 1);
        (at(p.x - self.origin.x, self.nx), at(p.y - self.origin.y, self.ny))
    }

    /// The sides in `p`'s bucket and those next to it.
    fn around(&self, p: Vec2) -> impl Iterator<Item = &(usize, Seg2)> {
        let (ci, cj) = self.cell(p);
        let (nx, ny) = (self.nx, self.ny);
        (cj.saturating_sub(1)..=(cj + 1).min(ny - 1))
            .flat_map(move |y| (ci.saturating_sub(1)..=(ci + 1).min(nx - 1)).map(move |x| y * nx + x))
            .flat_map(|k| self.buckets[k].iter())
    }

    /// The sides in every bucket the box of `p`-`q` meets, and those next to them.
    fn along(&self, p: Vec2, q: Vec2) -> impl Iterator<Item = &(usize, Seg2)> {
        let (i0, j0) = self.cell(Vec2::new(p.x.min(q.x), p.y.min(q.y)));
        let (i1, j1) = self.cell(Vec2::new(p.x.max(q.x), p.y.max(q.y)));
        let nx = self.nx;
        (j0.saturating_sub(1)..=(j1 + 1).min(self.ny - 1))
            .flat_map(move |y| (i0.saturating_sub(1)..=(i1 + 1).min(nx - 1)).map(move |x| y * nx + x))
            .flat_map(|k| self.buckets[k].iter())
    }

    /// Whether a side lies within `d` (no more than the bucket size) of `p`.
    fn near(&self, p: Vec2, d: f64) -> bool {
        self.around(p).any(|(_, seg)| seg.distance_to(p) <= d)
    }
}

/// The passes cut only where they take real material (Bench Ben on the plan: where the boss
/// stands near the wall the passes bunch up, every one a whole loop round it). In cutting order,
/// one pass in from the islands outward, a side of a pass is kept when some point of it stands
/// more than half the stepover off everything cut before it, and a kept stretch takes one side
/// more at each end, so it starts and ends next to cut floor. The wall's and the islands' loops
/// and the first pass are kept whole. Every point kept must be within the stepover of what was cut
/// before it; `None` when not (the whole loops are cut instead).
fn trimmed(field: &Field, levels: &[(f64, Vec<Loop2>)], s: f64, h: f64, fill: f64) -> Option<Vec<Pass>> {
    let last = levels.len().checked_sub(1)?;
    let mut out: Vec<Pass> = levels.iter().map(|_| Pass::default()).collect();
    let mut cut = Sides::new(field, s, std::iter::empty());
    let mut first = true;
    let samples = |seg: Seg2| {
        let n = (seg.length() / h).ceil().max(1.0) as usize;
        (0..=n).map(move |i| seg.point_at(i as f64 / n as f64))
    };
    let order: Vec<usize> = (0..last).rev().chain([last]).collect();
    for k in order {
        let whole = first || k == 0 || k == last;
        let mut pass = Pass::default();
        // Looking one pass ahead: a point of the next pass further than the stepover from all cut
        // so far needs this pass's side nearest it, kept or not.
        let mut needed = std::collections::HashSet::new();
        if !whole && k >= 1 {
            let mut mine = Sides::new(field, s, std::iter::empty());
            for (li, lp) in levels[k].1.iter().enumerate() {
                for (si, seg) in lp.segs.iter().enumerate() {
                    mine.push(li << 32 | si, *seg);
                }
            }
            for q in levels[k - 1].1.iter().flat_map(|lp| lp.segs.iter()).copied().flat_map(samples) {
                if cut.distance(q) <= s - 0.5 * h {
                    continue;
                }
                let nearest = mine.around(q).map(|(tag, seg)| (seg.distance_to(q), *tag)).min_by(|a, b| a.0.total_cmp(&b.0));
                match nearest {
                    Some((d, tag)) if d <= s - 0.5 * h => {
                        needed.insert((tag >> 32, tag & 0xffff_ffff));
                    }
                    _ => return None,
                }
            }
        }
        for (li, lp) in levels[k].1.iter().enumerate() {
            let n = lp.segs.len();
            let keep: Vec<bool> = if whole {
                vec![true; n]
            } else {
                let far: Vec<bool> = lp.segs.iter().map(|seg| samples(*seg).any(|q| cut.distance(q) > KEEP_SHARE * s)).collect();
                let mut keep: Vec<bool> = (0..n).map(|i| far[i] || needed.contains(&(li, i)) || far[(i + 1) % n] || far[(i + n - 1) % n]).collect();
                // A short dropped stretch between kept ones is cut too: one longer run beats a
                // lift and a new entry.
                if let Some(start) = (0..n).find(|&i| keep[i]) {
                    let mut i = 0;
                    while i < n {
                        let at = (start + i) % n;
                        if keep[at] {
                            i += 1;
                            continue;
                        }
                        let gap: Vec<usize> = (i..n).map(|d| (start + d) % n).take_while(|&j| !keep[j]).collect();
                        if gap.iter().map(|&j| lp.segs[j].length()).sum::<f64>() < fill.max(SHORT_GAP * s) {
                            for &j in &gap {
                                keep[j] = true;
                            }
                        }
                        i += gap.len();
                    }
                }
                keep
            };
            if keep.iter().all(|k| *k) {
                pass.loops.push(lp.clone());
                continue;
            }
            // Kept stretches, each from a kept side after a dropped one.
            for start in (0..n).filter(|&i| keep[i] && !keep[(i + n - 1) % n]) {
                let run: Vec<Seg2> = (0..n).map(|d| (start + d) % n).take_while(|&i| keep[i]).map(|i| lp.segs[i]).collect();
                pass.runs.push(run);
            }
        }
        if !first && pass.sides().copied().flat_map(samples).any(|q| cut.distance(q) > s - 0.5 * h) {
            return None;
        }
        for seg in pass.sides() {
            cut.push(k, *seg);
        }
        out[k] = pass;
        first = false;
    }
    Some(out)
}

/// Whether every point of `a` lies within `s` of `b`: samples along `a` at most `h` apart, each
/// within `s - h/2` of `b` (a point between two samples is within `h/2` of one).
fn within(field: &Field, a: &[Loop2], b: &[Loop2], s: f64, h: f64) -> bool {
    let sides = Sides::new(field, s, b.iter().map(|lp| (0, lp)));
    let need = s - 0.5 * h;
    a.iter().flat_map(|lp| lp.segs.iter()).all(|seg| {
        let n = (seg.length() / h).ceil().max(1.0) as usize;
        (0..=n).all(|i| sides.near(seg.point_at(i as f64 / n as f64), need))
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

/// The floor (mm², sampled) that no pass is proved to reach. Every point of the piece must lie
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
    for seg in passes.iter().flat_map(Pass::sides) {
        sides.push(0, *seg);
    }
    let mut missed = 0usize;
    for j in 0..ny {
        stop.check()?;
        for i in 0..nx {
            let q = Vec2::new(lo.x + i as f64 * h, lo.y + j as f64 * h);
            if !field.outer_ring.contains(q) || field.hole_rings.iter().any(|hole| hole.contains(q)) {
                continue;
            }
            if !sides.near(q, need) {
                missed += 1;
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
        for i in 0..nx - 1 {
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
mod tests {
    use super::*;

    /// A 94 x 54 tool-centre piece with a round island of radius 13 off its middle, as the pocket
    /// test's 100 x 60 pocket round a boss of radius 10 makes it for a 6 mm tool.
    fn boss_piece() -> Region2 {
        let (a, b, c, d) = (Vec2::new(3.0, 3.0), Vec2::new(97.0, 3.0), Vec2::new(97.0, 57.0), Vec2::new(3.0, 57.0));
        let outer = Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] };
        Region2 { outer, holes: vec![Loop2::circle(Vec2::new(62.0, 28.0), 13.0).reversed()] }
    }

    #[test]
    fn every_kept_stretch_is_within_the_stepover_of_what_was_cut_before_it() {
        // Checked by brute force here, apart from the bucketed check the blend makes: in cutting
        // order (one pass in from the island out to the wall, the island's loop last), each side
        // of a pass after the first, sampled every 0.05 mm, within the stepover of a side cut
        // before it.
        let s = 2.4;
        let made = passes(&boss_piece(), 3.0, s, 0.0, Stop::NEVER).unwrap().unwrap();
        let last = made.len() - 1;
        assert!(made.iter().any(|p| !p.runs.is_empty()), "some pass is cut only in part");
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
