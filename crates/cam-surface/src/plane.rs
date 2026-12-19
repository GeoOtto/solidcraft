//! A second upper bound for a piece of a patch, which tightens with the square of its size where a
//! box tightens only with its size (Plan - 3D search speed, 2026-12-06).
//!
//! A plane `z = L(x, y)` is fitted to the piece's control points, and `e` is the largest height of
//! a control point above it. `z - L(x, y)` is affine in the point, so over the control points'
//! hull (which holds the piece when its weights are positive) it is largest at a control point:
//! every point of the piece has `z <= L(x, y) + e`, and its `(x, y)` is in the box's rectangle.
//! The tool, lowered onto that region, stops no lower than on the piece: the region's drop is an
//! upper bound. It is the largest value of `L(p) + e - h(|p - c|)` over `p` in the rectangle and
//! within the tool piece's radius: an affine function less a convex one, so concave, and found in
//! closed form or on the boundary with certified bounds.

use crate::Box3;
use crate::bezier::Patch;
use crate::stack::Piece;
use cad_geom::det::DetMath;

/// Steepest plane kept: past this the box bound is the tighter one anyway (a near-vertical wall).
const MAX_GRADIENT: f64 = 20.0;

/// The region `z <= a x + b y + c + e` over a rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slab {
    a: f64,
    b: f64,
    c: f64,
    e: f64,
    min: [f64; 2],
    max: [f64; 2],
}

