//! A level's allowed cells straight from the facets, without asking about one place at a time.
//!
//! The tool, its tip at height `z`, may stand at a point when no facet point is inside it. A
//! facet point at height `h` and distance `d` from the axis is inside a piece when the piece's
//! profile at `d` is below `h - z`; the profile only rises going out, so that point keeps the
//! axis out of a circle round it, of the radius where the profile reaches `h - z`. So every grid
//! cell a facet lies over keeps the tool's axis out of a circle round the cell, by the highest
//! facet point over it, and the cells no circle reaches are allowed.
//!
//! "Reached by a circle" over a whole grid is one distance transform with a weight per cell
//! (the lower envelope of parabolas, P. Felzenszwalb and D. Huttenlocher, "Distance Transforms of
//! Sampled Functions", 2012): along the grid's columns, then along its rows, each line on its
//! own, so on every core and the same on any number of them.
//!
//! It only ever errs toward fewer allowed cells: a cell takes the highest point of every facet
//! over any part of it, every piece is grown by the facets' bound, and distances are taken
//! between the cells' squares (their nearest points), not their centres. An overhang counts as
//! solid below, which the tool (open upward) could not pass anyway.

use crate::stack::{Piece, Stack};

type P3 = [f64; 3];
type P3x3 = [P3; 3];

/// How many columns of cells, and how many rows, are worked through together.
const STRIP: usize = 32;
const ROWS: usize = 64;

/// A touch this much above the tip does not count (as the facets' own fit).
const TOUCH: f64 = 1e-9;

/// A cell's reach is rounded up to this fraction of a cell: beside a face running along X one
/// column's reaches differ from the next one's by no more than rounding, and only columns that
/// are the same to the last bit are worked out once. Rounding up only ever keeps the tool out.
const REACH_STEPS: f64 = 1_048_576.0;

/// How far past a cell's edge (in cells) a point still counts as on it: what working out the
/// edge's place twice can differ by, and far more.
const EDGE: f64 = 1e-6;

/// How far from its axis `piece`, its tip `under` below a point, is still below that point: the
/// radius of the circle the point keeps the axis out of, or `None` when the piece is above it
/// everywhere.
fn reach(piece: &Piece, under: f64) -> Option<f64> {
    let over = under - piece.lift - TOUCH;
    if !(over > 0.0) {
        return None;
    }
    let beyond = piece.radius - piece.flat;
    let e = if piece.corner > 0.0 {
        if over >= piece.corner { beyond } else { (piece.corner * piece.corner - (piece.corner - over) * (piece.corner - over)).max(0.0).sqrt() }
    } else if piece.slope > 0.0 {
        (over / piece.slope).min(beyond)
    } else {
        beyond
    };
    Some(piece.flat + e.min(beyond).max(0.0))
}

/// The polygon `poly` cut down to `lo <= p[axis] <= hi`.
fn clip(poly: &[P3], axis: usize, lo: f64, hi: f64, out: &mut Vec<P3>, tmp: &mut Vec<P3>) {
    let half = |src: &[P3], dst: &mut Vec<P3>, bound: f64, keep_above: bool| {
        dst.clear();
        let inside = |p: &P3| if keep_above { p[axis] >= bound } else { p[axis] <= bound };
        for k in 0..src.len() {
            let (a, b) = (src[k], src[(k + 1) % src.len()]);
            let (ia, ib) = (inside(&a), inside(&b));
            if ia {
                dst.push(a);
            }
            if ia != ib {
                let t = (bound - a[axis]) / (b[axis] - a[axis]);
                let mut p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])];
                p[axis] = bound;
                dst.push(p);
            }
        }
    };
    half(poly, tmp, lo, true);
    half(tmp, out, hi, false);
}

/// The highest point of the flat polygon `poly` over each cell of a line of them: cell `j` runs
/// along Y from `start + j * cell`, `tops[k]` is for cell `first + k`, and minus infinity is left
/// where the polygon has nothing. Over a cell a flat polygon is highest on its edge, so one walk
/// round its sides tells every cell, where cutting it down to each cell in turn took most of the
/// time a sloped face did.
fn tops_along(poly: &[P3], start: f64, cell: f64, first: usize, tops: &mut [f64]) {
    tops.fill(f64::NEG_INFINITY);
    let last = first + tops.len().saturating_sub(1);
    let of = |y: f64| (((y - start) / cell).floor().max(0.0) as usize).clamp(first, last);
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        let (lo, hi) = if a[1] <= b[1] { (a, b) } else { (b, a) };
        let rise = (hi[2] - lo[2]) / (hi[1] - lo[1]);
        for j in of(lo[1])..=of(hi[1]) {
            let (y0, y1) = (start + j as f64 * cell, start + j as f64 * cell + cell);
            // (Not skipped where it stands on the cell's edge and rounding puts the edge past it.)
            if hi[1] < y0 - EDGE * cell || lo[1] > y1 + EDGE * cell {
                continue;
            }
            // A side cut at the cell's edge is no higher there than its higher end.
            let at = |y: f64| (lo[2] + (y - lo[1]) * rise).min(lo[2].max(hi[2]));
            let low = if lo[1] >= y0 { lo[2] } else { at(y0) };
            let high = if hi[1] <= y1 { hi[2] } else { at(y1) };
            if let Some(top) = tops.get_mut(j - first) {
                *top = top.max(low).max(high);
            }
        }
    }
}

