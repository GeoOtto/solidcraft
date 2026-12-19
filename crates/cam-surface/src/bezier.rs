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

/// de Casteljau: the curve with control points `c` split at `t` into its two halves.
pub fn split(c: &[H], t: f64) -> (Vec<H>, Vec<H>) {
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

/// The curve's homogeneous point at `t` in [0, 1].
pub fn eval(c: &[H], t: f64) -> H {
    let mut row = c.to_vec();
    while row.len() > 1 {
        row = row.windows(2).map(|w| lerp(&w[0], &w[1], t)).collect();
    }
    row.first().copied().unwrap_or([0.0, 0.0, 0.0, 0.0])
}

/// A rational Bézier patch: `pts[i][j]`, `i` along u.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub pts: Vec<Vec<H>>,
}

impl Patch {
    /// The patch split at the middle of u (`along_u`) or v, into the low and high halves.
    pub fn halve(&self, along_u: bool) -> (Patch, Patch) {
        if along_u {
            let m = self.pts.first().map_or(0, |r| r.len());
            let (mut lo, mut hi) = (vec![Vec::with_capacity(m); self.pts.len()], vec![Vec::with_capacity(m); self.pts.len()]);
            for j in 0..m {
                let col: Vec<H> = self.pts.iter().map(|r| r[j]).collect();
                let (a, b) = split(&col, 0.5);
                for i in 0..self.pts.len() {
                    lo[i].push(a[i]);
                    hi[i].push(b[i]);
                }
            }
            (Patch { pts: lo }, Patch { pts: hi })
        } else {
            let (mut lo, mut hi) = (Vec::with_capacity(self.pts.len()), Vec::with_capacity(self.pts.len()));
            for r in &self.pts {
                let (a, b) = split(r, 0.5);
                lo.push(a);
                hi.push(b);
            }
            (Patch { pts: lo }, Patch { pts: hi })
        }
    }

    /// The point at (s, t) in [0, 1]², as a 3D point, if its weight is positive.
    pub fn point(&self, s: f64, t: f64) -> Option<[f64; 3]> {
        let col: Vec<H> = self.pts.iter().map(|r| eval(r, t)).collect();
        let h = eval(&col, s);
        (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3], h[2] / h[3]])
    }

    /// The box round the projected control points: it contains the patch when every weight is
    /// positive (`None` otherwise).
    pub fn bounds(&self) -> Option<crate::Box3> {
        crate::Box3::of_points(self.pts.iter().flatten().map(|h| (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3], h[2] / h[3]])))
    }

    /// Which direction to halve first: the one along which the control net spreads more.
    pub fn longer_along_u(&self) -> bool {
        let p = |h: &H| if h[3] > 0.0 { [h[0] / h[3], h[1] / h[3], h[2] / h[3]] } else { [0.0; 3] };
        let d = |a: &H, b: &H| {
            let (a, b) = (p(a), p(b));
            ((a[0] - b[0]).det_powi(2) + (a[1] - b[1]).det_powi(2) + (a[2] - b[2]).det_powi(2)).sqrt()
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