impl Slab {
    /// The slab of a patch piece inside `bounds` (its box), when its plane can be fitted (positive
    /// weights, a well-posed fit, not steeper than [`MAX_GRADIENT`]).
    pub fn of(patch: &Patch, bounds: &Box3) -> Option<Slab> {
        let pts: Vec<[f64; 3]> =
            patch.pts.iter().flatten().map(|h| (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3], h[2] / h[3]])).collect::<Option<Vec<_>>>()?;
        if pts.len() < 3 {
            return None;
        }
        // Least squares about the centroid: [sxx sxy; sxy syy] [a b] = [sxz syz].
        let n = pts.len() as f64;
        let m = pts.iter().fold([0.0; 3], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n, s[2] + p[2] / n]);
        let (mut sxx, mut sxy, mut syy, mut sxz, mut syz) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for p in &pts {
            let (x, y, z) = (p[0] - m[0], p[1] - m[1], p[2] - m[2]);
            sxx += x * x;
            sxy += x * y;
            syy += y * y;
            sxz += x * z;
            syz += y * z;
        }
        let det = sxx * syy - sxy * sxy;
        let scale = (sxx + syy).max(f64::MIN_POSITIVE);
        if !(det > 1e-12 * scale * scale) {
            return None;
        }
        let a = (sxz * syy - syz * sxy) / det;
        let b = (syz * sxx - sxz * sxy) / det;
        if !(a.is_finite() && b.is_finite()) || a.det_hypot(b) > MAX_GRADIENT {
            return None;
        }
        let c = m[2] - a * m[0] - b * m[1];
        let e = pts.iter().map(|p| p[2] - (a * p[0] + b * p[1] + c)).fold(f64::NEG_INFINITY, f64::max);
        // Padded for rounding in the fit and in evaluating the plane: a few ulps of the largest
        // value met.
        let size = pts.iter().flatten().fold(c.abs(), |m, v| m.max(v.abs())) * (1.0 + a.abs() + b.abs());
        let e = e + 16.0 * f64::EPSILON * size;
        e.is_finite().then_some(Slab { a, b, c, e, min: [bounds.min[0], bounds.min[1]], max: [bounds.max[0], bounds.max[1]] })
    }

    fn top(&self, x: f64, y: f64) -> f64 {
        self.a * x + self.b * y + self.c + self.e
    }

    fn inside(&self, x: f64, y: f64) -> bool {
        x >= self.min[0] && x <= self.max[0] && y >= self.min[1] && y <= self.max[1]
    }

    /// An upper bound on the highest tip height at `(x, y)` at which `piece` touches the slab
    /// (`None` when the piece can't reach its rectangle): never below the true one, and within
    /// `resolve` of it where the bisection settles.
    pub fn drop(&self, piece: &Piece, x: f64, y: f64, resolve: f64) -> Option<f64> {
        if !convex(piece) {
            return None;
        }
        let r = piece.radius;
        let dx = (self.min[0] - x).max(0.0).max(x - self.max[0]);
        let dy = (self.min[1] - y).max(0.0).max(y - self.max[1]);
        if !(dx.det_hypot(dy) <= r) {
            return None;
        }
        let s = self.a.det_hypot(self.b);
        // Where the unconstrained maximum is, at distance d along the gradient.
        let d = if s == 0.0 {
            0.0
        } else if piece.corner > 0.0 {
            piece.flat + piece.corner * s / (1.0 + s * s).sqrt()
        } else if piece.slope > 0.0 && piece.slope >= s {
            piece.flat
        } else {
            r
        };
        let d = d.min(r);
        let (px, py) = if s == 0.0 { (x, y) } else { (x + d * self.a / s, y + d * self.b / s) };
        // (The point found lies within the radius; rounding may put it an ulp past.)
        let value = |qx: f64, qy: f64| -> Option<f64> { piece.height((qx - x).det_hypot(qy - y).min(r)).map(|h| self.top(qx, qy) - h) };
        if self.inside(px, py) {
            return value(px, py);
        }
        // Otherwise the maximum over the rectangle within the radius is on its boundary: the
        // rectangle's sides inside the circle, and the circle inside the rectangle.
        let mut best = f64::NEG_INFINITY;
        // On the circle the profile is h(r), so the largest top there: in the gradient's direction
        // if that point is in the rectangle, else at an arc end (on a side, taken below).
        let hr = piece.height(r)?;
        if s > 0.0 {
            let (qx, qy) = (x + r * self.a / s, y + r * self.b / s);
            if self.inside(qx, qy) {
                best = best.max(self.top(qx, qy) - hr);
            }
        }
        let corners = [[self.min[0], self.min[1]], [self.max[0], self.min[1]], [self.max[0], self.max[1]], [self.min[0], self.max[1]]];
        for k in 0..4 {
            let (p, q) = (corners[k], corners[(k + 1) % 4]);
            if let Some(v) = self.side(piece, x, y, p, q, resolve) {
                best = best.max(v);
            }
        }
        best.is_finite().then_some(best)
    }

    /// The largest value along one side of the rectangle, within the piece's radius: concave, so
    /// bounded above by tangents at the ends of a shrinking bracket.
    fn side(&self, piece: &Piece, x: f64, y: f64, p: [f64; 2], q: [f64; 2], resolve: f64) -> Option<f64> {
        let (ux, uy) = (q[0] - p[0], q[1] - p[1]);
        let (t0, t1) = clip(p, ux, uy, x, y, piece.radius)?;
        let f = |t: f64| -> Option<(f64, f64)> {
            let (qx, qy) = (p[0] + ux * t, p[1] + uy * t);
            let (ex, ey) = (qx - x, qy - y);
            let d = ex.det_hypot(ey).min(piece.radius);
            let h = piece.height(d)?;
            let dd = if d > 0.0 { (ex * ux + ey * uy) / d } else { 0.0 };
            let slope = if dd == 0.0 { 0.0 } else { piece.rate(d) * dd };
            Some((self.top(qx, qy) - h, self.a * ux + self.b * uy - slope))
        };
        let (mut lo, mut hi) = (t0, t1);
        let (mut flo, mut glo) = f(lo)?;
        let (mut fhi, mut ghi) = f(hi)?;
        let mut best = flo.max(fhi);
        for _ in 0..80 {
            if glo.is_finite() && glo <= 0.0 {
                return Some(best.max(flo));
            }
            if ghi.is_finite() && ghi >= 0.0 {
                return Some(best.max(fhi));
            }
            if glo.is_finite() && ghi.is_finite() && glo > ghi {
                let tc = ((fhi - ghi * hi) - (flo - glo * lo)) / (glo - ghi);
                let bound = flo + glo * (tc.clamp(lo, hi) - lo);
                if bound - best <= resolve {
                    return Some(bound.max(best));
                }
            }
            if hi - lo <= 1e-12 {
                break;
            }
            let m = 0.5 * (lo + hi);
            let (fm, gm) = f(m)?;
            best = best.max(fm);
            if gm >= 0.0 {
                (lo, flo, glo) = (m, fm, gm);
            } else {
                (hi, fhi, ghi) = (m, fm, gm);
            }
        }
        // Not settled: the top over the bracket less the lowest the profile goes.
        let top = self.top(p[0] + ux * lo, p[1] + uy * lo).max(self.top(p[0] + ux * hi, p[1] + uy * hi));
        Some((top - piece.lift).max(best))
    }
}