/// One line of the transform: `out[q] = min over p of (q - p)² + f[p]`, `f` infinite where there
/// is nothing.
fn envelope(f: &[f64], out: &mut [f64], v: &mut Vec<usize>, z: &mut Vec<f64>) {
    v.clear();
    z.clear();
    for (q, &fq) in f.iter().enumerate() {
        if !fq.is_finite() {
            continue;
        }
        let at = |p: usize| f[p] + (p * p) as f64;
        // Where this parabola goes below the last one kept; one it undercuts from its start on
        // is never the lowest, and goes. (The first starts at minus infinity and stays.)
        loop {
            let Some(&p) = v.last() else {
                v.push(q);
                z.push(f64::NEG_INFINITY);
                break;
            };
            let s = (at(q) - at(p)) / (2.0 * (q as f64 - p as f64));
            if z.last().is_some_and(|&from| s <= from) {
                v.pop();
                z.pop();
                continue;
            }
            v.push(q);
            z.push(s);
            break;
        }
    }
    if v.is_empty() {
        out.fill(f64::INFINITY);
        return;
    }
    let mut k = 0;
    for (q, o) in out.iter_mut().enumerate() {
        while k + 1 < v.len() && z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        let d = q as f64 - p as f64;
        *o = d * d + f[p];
    }
}

/// How many cells along its row, itself counted, a column keeps the tool out of to either side:
/// `k + 2` for the most whole cells `k` with `k * k <= square` (its cells' nearest points are one
/// cell nearer than their centres), 0 where `square` is below 0.
fn whole_cells(square: f64) -> u16 {
    if !(square >= 0.0) {
        return 0;
    }
    let mut k = square.sqrt().floor();
    while k * k > square {
        k -= 1.0;
    }
    while (k + 1.0) * (k + 1.0) <= square {
        k += 1.0;
    }
    k as u16 + 2
}

