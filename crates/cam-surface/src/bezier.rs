//! Rational Bézier pieces of B-spline curves and surfaces: knot insertion (Boehm's algorithm, as in
//! Piegl and Tiller, *The NURBS Book*, A5.1), de Casteljau subdivision and evaluation, on
//! homogeneous points. Every piece lies in the convex hull of its control points when its weights
//! are positive, which is what makes the boxes here contain the surface.

use cad_geom::det::DetMath;
/// Homogeneous point: `[x w, y w, z w, w]` (3D) or `[u w, v w, w, 0]` (2D, last unused).
pub type H = [f64; 4];

/// Most control points along one direction of one piece, and most pieces of one curve or surface:
/// bounds on the work hostile records can ask for.
pub const MAX_DEGREE: usize = 15;
pub const MAX_PIECES: usize = 4096;

fn lerp(a: &H, b: &H, t: f64) -> H {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}

/// The degree of a B-spline with `count` control points on `knots`, if the counts are sane.
pub fn degree(knots: &[f64], count: usize) -> Option<usize> {
    let p = knots.len().checked_sub(count.checked_add(1)?)?;
    ((1..=MAX_DEGREE).contains(&p) && count > p && knots.iter().all(|k| k.is_finite()) && knots.windows(2).all(|w| w[0] <= w[1])).then_some(p)
}

/// Inserts `u` once into the B-spline (`p`, `knots`, `pts`).
fn insert(p: usize, knots: &mut Vec<f64>, pts: &mut Vec<H>, u: f64) -> Option<()> {
    let n = pts.len();
    // The span k: knots[k] <= u < knots[k + 1] (the copies of u already there end at k).
    let k = (0..knots.len().saturating_sub(1)).rev().find(|&i| knots[i] <= u && u < knots[i + 1])?;
    let s = knots.iter().filter(|&&x| x == u).count();
    if s >= p || k < p || k > n - 1 + s {
        return None;
    }
    let mut q = Vec::with_capacity(n + 1);
    for j in 0..=n {
        if j + p <= k {
            q.push(pts[j]);
        } else if j + s > k {
            q.push(pts[j - 1]);
        } else {
            let den = knots[j + p] - knots[j];
            if !(den > 0.0) {
                return None;
            }
            q.push(lerp(&pts[j - 1], &pts[j], (u - knots[j]) / den));
        }
    }
    knots.insert(k + 1, u);
    *pts = q;
    Some(())
}