impl Slab {
    /// An upper bound on how far `piece`, its tip moving straight from `a` to `b`, reaches into
    /// the slab at its worst: the largest `drop(p(t)) - z(t)` along the move (`None` when it never
    /// comes within its radius of the rectangle).
    ///
    /// The drop is the largest of a function jointly concave in the face point and the tool's
    /// place, so it is concave in the place, and less the move's straight height it is concave in
    /// `t`. A concave function lies below every chord's extension beyond the chord: sampled at
    /// `SAMPLES + 1` evenly spaced places, each stretch between two samples lies below the chords
    /// of its neighbours on both sides. Each sample is itself an upper bound within `resolve`,
    /// which can lower an extended chord by as much over one step, so `resolve` is added.
    pub fn sweep(&self, piece: &Piece, a: [f64; 3], b: [f64; 3], resolve: f64) -> Option<f64> {
        const SAMPLES: usize = 8;
        if !convex(piece) {
            return None;
        }
        let target = Box3 { min: [self.min[0], self.min[1], 0.0], max: [self.max[0], self.max[1], 0.0] };
        let (t0, t1) = crate::boxes::reach_interval(&target, piece.radius, a, b)?;
        let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
        if t1 - t0 <= 1e-12 {
            let p = at(t0);
            return self.drop(piece, p[0], p[1], resolve).map(|z| z - p[2]);
        }
        let mut ts = [0.0; SAMPLES + 1];
        let mut gs = [0.0; SAMPLES + 1];
        for k in 0..=SAMPLES {
            let t = t0 + (t1 - t0) * k as f64 / SAMPLES as f64;
            let p = at(t);
            // At the ends of the reach interval the piece may only just touch the rectangle's
            // edge; rounding can then miss it. A miss there is the lowest a concave function can
            // be, so the bound below stays safe if it is skipped: fall back to the box bound.
            let z = self.drop(piece, p[0], p[1], resolve)?;
            ts[k] = t;
            gs[k] = z - p[2];
        }
        let line = |i: usize, j: usize, t: f64| gs[i] + (gs[j] - gs[i]) * (t - ts[i]) / (ts[j] - ts[i]);
        let mut worst = f64::NEG_INFINITY;
        for i in 0..SAMPLES {
            let (lo, hi) = (ts[i], ts[i + 1]);
            // Below the left neighbour's chord extended right, and the right neighbour's extended
            // left; with neither (a single stretch) only the samples' own chord is known, which
            // is not a bound: then give up on this bound.
            let left = (i >= 1).then(|| (i - 1, i));
            let right = (i + 2 <= SAMPLES).then(|| (i + 1, i + 2));
            let bound = match (left, right) {
                (Some((l0, l1)), Some((r0, r1))) => {
                    // The larger of min(two lines) over [lo, hi]: at an end or where they cross.
                    let f = |t: f64| line(l0, l1, t).min(line(r0, r1, t));
                    let mut m = f(lo).max(f(hi));
                    let sl = (gs[l1] - gs[l0]) / (ts[l1] - ts[l0]);
                    let sr = (gs[r1] - gs[r0]) / (ts[r1] - ts[r0]);
                    if sl != sr {
                        let tc = (gs[r0] - sr * ts[r0] - gs[l0] + sl * ts[l0]) / (sl - sr);
                        if tc > lo && tc < hi {
                            m = m.max(f(tc));
                        }
                    }
                    m
                }
                (None, Some((r0, r1))) => line(r0, r1, lo).max(line(r0, r1, hi)),
                (Some((l0, l1)), None) => line(l0, l1, lo).max(line(l0, l1, hi)),
                (None, None) => return None,
            };
            worst = worst.max(bound);
        }
        worst.is_finite().then_some(worst + resolve)
    }
}

/// Whether the piece's profile is one the bounds here hold for: convex and never decreasing on
/// [0, radius] (a flat, then a circular corner or a cone rising outward). Any other piece is left
/// to the box bound alone.
fn convex(p: &Piece) -> bool {
    let finite = [p.lift, p.flat, p.corner, p.slope, p.radius].iter().all(|v| v.is_finite());
    finite && p.flat >= 0.0 && p.corner >= 0.0 && p.slope >= 0.0 && !(p.corner > 0.0 && p.slope > 0.0) && p.radius >= p.flat
}

