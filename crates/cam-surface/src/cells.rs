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

/// A touch this much above the tip does not count (as the facets' own fit).
const TOUCH: f64 = 1e-9;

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
    if big_n.checked_mul(big_m)? > 64_000_000 {
        return None;
    }
    let start = [origin[0] - pad as f64 * cell, origin[1] - pad as f64 * cell];
    // Per cell, minus the square of the radius (in cells) of the circle it keeps the axis out of.
    let mut weight = vec![f64::INFINITY; big_n * big_m];
    let radius_of =
        |g: usize, top: f64| pieces[g].iter().filter_map(|p| reach(p, top - z)).fold(None, |a: Option<f64>, r| Some(a.map_or(r, |a| a.max(r))));
    let (mut slab, mut piece, mut tmp) = (Vec::new(), Vec::new(), Vec::new());
    for (p, zmax, group) in tris {
        if !(zmax - z - lowest - TOUCH > 0.0) {
            continue;
        }
        // A group past the stack's own is met with group 0's pieces, as `Stack::group` does for
        // every other question (the reader numbers groups from the same list the stack is made
        // from, so it does not happen).
        let g = if (group as usize) < groups { group as usize } else { 0 };
        let zmin = p[0][2].min(p[1][2]).min(p[2][2]);
        let level = zmax - zmin <= 1e-9;
        let whole = radius_of(g, zmax);
        let xs = (p[0][0].min(p[1][0]).min(p[2][0]), p[0][0].max(p[1][0]).max(p[2][0]));
        let column = |v: f64, o: f64, count: usize| (((v - o) / cell).floor().max(0.0) as usize).min(count - 1);
        if xs.1 < start[0] || xs.0 > start[0] + big_n as f64 * cell {
            continue;
        }
        for i in column(xs.0, start[0], big_n)..=column(xs.1, start[0], big_n) {
            let x0 = start[0] + i as f64 * cell;
            clip(p, 0, x0, x0 + cell, &mut slab, &mut tmp);
            if slab.is_empty() {
                continue;
            }
            let ys = slab.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, q| (a.0.min(q[1]), a.1.max(q[1])));
            if ys.1 < start[1] || ys.0 > start[1] + big_m as f64 * cell {
                continue;
            }
            let slab_top = slab.iter().map(|q| q[2]).fold(f64::NEG_INFINITY, f64::max);
            let slab_low = slab.iter().map(|q| q[2]).fold(f64::INFINITY, f64::min);
            let even = level || slab_top - slab_low <= 1e-9;
            let slab_radius = if level { whole } else { radius_of(g, slab_top) };
            for j in column(ys.0, start[1], big_m)..=column(ys.1, start[1], big_m) {
                let r = if even {
                    slab_radius
                } else {
                    let y0 = start[1] + j as f64 * cell;
                    clip(&slab, 1, y0, y0 + cell, &mut piece, &mut tmp);
                    if piece.is_empty() {
                        continue;
                    }
                    radius_of(g, piece.iter().map(|q| q[2]).fold(f64::NEG_INFINITY, f64::max))
                };
                if let Some(r) = r {
                    let reach = r / cell;
                    let w = &mut weight[i * big_m + j];
                    *w = w.min(-reach * reach);
                }
            }
        }
    }
    // Along each column of cells (j for one i), then along each row. Two cells' nearest points
    // are one cell nearer than their centres along each axis, so each line is first spread one
    // cell either way: the distance used is then between the cells' squares, not their centres.
    let spread = |line: &[f64]| -> Vec<f64> {
        (0..line.len()).map(|k| line[k.saturating_sub(1)..(k + 2).min(line.len())].iter().copied().fold(f64::INFINITY, f64::min)).collect()
    };
    let first: Vec<Vec<f64>> = solidcraft_cam_par::map(big_n, |i| {
        let mut out = vec![0.0; big_m];
        envelope(&spread(&weight[i * big_m..(i + 1) * big_m]), &mut out, &mut Vec::new(), &mut Vec::new());
        out
    });
    let rows: Vec<Vec<bool>> = solidcraft_cam_par::map(m, |j| {
        let line: Vec<f64> = first.iter().map(|col| col[j + pad]).collect();
        let mut out = vec![0.0; big_n];
        envelope(&spread(&line), &mut out, &mut Vec::new(), &mut Vec::new());
        out[pad..pad + n].iter().map(|&d| !(d <= 0.0)).collect()
    });
    let mut cells = vec![false; n * m];
    for (j, row) in rows.iter().enumerate() {
        for (i, &ok) in row.iter().enumerate() {
            cells[i * m + j] = ok;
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
            let want = f.iter().enumerate().map(|(p, &v)| (q as f64 - p as f64) * (q as f64 - p as f64) + v).fold(f64::INFINITY, f64::min);
            assert!((o - want).abs() < 1e-12, "at {q}: {o}, want {want}");
        }
        let mut none = [0.0; 3];
        envelope(&[f64::INFINITY; 3], &mut none, &mut Vec::new(), &mut Vec::new());
        assert!(none.iter().all(|v| *v == f64::INFINITY));
    }
}