/// The Bézier pieces of the B-spline (`knots`, `pts`) of degree `p` over its active interval, each
/// with its parameter span: every distinct knot in it raised to multiplicity `p`.
pub fn pieces(p: usize, knots: &[f64], pts: &[H]) -> Option<Vec<([f64; 2], Vec<H>)>> {
    let mut knots = knots.to_vec();
    let mut pts = pts.to_vec();
    let n = pts.len();
    let (a, b) = (knots[p], knots[n]);
    if !(a < b) {
        return None;
    }
    let mut distinct: Vec<f64> = knots.iter().copied().filter(|&k| k >= a && k <= b).collect();
    distinct.dedup();
    if distinct.len() > MAX_PIECES {
        return None;
    }
    for &u in &distinct {
        while knots.iter().filter(|&&x| x == u).count() < p {
            insert(p, &mut knots, &mut pts, u)?;
        }
    }
    let mut out = Vec::new();
    let n = pts.len();
    for k in p..n {
        if knots[k] < knots[k + 1] && knots[k] >= a && knots[k + 1] <= b {
            out.push(([knots[k], knots[k + 1]], pts.get(k - p..=k)?.to_vec()));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Most control points along one direction ([`MAX_DEGREE`] + 1): the work buffers below live on
/// the stack, so the searches that split and evaluate patches millions of times don't allocate.
const MAX_ROW: usize = MAX_DEGREE + 1;

/// de Casteljau into `left` and `right` (each `c.len()` long): the curve with control points `c`
/// split at `t`. Rows longer than [`MAX_ROW`] (never made by [`pieces`]) take the allocating way.
fn split_into(c: &[H], t: f64, left: &mut [H], right: &mut [H]) {
    let n = c.len();
    if n == 0 {
        return;
    }
    if n > MAX_ROW {
        let (a, b) = split_vec(c, t);
        left.copy_from_slice(&a);
        right.copy_from_slice(&b);
        return;
    }
    let mut row = [[0.0; 4]; MAX_ROW];
    row[..n].copy_from_slice(c);
    for k in 0..n {
        let len = n - k;
        left[k] = row[0];
        right[n - 1 - k] = row[len - 1];
        for i in 0..len.saturating_sub(1) {
            row[i] = lerp(&row[i], &row[i + 1], t);
        }
    }
}

fn split_vec(c: &[H], t: f64) -> (Vec<H>, Vec<H>) {
    let mut row = c.to_vec();
    let mut left = Vec::with_capacity(c.len());
    let mut right = Vec::with_capacity(c.len());
    while let Some(first) = row.first() {
        left.push(*first);
        if let Some(last) = row.last() {
            right.push(*last);
        }
        row = row.windows(2).map(|w| lerp(&w[0], &w[1], t)).collect();
    }
    right.reverse();
    (left, right)
}

/// de Casteljau: the curve with control points `c` split at `t` into its two halves.
pub fn split(c: &[H], t: f64) -> (Vec<H>, Vec<H>) {
    let mut left = vec![[0.0; 4]; c.len()];
    let mut right = vec![[0.0; 4]; c.len()];
    split_into(c, t, &mut left, &mut right);
    (left, right)
}

/// The curve's homogeneous point at `t` in [0, 1].
pub fn eval(c: &[H], t: f64) -> H {
    let n = c.len();
    if n == 0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    if n > MAX_ROW {
        let mut row = c.to_vec();
        while row.len() > 1 {
            row = row.windows(2).map(|w| lerp(&w[0], &w[1], t)).collect();
        }
        return row[0];
    }
    let mut row = [[0.0; 4]; MAX_ROW];
    row[..n].copy_from_slice(c);
    for len in (2..=n).rev() {
        for i in 0..len - 1 {
            row[i] = lerp(&row[i], &row[i + 1], t);
        }
    }
    row[0]
}

/// A rational Bézier patch: `pts[i][j]`, `i` along u.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub pts: Vec<Vec<H>>,
}

impl Patch {
    /// The patch split at the middle of u (`along_u`) or v, into the low and high halves.
    pub fn halve(&self, along_u: bool) -> (Patch, Patch) {
        let rows = self.pts.len();
        let m = self.pts.first().map_or(0, |r| r.len());
        let mut lo: Vec<Vec<H>> = self.pts.iter().map(|r| vec![[0.0; 4]; r.len()]).collect();
        let mut hi = lo.clone();
        if along_u {
            if rows > MAX_ROW {
                for j in 0..m {
                    let col: Vec<H> = self.pts.iter().map(|r| r.get(j).copied().unwrap_or([0.0; 4])).collect();
                    let (a, b) = split_vec(&col, 0.5);
                    for i in 0..rows {
                        if let (Some(l), Some(h)) = (lo[i].get_mut(j), hi[i].get_mut(j)) {
                            *l = a[i];
                            *h = b[i];
                        }
                    }
                }
            } else {
                let (mut col, mut a, mut b) = ([[0.0; 4]; MAX_ROW], [[0.0; 4]; MAX_ROW], [[0.0; 4]; MAX_ROW]);
                for j in 0..m {
                    for (i, r) in self.pts.iter().enumerate() {
                        col[i] = r.get(j).copied().unwrap_or([0.0; 4]);
                    }
                    split_into(&col[..rows], 0.5, &mut a[..rows], &mut b[..rows]);
                    for i in 0..rows {
                        if let (Some(l), Some(h)) = (lo[i].get_mut(j), hi[i].get_mut(j)) {
                            *l = a[i];
                            *h = b[i];
                        }
                    }
                }
            }
        } else {
            for (i, r) in self.pts.iter().enumerate() {
                split_into(r, 0.5, &mut lo[i], &mut hi[i]);
            }
        }
        (Patch { pts: lo }, Patch { pts: hi })
    }

    /// The point at (s, t) in [0, 1]², as a 3D point, if its weight is positive.
    pub fn point(&self, s: f64, t: f64) -> Option<[f64; 3]> {
        let h = if self.pts.len() <= MAX_ROW {
            let mut col = [[0.0; 4]; MAX_ROW];
            for (i, r) in self.pts.iter().enumerate() {
                col[i] = eval(r, t);
            }
            eval(&col[..self.pts.len()], s)
        } else {
            let col: Vec<H> = self.pts.iter().map(|r| eval(r, t)).collect();
            eval(&col, s)
        };
        (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3], h[2] / h[3]])
    }

    /// The box round the projected control points: it contains the patch when every weight is
    /// positive (`None` otherwise).
    pub fn bounds(&self) -> Option<crate::Box3> {
        crate::Box3::of_points(self.pts.iter().flatten().map(|h| (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3], h[2] / h[3]])))
    }

    /// Which direction to halve first: the one along which the control net spreads more.
    /// `upright_across`: a straight upright piece may be halved only across (see below).
    pub fn longer_along_u(&self, upright_across: bool) -> bool {
        let p = |h: &H| if h[3] > 0.0 { [h[0] / h[3], h[1] / h[3], h[2] / h[3]] } else { [0.0; 3] };
        // Height counts a quarter: halving a piece along the tool axis seldom tightens a bound (an
        // upright wall's highest point is its top whatever the halving), so a tall narrow wall
        // piece is halved across, where its band narrows. A piece at least as tall as it is wide
        // whose net runs in straight lines one way (a cylinder's or an extruded or drafted wall's
        // rulings) counts no height at all: there only its spread across can tighten a bound, so
        // a straight upright wall is never halved along its height (a drafted one is, as its
        // draft spreads it across). With the quarter weight alone, halving keeps such a piece
        // about four times as tall as wide, just short of the search's "upright" stop, and halves
        // the wall all the way along its height. A curved piece (a sphere's) keeps the quarter
        // weight: its height does matter. Only the order of the search changes, never an answer.
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for q in self.pts.iter().flatten().map(p) {
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        let across = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let eps = 1e-9 * (1.0 + (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max));
        // Whether the points lie on the straight line through the first and the last.
        let straight = |line: &mut dyn Iterator<Item = [f64; 3]>| -> bool {
            let q: Vec<[f64; 3]> = line.collect();
            let (Some(a), Some(b)) = (q.first(), q.last()) else { return true };
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let l2 = ab.iter().map(|c| c * c).sum::<f64>();
            q.iter().all(|c| {
                let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let t = if l2 > 0.0 { (ac[0] * ab[0] + ac[1] * ab[1] + ac[2] * ab[2]) / l2 } else { 0.0 };
                (0..3).map(|k| (ac[k] - t * ab[k]).det_powi(2)).sum::<f64>().sqrt() <= eps
            })
        };
        let cols = self.pts.first().map_or(0, |r| r.len());
        let ruled_v = self.pts.iter().all(|row| straight(&mut row.iter().map(p)));
        let ruled_u = (0..cols).all(|j| straight(&mut self.pts.iter().filter_map(|row| row.get(j)).map(p)));
        let w = if upright_across && hi[2] - lo[2] >= across && (ruled_u || ruled_v) { 0.0 } else { 0.25 };
        let d = |a: &H, b: &H| {
            let (a, b) = (p(a), p(b));
            ((a[0] - b[0]).det_powi(2) + (a[1] - b[1]).det_powi(2) + (w * (a[2] - b[2])).det_powi(2)).sqrt()
        };
        let mut du = 0.0f64;
        let mut dv = 0.0f64;
        for i in 0..self.pts.len() {
            for j in 0..self.pts[i].len() {
                if i + 1 < self.pts.len() {
                    du = du.max(d(&self.pts[i][j], &self.pts[i + 1][j]));
                }
                if j + 1 < self.pts[i].len() {
                    dv = dv.max(d(&self.pts[i][j], &self.pts[i][j + 1]));
                }
            }
        }
        du * self.pts.len() as f64 >= dv * self.pts.first().map_or(1, |r| r.len()) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A straight upright wall piece is halved across even when it is only as tall as it is wide
    /// (a cylinder's quarter-weight halving would keep it about four times as tall as wide, just
    /// short of the search's upright stop, and halve the wall along its whole height); a curved
    /// piece of the same size keeps the quarter weight and is halved along its height.
    #[test]
    fn a_straight_upright_wall_is_halved_across_and_a_bulging_one_along_its_height() {
        // u across (an arc 0.25 wide), v up 2.
        let arc = |z: f64, bulge: f64| vec![[10.0 + bulge, 0.0, z, 1.0], [10.0 + bulge, 0.125, z, 1.0], [9.997 + bulge, 0.25, z, 1.0]];
        let column = |b: [f64; 3]| Patch { pts: (0..3).map(|i| vec![arc(0.0, 0.0)[i], arc(1.0, b[1])[i], arc(2.0, b[2])[i]]).collect() };
        // Rows along u at fixed v; pts[i][j]: i along u, j along v.
        assert!(column([0.0, 0.0, 0.0]).longer_along_u(true), "straight wall: across");
        assert!(!column([0.0, 0.0, 0.0]).longer_along_u(false), "a trim across it: along its height");
        assert!(!column([0.0, 0.2, 0.0]).longer_along_u(true), "bulging wall: along its height");
    }

    /// The stack-buffer de Casteljau gives exactly what the allocating one gave, for every row
    /// length a piece can have and one longer.
    #[test]
    fn splitting_and_evaluating_on_the_stack_match_the_plain_way() {
        for n in 1..=MAX_ROW + 1 {
            let c: Vec<H> = (0..n).map(|i| [i as f64 * 1.5, (i * i) as f64 - 3.0, (i as f64).det_sin(), 1.0 + 0.1 * i as f64]).collect();
            for t in [0.0, 0.3, 0.5, 1.0] {
                assert_eq!(split(&c, t), split_vec(&c, t), "n {n} t {t}");
                let mut row = c.clone();
                while row.len() > 1 {
                    row = row.windows(2).map(|w| lerp(&w[0], &w[1], t)).collect();
                }
                assert_eq!(eval(&c, t), row[0], "n {n} t {t}");
            }
        }
    }
}