/// The parameter interval of `p + t u`, `t` in [0, 1], within `r` of `(x, y)`.
fn clip(p: [f64; 2], ux: f64, uy: f64, x: f64, y: f64, r: f64) -> Option<(f64, f64)> {
    let (px, py) = (p[0] - x, p[1] - y);
    let qa = ux * ux + uy * uy;
    let qb = 2.0 * (px * ux + py * uy);
    let qc = px * px + py * py - r * r;
    if qa == 0.0 {
        return (qc <= 0.0).then_some((0.0, 1.0));
    }
    let disc = qb * qb - 4.0 * qa * qc;
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let (t0, t1) = (((-qb - s) / (2.0 * qa)).max(0.0), ((-qb + s) / (2.0 * qa)).min(1.0));
    (t0 <= t1).then_some((t0, t1))
}

/// The band `|n · (x, y) − c| ≤ e` (with `n` a unit vector across it) that holds a piece's XY:
/// fitted across the control points, `e` the furthest control point from its middle line. Every
/// point of the piece lies in its control points' hull when its weights are positive, and the
/// distance across the band is affine, so the piece lies in the band. A tool piece whose axis is
/// further than its radius from the band can't touch the piece: for a curved upright wall this
/// prunes where the box (which a curved strip's chord corner fills out) can't, because the band's
/// width shrinks with the square of the piece's size (Plan - 3D steep and shallow, 2026-12-06).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strip {
    n: [f64; 2],
    c: f64,
    e: f64,
}

impl Strip {
    /// The band of a patch piece, when its weights are positive.
    pub fn of(patch: &Patch) -> Option<Strip> {
        let pts: Vec<[f64; 2]> = patch.pts.iter().flatten().map(|h| (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3]])).collect::<Option<Vec<_>>>()?;
        if pts.is_empty() {
            return None;
        }
        let k = pts.len() as f64;
        let m = pts.iter().fold([0.0; 2], |s, p| [s[0] + p[0] / k, s[1] + p[1] / k]);
        let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
        for p in &pts {
            let (x, y) = (p[0] - m[0], p[1] - m[1]);
            sxx += x * x;
            sxy += x * y;
            syy += y * y;
        }
        // The direction of least spread: the eigenvector of the smaller eigenvalue. Any unit
        // vector gives a true band; this one gives the narrowest.
        let lambda = 0.5 * (sxx + syy) - (0.25 * (sxx - syy).det_powi(2) + sxy * sxy).sqrt();
        let (u, v) = ([lambda - syy, sxy], [sxy, lambda - sxx]);
        let w = if u[0].det_hypot(u[1]) >= v[0].det_hypot(v[1]) { u } else { v };
        let l = w[0].det_hypot(w[1]);
        let n = if l > 0.0 && l.is_finite() {
            [w[0] / l, w[1] / l]
        } else if sxx <= syy {
            [1.0, 0.0]
        } else {
            [0.0, 1.0]
        };
        let c = n[0] * m[0] + n[1] * m[1];
        let e = pts.iter().map(|p| (n[0] * p[0] + n[1] * p[1] - c).abs()).fold(0.0f64, f64::max);
        // Padded for rounding: a few ulps of the largest coordinate met.
        let size = pts.iter().flatten().fold(c.abs(), |s, v| s.max(v.abs()));
        let e = e + 16.0 * f64::EPSILON * size;
        (e.is_finite() && c.is_finite()).then_some(Strip { n, c, e })
    }

    /// A lower bound on the XY distance from `(x, y)` to any point of the piece (0 or less inside
    /// the band).
    pub fn distance(&self, x: f64, y: f64) -> f64 {
        (self.n[0] * x + self.n[1] * y - self.c).abs() - self.e
    }

    /// A lower bound on the XY distance from any point of the segment `a`-`b` to the piece.
    pub fn segment_distance(&self, a: [f64; 3], b: [f64; 3]) -> f64 {
        let (da, db) = (self.n[0] * a[0] + self.n[1] * a[1] - self.c, self.n[0] * b[0] + self.n[1] * b[1] - self.c);
        if (da > 0.0) != (db > 0.0) {
            return -self.e;
        }
        da.abs().min(db.abs()) - self.e
    }
}
