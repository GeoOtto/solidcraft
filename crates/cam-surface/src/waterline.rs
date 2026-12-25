//! Where the tool's tip may be at one height: the set `{(x, y) : drop(x, y) <= z}` over an area,
//! as closed loops of straight lines that lie **inside** that set (Verify Vera, 2026-12-05: a fitted
//! boundary errs toward leaving material, never toward cutting into the part).
//!
//! How it is proved: the area is split into square cells, a quadtree. A cell counts as allowed only
//! when the tool widened by the cell's half-diagonal, dropped at the cell's centre, stays at or
//! below `z`: every placement of the tool in the cell is inside that widened tool, so the whole cell
//! is allowed. A cell where a face point found under the plain tool at its centre stays above `z`
//! from every placement in the cell is not allowed, and is not looked at further. Every other cell
//! is halved down to `cell` and then counted as not allowed, which only leaves material. The allowed cells' outline is traced, then straightened: a run of outline
//! points is replaced by one line only when every point it skips lies outside the line (so the
//! line cuts area off, never adds it) and the line crosses no cell that is not allowed. So every
//! loop lies in the allowed cells, and those lie in the allowed set.
//!
//! Loops: the allowed region is on each loop's left (outer loops counter-clockwise, holes
//! clockwise). Every line is at least one cell long, and a cell is at least [`MIN_SEGMENT`], the
//! kernel's limit for planar regions (agreed with the 2.5D thread, 2026-12-05). The loops are
//! fitted to the cells, so they stand up to a cell's diagonal inside the true boundary: right for
//! roughing levels; a finishing contour refines its points on the faces themselves.

use std::collections::HashMap;

use crate::path::widened;
use crate::search;
use crate::stack::Piece;
use crate::{Stack, Stop, SurfaceError, search::Surface};

/// Shortest line the straightening makes when it can (mm).
pub const MIN_SEGMENT: f64 = 0.05;
/// Most cells of one level's grid (memory bound).
pub const MAX_CELLS: usize = 1 << 26;
/// Most cells [`cell_for`] splits an area into: about 24 x 16 in at 0.004 in. Each level's time and
/// memory go with its cells.
const PICKED_CELLS: f64 = 24_000_000.0;
/// Furthest an outline point a straightened line skips may lie from it, in cells.
const MAX_CUT_OFF: f64 = 1.0;
/// Furthest a straightened line reaches along the outline, in outline points.
const MAX_SHORTCUT: usize = 256;

/// How many cells of a column [`trace`] looks at together.
const ALIKE: usize = 64;

/// The loops of the allowed region at one height.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Level {
    /// Closed loops (the first point is not repeated), the allowed region on each one's left.
    pub loops: Vec<Vec<[f64; 2]>>,
    /// Cells whose drop could not be settled (still never below; left as not allowed).
    pub unsettled: Vec<[f64; 2]>,
    /// How many drops were asked, for budgets.
    pub drops: usize,
    /// Read from every cell at once ([`level_quick`]): what its cells hash to, so that two heights
    /// can be told to have the same cells. A height's allowed cells are among those of every
    /// height above it, so all the heights between two such have them too.
    pub cells: Option<u64>,
}

/// A grid of `n × m` square cells of side `cell` from `origin`.
struct Grid {
    origin: [f64; 2],
    cell: f64,
    n: usize,
    m: usize,
    allowed: Vec<bool>,
}

impl Grid {
    fn at(&self, i: i64, j: i64) -> bool {
        i >= 0 && j >= 0 && (i as usize) < self.n && (j as usize) < self.m && self.allowed[i as usize * self.m + j as usize]
    }
    fn point(&self, i: i64, j: i64) -> [f64; 2] {
        [self.origin[0] + i as f64 * self.cell, self.origin[1] + j as f64 * self.cell]
    }
}