/// The cells of an `n × m` grid of side `cell` from `origin` (cell `(i, j)` at index `i * m + j`)
/// where `stack`, grown by `bound`, may stand with its tip at `z` anywhere in the cell, over the
/// triangles `tris` (corners, group). `None` when the grid is too large to hold.
#[allow(clippy::too_many_arguments)]
pub(crate) fn allowed<'a>(
    tris: impl Iterator<Item = (&'a [P3; 3], f64, u32)>,
    bound: f64,
    stack: &Stack,
    z: f64,
    origin: [f64; 2],
    cell: f64,
    n: usize,
    m: usize,
) -> Option<Vec<bool>> {
    let groups = stack.groups.len() + 1;
    let pieces: Vec<Vec<Piece>> = (0..groups).map(|g| stack.group(g).iter().map(|p| p.grown(bound, bound)).collect()).collect();
    let widest = pieces.iter().flatten().map(|p| p.radius).fold(0.0, f64::max);
    let lowest = pieces.iter().flatten().map(|p| p.lift).fold(f64::INFINITY, f64::min);
    // Cells beyond the grid that can still keep the tool out of it.
    let pad = (widest / cell).ceil() as usize + 3;
    let (big_n, big_m) = (n.checked_add(2 * pad)?, m.checked_add(2 * pad)?);
    if big_n.checked_mul(m)? > 64_000_000 {
        return None;
    }
    // A cell's circle reaches at most `pad` cells, which is what `radii` holds below.
    if pad > usize::from(u16::MAX) - 3 {
        return None;
    }
    let start = [origin[0] - pad as f64 * cell, origin[1] - pad as f64 * cell];
    let radius_of =
        |g: usize, top: f64| pieces[g].iter().filter_map(|p| reach(p, top - z)).fold(None, |a: Option<f64>, r| Some(a.map_or(r, |a| a.max(r))));
    let column = |v: f64, o: f64, count: usize| (((v - o) / cell).floor().max(0.0) as usize).min(count - 1);
    // The triangles that stand in the tool's way, by the strips of columns they lie over. A strip
    // is worked through on its own, on every core, and its weights are kept only while it is: a
    // long part's whole grid of them is hundreds of megabytes.
    let strips = big_n.div_ceil(STRIP);
    let mut over: Vec<Vec<(&P3x3, f64, u32)>> = vec![Vec::new(); strips];
    for (p, zmax, group) in tris {
        if !(zmax - z - lowest - TOUCH > 0.0) {
            continue;
        }
        let xs = (p[0][0].min(p[1][0]).min(p[2][0]), p[0][0].max(p[1][0]).max(p[2][0]));
        if xs.1 < start[0] || xs.0 > start[0] + big_n as f64 * cell {
            continue;
        }
        for list in &mut over[column(xs.0, start[0], big_n) / STRIP..=column(xs.1, start[0], big_n) / STRIP] {
            list.push((p, zmax, group));
        }
    }
    // Per cell of the grid's own rows, how far along its row the cells of its column keep the tool
    // out ([`whole_cells`]).
    let radii: Vec<Vec<u16>> = solidcraft_cam_par::map(strips, |k| {
        let first = k * STRIP;
        let columns = STRIP.min(big_n - first);
        let mut radii = vec![0u16; columns * m];
        if over[k].is_empty() {
            return radii;
        }
        // Per cell, minus the square of the radius (in cells) of the circle it keeps the axis out of.
        let mut weight = vec![f64::INFINITY; columns * big_m];
        let (mut slab, mut tops, mut tmp) = (Vec::new(), Vec::new(), Vec::new());
        for &(p, zmax, group) in &over[k] {
            // A group past the stack's own is met with group 0's pieces, as `Stack::group` does for
            // every other question (the reader numbers groups from the same list the stack is made
            // from, so it does not happen).
            let g = if (group as usize) < groups { group as usize } else { 0 };
            let zmin = p[0][2].min(p[1][2]).min(p[2][2]);
            let whole = radius_of(g, zmax);
            // The same radius all over it: level, or the tool as wide at its lowest point already.
            let level = zmax - zmin <= 1e-9 || radius_of(g, zmin) == whole;
            let xs = (p[0][0].min(p[1][0]).min(p[2][0]), p[0][0].max(p[1][0]).max(p[2][0]));
            for i in column(xs.0, start[0], big_n).max(first)..=column(xs.1, start[0], big_n).min(first + columns - 1) {
                let x0 = start[0] + i as f64 * cell;
                clip(p, 0, x0, x0 + cell, &mut slab, &mut tmp);
                if slab.is_empty() {
                    // It stands on the column's edge, and rounding puts the edge just past it.
                    clip(p, 0, x0 - EDGE * cell, x0 + (1.0 + EDGE) * cell, &mut slab, &mut tmp);
                }
                if slab.is_empty() {
                    continue;
                }
                let ys = slab.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, q| (a.0.min(q[1]), a.1.max(q[1])));
                if ys.1 < start[1] || ys.0 > start[1] + big_m as f64 * cell {
                    continue;
                }
                let line = &mut weight[(i - first) * big_m..(i - first + 1) * big_m];
                let (j0, j1) = (column(ys.0, start[1], big_m), column(ys.1, start[1], big_m));
                let mut keep_out = |j: usize, r: Option<f64>| {
                    if let Some(r) = r {
                        let reach = (r / cell * REACH_STEPS).ceil() / REACH_STEPS;
                        line[j] = line[j].min(-reach * reach);
                    }
                };
                let slab_top = slab.iter().map(|q| q[2]).fold(f64::NEG_INFINITY, f64::max);
                let slab_low = slab.iter().map(|q| q[2]).fold(f64::INFINITY, f64::min);
                let slab_radius = if level { whole } else { radius_of(g, slab_top) };
                if level || slab_top - slab_low <= 1e-9 || radius_of(g, slab_low) == slab_radius {
                    (j0..=j1).for_each(|j| keep_out(j, slab_radius));
                    continue;
                }
                tops.resize(j1 - j0 + 1, 0.0);
                tops_along(&slab, start[1], cell, j0, &mut tops);
                for (j, &top) in (j0..=j1).zip(&tops) {
                    if top > f64::NEG_INFINITY {
                        keep_out(j, radius_of(g, top));
                    }
                }
            }
        }
        // Along each column of cells (j for one i). Two cells' nearest points are one cell nearer
        // than their centres along each axis, so each line is first spread one cell either way: the
        // distance used is then between the cells' squares, not their centres.
        let (mut wide, mut low, mut v, mut from) = (vec![0.0; big_m], vec![0.0; big_m], Vec::new(), Vec::new());
        for c in 0..columns {
            let line = &weight[c * big_m..(c + 1) * big_m];
            // Beside a straight wall one column after another is the same.
            if c > 0 && line == &weight[(c - 1) * big_m..c * big_m] {
                radii.copy_within((c - 1) * m..c * m, c * m);
                continue;
            }
            for (j, w) in wide.iter_mut().enumerate() {
                *w = line[j.saturating_sub(1)..(j + 2).min(big_m)].iter().copied().fold(f64::INFINITY, f64::min);
            }
            envelope(&wide, &mut low, &mut v, &mut from);
            for (r, &d) in radii[c * m..(c + 1) * m].iter_mut().zip(&low[pad..pad + m]) {
                *r = whole_cells(-d);
            }
        }
        radii
    });
    // Along each row, seen from one end and then from the other: a cell is kept out of where a
    // column passed so far still reaches it. Several rows side by side, for the memory's sake.
    let rows: Vec<Vec<bool>> = solidcraft_cam_par::map(m.div_ceil(ROWS), |b| {
        let (j0, count) = (b * ROWS, ROWS.min(m - b * ROWS));
        let mut free = vec![true; n * count];
        // How many cells farther on the columns passed so far still reach, this one counted.
        let mut left = [0u16; ROWS];
        for i in 0..pad + n {
            let line = &radii[i / STRIP][(i % STRIP) * m + j0..][..count];
            for (l, &r) in left.iter_mut().zip(line) {
                *l = l.saturating_sub(1).max(r);
            }
            if i >= pad {
                for (ok, &l) in free[(i - pad) * count..][..count].iter_mut().zip(&left) {
                    *ok = l == 0;
                }
            }
        }
        let mut left = [0u16; ROWS];
        for i in (pad..big_n).rev() {
            let line = &radii[i / STRIP][(i % STRIP) * m + j0..][..count];
            for (l, &r) in left.iter_mut().zip(line) {
                *l = l.saturating_sub(1).max(r);
            }
            if i < pad + n {
                for (ok, &l) in free[(i - pad) * count..][..count].iter_mut().zip(&left) {
                    *ok &= l == 0;
                }
            }
        }
        free
    });
    drop(radii);
    let mut cells = vec![false; n * m];
    for (i, line) in cells.chunks_exact_mut(m).enumerate() {
        for (b, part) in line.chunks_mut(ROWS).enumerate() {
            part.copy_from_slice(&rows[b][i * part.len()..][..part.len()]);
        }
    }
    Some(cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_envelope_is_the_least_of_every_parabola() {
        let f = [f64::INFINITY, -4.0, f64::INFINITY, 0.0, f64::INFINITY, f64::INFINITY, -1.0, f64::INFINITY, -30.0];
        let mut out = [0.0; 9];
        envelope(&f, &mut out, &mut Vec::new(), &mut Vec::new());
        for (q, &o) in out.iter().enumerate() {
            let want = f.iter().enumerate().map(|(p, &v)| (q as f64 - p as f64).powi(2) + v).fold(f64::INFINITY, f64::min);
            assert!((o - want).abs() < 1e-12, "at {q}: {o}, want {want}");
        }
        let mut none = [0.0; 3];
        envelope(&[f64::INFINITY; 3], &mut none, &mut Vec::new(), &mut Vec::new());
        assert!(none.iter().all(|v| *v == f64::INFINITY));
    }

    /// A sloped polygon's highest point over each cell, against cutting it down to each cell.
    #[test]
    fn the_tops_along_a_polygon_are_those_of_its_pieces() {
        let mut seed = 0x70b5_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let (start, cell, count) = (-2.0, 0.25, 40);
        let mut met = 0;
        for k in 0..2000 {
            // Some stand past either end of the line of cells, some have a side along X, and some
            // a corner on a cell's edge.
            let mut p = [[0.0; 3]; 3].map(|_| [next(), 14.0 * next() - 4.0, 5.0 * next()]);
            if k % 3 == 0 {
                p[1][1] = p[0][1];
            }
            if k % 5 == 0 {
                p[2][1] = start + cell * (p[2][1] * 2.0).round();
            }
            let mut tops = vec![0.0; count];
            tops_along(&p, start, cell, 0, &mut tops);
            let (mut piece, mut tmp) = (Vec::new(), Vec::new());
            for (j, &top) in tops.iter().enumerate() {
                let y0 = start + j as f64 * cell;
                clip(&p, 1, y0, y0 + cell, &mut piece, &mut tmp);
                // A corner that only touches a cell from the next one belongs to the next one.
                let low = piece.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min);
                if piece.is_empty() || low >= y0 + cell {
                    continue;
                }
                let want = piece.iter().map(|q| q[2]).fold(f64::NEG_INFINITY, f64::max);
                assert!((top - want).abs() < 1e-9, "cell {j} of {p:?}: {top}, want {want}");
                met += 1;
            }
        }
        assert!(met > 10_000, "{met}");
    }

    /// A lone wall standing straight up on an edge between two cells is in one of them, however
    /// the edge's place rounds.
    #[test]
    fn a_wall_on_a_cell_s_edge_is_not_lost_between_two_cells() {
        let (n, cell) = (60, 0.1);
        let pin = Piece { lift: 0.0, flat: 0.01, corner: 0.0, slope: 0.0, radius: 0.01, part: crate::stack::Part::Flutes };
        // (A corner, so that the wall's reach is not the same all over it and it is walked.)
        let ball = Piece { lift: 0.0, flat: 0.0, corner: 0.3, slope: 0.0, radius: 0.3, part: crate::stack::Part::Flutes };
        for origin in [0.0, -0.7, 1.3, 25.4 / 3.0] {
            for k in 1..n - 1 {
                // The same place worked out two ways, a hair apart where they round differently.
                for at in [origin + k as f64 * cell, (origin / cell + k as f64) * cell] {
                    for axis in 0..2 {
                        let mut wall = [[at, at, 1.0]; 3];
                        for (corner, (along, z)) in wall.iter_mut().zip([(1.0, 0.05), (4.0, 0.05), (4.0, 0.25)]) {
                            corner[1 - axis] = origin + along;
                            corner[2] = z;
                        }
                        for piece in [pin, ball] {
                            let stack = Stack { pieces: vec![piece], groups: Vec::new() };
                            let got = allowed([(&wall, 0.25, 0)].into_iter(), 0.0, &stack, 0.0, [origin; 2], cell, n, n).unwrap();
                            let free = |across: usize, along: usize| got[if axis == 0 { across * n + along } else { along * n + across }];
                            assert!((12..38).all(|j| !free(k, j) && !free(k - 1, j)), "axis {axis}, edge {k} from {origin}");
                        }
                    }
                }
            }
        }
    }

    /// Small triangles, each inside one cell: a cell is free exactly where none of them stands
    /// within its circle (its reach rounded up, [`REACH_STEPS`]), measured between the cells' nearest points, whatever strip of the grid
    /// it falls in and beyond the grid's edge too.
    #[test]
    fn a_cell_is_free_where_no_circle_reaches_it() {
        let mut seed = 0x5eed_2026_1223_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let (n, m, cell) = (150, 90, 0.1);
        let ball = Piece { lift: 0.0, flat: 0.4, corner: 1.0, slope: 0.0, radius: 1.4, part: crate::stack::Part::Flutes };
        let stack = Stack { pieces: vec![ball], groups: Vec::new() };
        // Cells (from 10 outside the grid on) and how high the triangle in each stands.
        let spots: Vec<(i64, i64, f64)> = (0..14).map(|_| ((next() * 170.0) as i64 - 10, (next() * 110.0) as i64 - 10, 1.3 * next() - 0.1)).collect();
        let tris: Vec<[P3; 3]> = spots
            .iter()
            .map(|&(i, j, h)| {
                let at = |a: f64, b: f64| [(i as f64 + a) * cell, (j as f64 + b) * cell, h];
                [at(0.3, 0.3), at(0.7, 0.3), at(0.5, 0.7)]
            })
            .collect();
        let got = allowed(tris.iter().map(|t| (t, t[0][2], 0)), 0.0, &stack, 0.0, [0.0; 2], cell, n, m).unwrap();
        let mut kept_out = 0;
        for i in 0..n {
            for j in 0..m {
                let free = spots.iter().all(|&(a, b, h)| {
                    let near = |d: i64| (d.abs() - 1).max(0) as f64;
                    let (dx, dy) = (near(a - i as i64), near(b - j as i64));
                    reach(&ball, h).is_none_or(|r| dx * dx + dy * dy > ((r / cell * REACH_STEPS).ceil() / REACH_STEPS).powi(2))
                });
                assert_eq!(got[i * m + j], free, "cell {i}, {j}");
                kept_out += usize::from(!free);
            }
        }
        assert!(kept_out > 1000, "{kept_out}");
    }
}