/// The cell to read the area `min..max` in: `cell`, or a coarser one where the area is too big for
/// it (George, 2026-12-23: a 2 in face mill on a part some 30 in long made no toolpath). A level
/// read in coarser cells only ever leaves more material.
#[must_use]
pub fn cell_for(min: [f64; 2], max: [f64; 2], cell: f64) -> f64 {
    let (w, h) = (max[0] - min[0], max[1] - min[1]);
    if !(w.is_finite() && h.is_finite() && cell.is_finite() && w > 0.0 && h > 0.0 && cell > 0.0) {
        return cell;
    }
    let mut cell = cell;
    loop {
        let over = (w / cell).ceil() * (h / cell).ceil() / PICKED_CELLS;
        if over <= 1.0 || !over.is_finite() {
            return cell;
        }
        cell *= over.sqrt().max(1.001);
    }
}

/// The allowed region of `stack` over `part` at tip height `z`, within the rectangle `min..max`
/// (XY), resolved to `cell` (mm). `tolerance` is the drops' tolerance.
#[allow(clippy::too_many_arguments)]
pub fn level(
    part: &dyn Surface,
    stack: &Stack,
    z: f64,
    min: [f64; 2],
    max: [f64; 2],
    cell: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<Level, SurfaceError> {
    level_with(part, stack, z, min, max, cell, tolerance, stop, false, None)
}

/// [`level`] where the tool's height is known at places on the way (`known`, on the same cells):
/// the same outline, with nothing asked where one of them already stands over `z`. A long holder
/// low over a tall part is held by thousands of faces wherever it is asked, and all of the solid
/// ground under it was (a 1/16 in ball's Steep and Shallow took minutes, 2026-12-25).
#[allow(clippy::too_many_arguments)]
pub(crate) fn level_over(
    part: &dyn Surface,
    stack: &Stack,
    z: f64,
    min: [f64; 2],
    max: [f64; 2],
    cell: f64,
    tolerance: f64,
    known: &Heights,
    stop: Stop,
) -> Result<Level, SurfaceError> {
    level_with(part, stack, z, min, max, cell, tolerance, stop, false, Some(known))
}

/// How high the tool rests, or a smaller one, at the corners of a grid of cells: `rows[i][j]` at
/// `origin + (i, j) cell`, to within `within`; minus infinity where it isn't known.
#[derive(Clone, Debug, Default)]
pub(crate) struct Heights {
    pub(crate) origin: [f64; 2],
    pub(crate) cell: f64,
    pub(crate) rows: Vec<Vec<f64>>,
    pub(crate) within: f64,
}

impl Heights {
    /// About how high the tip rests at `p`: the lowest of the corners round it, `None` where one of
    /// them isn't known. A guess to start looking from, never an answer.
    pub(crate) fn about(&self, p: [f64; 2]) -> Option<f64> {
        let at = |k: usize| {
            let v = ((p[k] - self.origin[k]) / self.cell).floor();
            (v >= 0.0).then_some(v as usize)
        };
        let (i, j) = (at(0)?, at(1)?);
        let mut low = f64::INFINITY;
        for row in self.rows.get(i..i.checked_add(2)?)? {
            for &z in row.get(j..j.checked_add(2)?)? {
                low = low.min(z);
            }
        }
        low.is_finite().then_some(low)
    }
}

/// Which blocks of a level's cells may have an allowed one: sums over the cells before each.
struct Open {
    m: usize,
    sums: Vec<u32>,
}

impl Open {
    /// `None` when the heights stand on other corners than the level's cells (`n × m` from `min`).
    fn of(known: &Heights, z: f64, min: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Open> {
        if !(known.cell == cell && known.within.is_finite()) {
            return None;
        }
        let off = [0, 1].map(|k| (min[k] - known.origin[k]) / cell);
        if off.iter().any(|o| !((o - o.round()).abs() < 1e-6 && o.abs() < 1e9)) {
            return None;
        }
        let off = off.map(|o| o.round() as i64);
        // A cell is allowed when the tool may stand anywhere in it, its corners too.
        let held = |i: usize, j: usize| {
            let at = |v: usize, o: i64| usize::try_from(v as i64 + o).ok();
            let height = at(i, off[0]).and_then(|i| known.rows.get(i)).zip(at(j, off[1])).and_then(|(row, j)| row.get(j));
            height.is_some_and(|h| *h > z + 2.0 * known.within)
        };
        let over: Vec<Vec<bool>> = (0..=n).map(|i| (0..=m).map(|j| held(i, j)).collect()).collect();
        let mut sums = vec![0u32; (n + 1) * (m + 1)];
        for (i, two) in over.windows(2).enumerate() {
            let [low, high] = two else { continue };
            let mut row = 0u32;
            for (j, (a, b)) in low.windows(2).zip(high.windows(2)).enumerate() {
                row += u32::from(!a.iter().chain(b).any(|held| *held));
                let before = sums.get(i * (m + 1) + j + 1).copied().unwrap_or(0);
                if let Some(sum) = sums.get_mut((i + 1) * (m + 1) + j + 1) {
                    *sum = before + row;
                }
            }
        }
        Some(Open { m, sums })
    }

    /// Whether any cell of `i0..i1` by `j0..j1` may be allowed.
    fn any(&self, [i0, i1]: [usize; 2], [j0, j1]: [usize; 2]) -> bool {
        let at = |i: usize, j: usize| u64::from(self.sums.get(i * (self.m + 1) + j).copied().unwrap_or(0));
        at(i1, j1) + at(i0, j0) > at(i0, j1) + at(i1, j0)
    }
}

/// [`level`] for roughing: where the surface can say every cell at once
/// ([`Surface::level_cells`]) that is taken, which is much quicker and only ever allows less (by
/// up to about a cell and a half more than the place-by-place way). Finishing outlines that are
/// refined afterwards keep to [`level`].
#[allow(clippy::too_many_arguments)]
pub fn level_quick(
    part: &dyn Surface,
    stack: &Stack,
    z: f64,
    min: [f64; 2],
    max: [f64; 2],
    cell: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<Level, SurfaceError> {
    level_with(part, stack, z, min, max, cell, tolerance, stop, true, None)
}

#[allow(clippy::too_many_arguments)]
fn level_with(
    part: &dyn Surface,
    stack: &Stack,
    z: f64,
    min: [f64; 2],
    max: [f64; 2],
    cell: f64,
    tolerance: f64,
    stop: Stop,
    quick: bool,
    known: Option<&Heights>,
) -> Result<Level, SurfaceError> {
    for (name, v) in [("height", z), ("cell size", cell), ("tolerance", tolerance)] {
        if !v.is_finite() {
            return Err(SurfaceError::Parameter { name, value: v });
        }
    }
    // Every line joins two different grid corners, so a cell of at least MIN_SEGMENT keeps every
    // line at least that long.
    if !(cell >= MIN_SEGMENT && tolerance > 0.0) {
        return Err(SurfaceError::Parameter { name: "cell size", value: cell });
    }
    let (w, h) = (max[0] - min[0], max[1] - min[1]);
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(SurfaceError::Parameter { name: "area", value: w.min(h) });
    }
    let n = (w / cell).ceil() as usize;
    let m = (h / cell).ceil() as usize;
    if n.checked_mul(m).is_none_or(|cells| cells > MAX_CELLS) {
        return Err(SurfaceError::Parameter { name: "grid for this area (too fine for its size)", value: cell });
    }
    let mut grid = Grid { origin: min, cell, n, m, allowed: vec![false; n * m] };
    let mut out = Level::default();
    // A surface that can say every cell at once is asked first.
    if quick && let Some(cells) = part.level_cells(stack, z, min, cell, n, m) {
        stop.check()?;
        // Every cell is settled this way and no drop is asked, so `unsettled` stays empty and
        // `drops` 0.
        grid.allowed = cells;
        out.cells = Some(hash_of(&grid.allowed));
        out.loops = trace(&grid).into_iter().map(|lp| straighten(&grid, lp)).filter(|lp| lp.len() >= 3).collect();
        return Ok(out);
    }
    // Quadtree over a power-of-two block of cells. The top of the tree is walked here; each block
    // of `SPREAD` cells a side or less is then worked through on its own, on every core at once
    // (a block's answer depends on nothing outside it), and the blocks' answers are put together
    // in the order one walk of the whole tree meets them.
    let open = known.and_then(|known| Open::of(known, z, min, cell, n, m));
    let open = open.as_ref();
    let side = n.max(m).next_power_of_two();
    let spread = (side / SPREAD_BLOCKS).max(1);
    let flag = stop.flag();
    let mut top = Walk::default();
    let mut blocks: Vec<(usize, usize, usize)> = Vec::new();
    walk(part, stack, z, min, cell, n, m, tolerance, (0, 0, side), spread, open, &mut top, Some(&mut blocks), stop)?;
    let walked = solidcraft_cam_par::try_map(blocks.len(), |k| {
        let mut w = Walk::default();
        if let Some(&block) = blocks.get(k) {
            walk(part, stack, z, min, cell, n, m, tolerance, block, 0, open, &mut w, None, Stop::quiet(flag))?;
        }
        Ok(w)
    })?;
    for w in std::iter::once(top).chain(walked) {
        out.drops += w.drops;
        out.unsettled.extend(w.unsettled);
        for (i, j, s) in w.allowed {
            for a in i..(i + s).min(n) {
                for b in j..(j + s).min(m) {
                    if let Some(c) = grid.allowed.get_mut(a * m + b) {
                        *c = true;
                    }
                }
            }
        }
    }
    out.loops = trace(&grid).into_iter().map(|lp| straighten(&grid, lp)).filter(|lp| lp.len() >= 3).collect();
    Ok(out)
}

/// A hash of `cells`, the same on every run and every number of cores.
fn hash_of(cells: &[bool]) -> u64 {
    let lines: Vec<u64> = solidcraft_cam_par::map(cells.len().div_ceil(HASHED), |k| {
        let line = &cells[k * HASHED..((k + 1) * HASHED).min(cells.len())];
        line.chunks(64).fold(0xcbf2_9ce4_8422_2325_u64, |h, c| mixed(h ^ c.iter().fold(0, |w, &b| w << 1 | u64::from(b))))
    });
    lines.iter().fold(cells.len() as u64, |h, &l| mixed(h ^ l))
}

/// How many cells [`hash_of`] takes in one go.
const HASHED: usize = 1 << 16;

/// Every bit of `h` spread over all of it, one to one (the finish of splitmix64).
fn mixed(h: u64) -> u64 {
    let h = h.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/// How many blocks a side the top of a level's quadtree is cut into for the cores (so up to its
/// square of pieces of work).
const SPREAD_BLOCKS: usize = 8;

/// What a walk of part of a level's quadtree found: the blocks of cells proved allowed
/// (`(i, j, side)`), the cells left unsettled and the drops asked.
#[derive(Default)]
struct Walk {
    allowed: Vec<(usize, usize, usize)>,
    unsettled: Vec<[f64; 2]>,
    drops: usize,
}

/// How wide (mm, radius) the pin is that looks straight under a block's centre.
const PIN: f64 = 0.01;

/// A flat pin on the axis, as low as each group's lowest piece: it only says where to look.
fn pin(stack: &Stack) -> Stack {
    let one = |pieces: &[Piece]| {
        let low = pieces.iter().map(|p| p.lift).fold(f64::INFINITY, f64::min);
        pieces.first().map(|p| Piece { lift: low, flat: PIN, corner: 0.0, slope: 0.0, radius: PIN, part: p.part }).into_iter().collect()
    };
    Stack { pieces: one(&stack.pieces), groups: stack.groups.iter().map(|g| one(g)).collect() }
}

/// Walks the quadtree below `root` (`(i, j, side)`, in cells). A block of `defer` cells a side or
/// less is not worked through but listed in `deferred`, in the order the walk comes to it.
#[allow(clippy::too_many_arguments)]
fn walk(
    part: &dyn Surface,
    stack: &Stack,
    z: f64,
    min: [f64; 2],
    cell: f64,
    n: usize,
    m: usize,
    tolerance: f64,
    root: (usize, usize, usize),
    defer: usize,
    open: Option<&Open>,
    out: &mut Walk,
    mut deferred: Option<&mut Vec<(usize, usize, usize)>>,
    stop: Stop,
) -> Result<(), SurfaceError> {
    let mut work = vec![root];
    let pin = pin(stack);
    let mut widened_cache: HashMap<usize, Stack> = HashMap::new();
    while let Some((i, j, s)) = work.pop() {
        if i >= n || j >= m || open.is_some_and(|open| !open.any([i, (i + s).min(n)], [j, (j + s).min(m)])) {
            continue;
        }
        if s <= defer
            && let Some(d) = deferred.as_deref_mut()
        {
            d.push((i, j, s));
            continue;
        }
        out.drops += 1;
        if out.drops.is_multiple_of(256) {
            stop.check()?;
        }
        let half = 0.5 * s as f64 * cell;
        let centre = [min[0] + (i as f64) * cell + half, min[1] + (j as f64) * cell + half];
        let wide = widened_cache.entry(s).or_insert_with(|| widened(stack, half * std::f64::consts::SQRT_2));
        // Proved not allowed: a face point holds the plain tool at the centre above `z` by more
        // than moving anywhere in the cell can gain (the tool's height there grows with the
        // distance, and a point in the cell is at most `reach` further from it).
        if s > 1 {
            let reach = half * std::f64::consts::SQRT_2;
            // Asked first straight under the centre, where one face point rules out the largest
            // block: the whole tool may be held by any point under it, and one near its rim rules
            // out none, so a solid stretch would be halved down to its cells.
            let mut ruled_out = false;
            for tool in [&pin, stack] {
                if let search::Fit::Above { at, group } = part.fits(tool, centre[0], centre[1], z, tolerance, stop)? {
                    let rho = (at[0] - centre[0]).hypot(at[1] - centre[1]) + reach;
                    if stack.group(group).iter().filter_map(|p| p.height(rho)).any(|h| at[2] - h > z) {
                        ruled_out = true;
                        break;
                    }
                }
            }
            if ruled_out {
                continue;
            }
        }
        match part.fits(wide, centre[0], centre[1], z, tolerance, stop)? {
            search::Fit::Proved => {
                out.allowed.push((i, j, s));
                continue;
            }
            search::Fit::Unsure if s == 1 => out.unsettled.push(centre),
            _ => {}
        }
        if s == 1 {
            continue;
        }
        let k = s / 2;
        for (a, b) in [(i, j), (i + k, j), (i, j + k), (i + k, j + k)] {
            work.push((a, b, k));
        }
    }
    Ok(())
}

/// The outline of the allowed cells: closed loops of grid corners, allowed cells on the left.
fn trace(g: &Grid) -> Vec<Vec<[i64; 2]>> {
    // Directed boundary edges, allowed on the left: from each corner, where it goes. Most cells
    // have cells like themselves all round: those are passed over many at a time.
    let edges = solidcraft_cam_par::map(g.n, |i| {
        let line = |i: usize| g.allowed.get(i * g.m..(i + 1) * g.m);
        let (own, before, after) = (line(i).unwrap_or_default(), i.checked_sub(1).and_then(line), line(i + 1));
        let mut edges: Vec<([i64; 2], [i64; 2])> = Vec::new();
        for lo in (0..g.m).step_by(ALIKE) {
            let hi = (lo + ALIKE).min(g.m);
            let all = |l: Option<&[bool]>| l.and_then(|l| l.get(lo..hi)).is_some_and(|c| c.iter().fold(true, |a, &b| a & b));
            let none = own.get(lo..hi).is_none_or(|c| c.iter().fold(true, |a, &b| a & !b));
            let ends = |j: usize| own.get(j).copied().unwrap_or(false);
            if none || all(Some(own)) && all(before) && all(after) && lo > 0 && ends(lo - 1) && ends(hi) {
                continue;
            }
            let i = i as i64;
            for j in lo as i64..hi as i64 {
                if !g.at(i, j) {
                    continue;
                }
                // Bottom edge (outside below): left to right.
                if !g.at(i, j - 1) {
                    edges.push(([i, j], [i + 1, j]));
                }
                // Right edge: bottom to top.
                if !g.at(i + 1, j) {
                    edges.push(([i + 1, j], [i + 1, j + 1]));
                }
                // Top edge: right to left.
                if !g.at(i, j + 1) {
                    edges.push(([i + 1, j + 1], [i, j + 1]));
                }
                // Left edge: top to bottom.
                if !g.at(i - 1, j) {
                    edges.push(([i, j + 1], [i, j]));
                }
            }
        }
        edges
    });
    joined(edges.into_iter().flatten())
}

/// The closed loops the directed edges (from, to) make, without the corners where one runs
/// straight on.
fn joined(edges: impl Iterator<Item = ([i64; 2], [i64; 2])>) -> Vec<Vec<[i64; 2]>> {
    let mut next: HashMap<[i64; 2], Vec<[i64; 2]>> = HashMap::new();
    for (from, to) in edges {
        next.entry(from).or_default().push(to);
    }
    let mut loops = Vec::new();
    let mut starts: Vec<[i64; 2]> = next.keys().copied().collect();
    starts.sort_unstable();
    for s in starts {
        while next.get(&s).is_some_and(|v| !v.is_empty()) {
            let mut lp = vec![s];
            let mut cur = s;
            let mut prev_dir = [0i64, 0];
            while let Some(outs) = next.get_mut(&cur) {
                if outs.is_empty() {
                    break;
                }
                // At a corner two cells touch diagonally: turn left first, so loops don't cross.
                let pick = if outs.len() > 1 {
                    let left = [-prev_dir[1], prev_dir[0]];
                    outs.iter().position(|o| [o[0] - cur[0], o[1] - cur[1]] == left).unwrap_or(0)
                } else {
                    0
                };
                let to = outs.swap_remove(pick);
                prev_dir = [to[0] - cur[0], to[1] - cur[1]];
                cur = to;
                if cur == s {
                    break;
                }
                lp.push(cur);
            }
            // Drop corners where the outline runs straight on.
            let len = lp.len();
            let kept: Vec<[i64; 2]> = (0..len)
                .filter(|&k| {
                    let (a, b, c) = (lp[(k + len - 1) % len], lp[k], lp[(k + 1) % len]);
                    (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]) != 0
                })
                .map(|k| lp[k])
                .collect();
            if kept.len() >= 4 {
                loops.push(kept);
            }
        }
    }
    loops
}

/// Whether the segment from `a` to `b` (grid corners, in cell units) lies in the closed allowed
/// cells. Exact: between two crossings of grid lines the segment stays in one closed cell (two,
/// when it runs along a grid line, and then either one being allowed holds it), and the midpoint of
/// each such piece says which.
fn segment_in_allowed(g: &Grid, a: [f64; 2], b: [f64; 2]) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let mut ts = vec![0.0, 1.0];
    for (lo, hi, from, d) in [(a[0].min(b[0]), a[0].max(b[0]), a[0], dx), (a[1].min(b[1]), a[1].max(b[1]), a[1], dy)] {
        if d != 0.0 {
            let mut v = lo.floor() + 1.0;
            while v < hi {
                ts.push((v - from) / d);
                v += 1.0;
            }
        }
    }
    ts.sort_by(f64::total_cmp);
    let cells = |v: f64, along: bool| -> [i64; 2] {
        // `along`: the segment runs on this grid line, so the cells on both sides hold it.
        let f = v.floor() as i64;
        if along { [f - 1, f] } else { [f, f] }
    };
    for w in ts.windows(2) {
        if w[1] - w[0] <= 0.0 {
            continue;
        }
        let t = 0.5 * (w[0] + w[1]);
        let (x, y) = (a[0] + dx * t, a[1] + dy * t);
        let is = cells(x, dx == 0.0);
        let js = cells(y, dy == 0.0);
        let held = is.iter().any(|&i| js.iter().any(|&j| g.at(i, j)));
        if !held {
            return false;
        }
    }
    true
}

/// The loop straightened (see the module docs), in mm.
fn straighten(g: &Grid, lp: Vec<[i64; 2]>) -> Vec<[f64; 2]> {
    let n = lp.len();
    let f = |k: usize| [lp[k % n][0] as f64, lp[k % n][1] as f64];
    let mut out = Vec::new();
    let mut k = 0usize;
    while k < n {
        let a = f(k);
        let mut best = k + 1;
        let mut j = k + 2;
        while j <= (k + MAX_SHORTCUT).min(n) {
            let b = f(j);
            // Every skipped point on the right of a -> b (or on it): the line cuts area off. And
            // within a cell of it: across a pocket (the allowed region convex) a long line lies in
            // allowed cells yet cuts the corners off, and the walls' contours went with them.
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let right = (k + 1..j).all(|q| {
                let p = f(q);
                let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                cross <= 0.0 && -cross <= MAX_CUT_OFF * len
            });
            if !right || !segment_in_allowed(g, a, b) {
                break;
            }
            best = j;
            j += 1;
        }
        out.push(g.point(lp[k % n][0], lp[k % n][1]));
        k = best;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stack::Part;
    use solidcraft_math::prelude::*;

    /// The outline is the one looking at every cell by itself gives, on a grid longer than 8192
    /// cells, in the same order, with cells alike for long stretches and single odd ones between.
    #[test]
    fn the_outline_is_the_same_as_cell_by_cell() {
        let mut seed = 0x5eed_2026_1223_u64;
        let mut next = move |below: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % below
        };
        for (n, m) in [(8300, 70), (70, 8300), (200, 64), (130, 129), (1, 300), (300, 1)] {
            let mut g = Grid { origin: [0.0; 2], cell: 0.1, n, m, allowed: vec![true; n * m] };
            for _ in 0..40 {
                let (i0, j0) = (next(n as u64) as usize, next(m as u64) as usize);
                let (i1, j1) = (i0 + next(1 + n as u64 / 9) as usize, j0 + next(1 + m as u64 / 3) as usize);
                let free = next(3) == 0;
                for i in i0..=i1.min(n - 1) {
                    g.allowed[i * m + j0..=i * m + j1.min(m - 1)].fill(free);
                }
            }
            let mut edges = Vec::new();
            for i in 0..n as i64 {
                for j in (0..m as i64).filter(|&j| g.at(i, j)) {
                    let sides = [
                        ([i, j - 1], [i, j], [i + 1, j]),
                        ([i + 1, j], [i + 1, j], [i + 1, j + 1]),
                        ([i, j + 1], [i + 1, j + 1], [i, j + 1]),
                        ([i - 1, j], [i, j + 1], [i, j]),
                    ];
                    edges.extend(sides.iter().filter(|(beside, ..)| !g.at(beside[0], beside[1])).map(|&(_, from, to)| (from, to)));
                }
            }
            let plain = joined(edges.into_iter());
            assert!(!plain.is_empty());
            assert!(trace(&g) == plain, "{n} x {m}");
        }
    }

    /// A block's solid inside is ruled out in large blocks of cells, not cell by cell (a deep bowl
    /// asked some 1.4 million questions at 12 heights, 119 thousand now), and the outline round it
    /// still stands off its walls by the tool's radius, inside the allowed set.
    /// Heights known at the cells' corners change nothing about the outline and spare the questions
    /// over ground that stands higher than the level.
    #[test]
    fn known_heights_give_the_same_outline_in_fewer_looks() {
        // Hills 0 to 6 high.
        let at = |i: usize, j: usize| {
            let (x, y) = (0.5 * i as f64, 0.5 * j as f64);
            [x, y, 3.0 + 1.5 * (0.7 * x).det_sin() + 1.5 * (0.9 * y).det_cos()]
        };
        let mut mesh = Vec::new();
        for i in 0..80 {
            for j in 0..80 {
                mesh.push(([at(i, j), at(i + 1, j), at(i + 1, j + 1)], 0usize));
                mesh.push(([at(i, j), at(i + 1, j + 1), at(i, j + 1)], 0));
            }
        }
        let part = crate::facets::Facets::new(mesh, 0.001).unwrap();
        let piece = |lift: f64, flat: f64, corner: f64, radius: f64, part: Part| Piece { lift, flat, corner, slope: 0.0, radius, part };
        let v = vec![piece(0.0, 0.0, 0.5, 0.5, Part::Flutes), piece(3.0, 5.0, 0.0, 5.0, Part::Holder)];
        let stack = Stack { pieces: v.clone(), groups: vec![v] };
        let (min, max, cell) = ([-2.0, -2.0], [42.0, 42.0], 0.25);
        let rows: Vec<Vec<f64>> = (0..=176)
            .map(|i| {
                let z = |j: i32| part.drop_at(&stack, min[0] + cell * f64::from(i), min[1] + cell * f64::from(j)).unwrap().z;
                (0..=176).map(|j| z(j).unwrap_or(f64::NEG_INFINITY)).collect()
            })
            .collect();
        let known = Heights { origin: min, cell, rows, within: 0.005 };
        for z in [3.1, 3.6, 4.4, 5.2] {
            let plain = level(&part, &stack, z, min, max, cell, 0.005, Stop::NEVER).unwrap();
            let quicker = level_over(&part, &stack, z, min, max, cell, 0.005, &known, Stop::NEVER).unwrap();
            assert!(!plain.loops.is_empty());
            assert_eq!(quicker.loops, plain.loops, "at {z}");
            assert!(quicker.drops < plain.drops, "{} looks, {} without at {z}", quicker.drops, plain.drops);
        }
        // Heights on other corners are of no use, and do no harm.
        let off = Heights { origin: [-2.1, -2.0], ..known.clone() };
        let plain = level(&part, &stack, 3.6, min, max, cell, 0.005, Stop::NEVER).unwrap();
        assert_eq!(level_over(&part, &stack, 3.6, min, max, cell, 0.005, &off, Stop::NEVER).unwrap().loops, plain.loops);
        // A guess is the lowest corner round a place, and none outside them.
        assert_eq!(known.about([10.1, 10.1]), Some(known.rows[48][48].min(known.rows[49][48]).min(known.rows[48][49]).min(known.rows[49][49])));
        assert_eq!(known.about([-2.1, 5.0]), None);
        assert_eq!(known.about([42.1, 5.0]), None);
    }

    #[test]
    fn solid_ground_is_ruled_out_in_large_blocks() {
        // A 40 x 40 block's top, 5 above the level, in small triangles, as a curved face gives.
        let at = |i: usize, j: usize| [i as f64, j as f64, 5.0];
        let mut mesh = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                mesh.push(([at(i, j), at(i + 1, j), at(i + 1, j + 1)], 0));
                mesh.push(([at(i, j), at(i + 1, j + 1), at(i, j + 1)], 0));
            }
        }
        let facets = crate::facets::Facets::new(mesh, 0.0).unwrap();
        let ball = Piece { lift: 0.0, flat: 0.0, corner: 2.0, slope: 0.0, radius: 2.0, part: Part::Flutes };
        let stack = Stack { pieces: vec![ball], groups: Vec::new() };
        let cell = 0.1;
        let got = level(&facets, &stack, 0.0, [-5.0; 2], [45.0; 2], cell, 0.01, Stop::NEVER).unwrap();
        // 250 thousand cells; the outline runs through about 1,700 of them.
        assert!(got.drops < 40_000, "{} questions", got.drops);
        assert_eq!(got.loops.len(), 2, "the area's edge and one hole round the block");
        let hole = got.loops.iter().find(|lp| lp.iter().all(|p| p[0] > -4.0 && p[0] < 44.0)).unwrap();
        for p in hole {
            let off = |v: f64| (-v).max(v - 40.0).max(0.0);
            let d = (off(p[0]) * off(p[0]) + off(p[1]) * off(p[1])).sqrt();
            assert!((2.0 - 1e-6..2.0 + 3.0 * cell).contains(&d), "{p:?} stands {d} off the block");
        }
    }
}
