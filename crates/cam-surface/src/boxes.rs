//! Axis-aligned boxes in the toolpath frame, and the exact contact of a tool piece with one.

use crate::stack::Piece;
use cad_geom::det::DetMath;

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box3 {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Box3 {
    /// The box round `points`; `None` when there are none or any is missing or not finite.
    pub fn of_points(points: impl IntoIterator<Item = Option<[f64; 3]>>) -> Option<Box3> {
        let mut b: Option<Box3> = None;
        for p in points {
            let p = p?;
            if !p.iter().all(|v| v.is_finite()) {
                return None;
            }
            b = Some(match b {
                None => Box3 { min: p, max: p },
                Some(b) => Box3 {
                    min: [b.min[0].min(p[0]), b.min[1].min(p[1]), b.min[2].min(p[2])],
                    max: [b.max[0].max(p[0]), b.max[1].max(p[1]), b.max[2].max(p[2])],
                },
            });
        }
        b
    }

    /// The smallest box holding both.
    pub fn union(&self, o: &Box3) -> Box3 {
        Box3 {
            min: [self.min[0].min(o.min[0]), self.min[1].min(o.min[1]), self.min[2].min(o.min[2])],
            max: [self.max[0].max(o.max[0]), self.max[1].max(o.max[1]), self.max[2].max(o.max[2])],
        }
    }

    /// Its longest side.
    pub fn size(&self) -> f64 {
        (0..3).map(|i| self.max[i] - self.min[i]).fold(0.0, f64::max)
    }

    /// Whether the box is no wider than `w` across (in XY) and at least four times as tall as
    /// wide: a piece of a near-upright wall, where halving along the axis can't settle a height
    /// (the tool's side meets it: the height is ill-conditioned, the distance is not).
    pub fn upright_within(&self, w: f64) -> bool {
        let xy = (self.max[0] - self.min[0]).max(self.max[1] - self.min[1]);
        xy <= w && self.max[2] - self.min[2] >= 4.0 * xy
    }

    /// The XY distance from `(x, y)` to the box's XY rectangle (0 inside it).
    pub fn xy_distance(&self, x: f64, y: f64) -> f64 {
        let dx = (self.min[0] - x).max(0.0).max(x - self.max[0]);
        let dy = (self.min[1] - y).max(0.0).max(y - self.max[1]);
        dx.det_hypot(dy)
    }

    /// The highest tip height at `(x, y)` at which `piece` touches the box (lowered along Z), or
    /// `None` when the piece misses it. Exact for the box: the box's top at its nearest point in
    /// XY, less the profile there (the profile never decreases outward).
    pub fn drop(&self, piece: &Piece, x: f64, y: f64) -> Option<f64> {
        piece.height(self.xy_distance(x, y)).map(|h| self.max[2] - h)
    }
}

/// How far the tip of `piece`, moving straight from `a` to `b`, is from touching `target` at its
/// worst: the largest `top(q) - h(d) - z(t)` over the move, where `q` runs over the target's top
/// at its nearest XY point. Positive means the piece reaches into the target. `target` is a box
/// (a point when its sides are 0). Certified: the answer is never below the true worst value;
/// `None` when the piece never comes within its radius in XY.
///
/// Along the move the XY distance to the box is convex and the profile is convex and never
/// decreasing, so `top - h(d(t))` is concave and so is the value: bisection with tangent bounds
/// at both ends of the bracket finds its maximum, bounded above, within `resolve`.
pub fn sweep_reach(target: &Box3, piece: &Piece, a: [f64; 3], b: [f64; 3], resolve: f64) -> Option<f64> {
    let (t0, t1) = reach_interval(target, piece.radius, a, b)?;
    let f = |t: f64| -> Option<(f64, f64)> {
        let x = a[0] + (b[0] - a[0]) * t;
        let y = a[1] + (b[1] - a[1]) * t;
        let z = a[2] + (b[2] - a[2]) * t;
        let d = target.xy_distance(x, y);
        let h = piece.height(d.min(piece.radius))?;
        // d'(t): the change of the XY distance along the move.
        let dx = (target.min[0] - x).max(0.0).max(x - target.max[0]) * if x < target.min[0] { -1.0 } else { 1.0 };
        let dy = (target.min[1] - y).max(0.0).max(y - target.max[1]) * if y < target.min[1] { -1.0 } else { 1.0 };
        let dd = if d > 0.0 { (dx * (b[0] - a[0]) + dy * (b[1] - a[1])) / d } else { 0.0 };
        let slope = if dd == 0.0 { 0.0 } else { piece.rate(d) * dd };
        Some((target.max[2] - h - z, -slope - (b[2] - a[2])))
    };
    let (mut lo, mut hi) = (t0, t1);
    let (mut flo, mut glo) = f(lo)?;
    let (mut fhi, mut ghi) = f(hi)?;
    let mut best = flo.max(fhi);
    for _ in 0..80 {
        // Concave: the maximum is at an end when the slopes say so.
        if glo.is_finite() && glo <= 0.0 {
            return Some(best.max(flo));
        }
        if ghi.is_finite() && ghi >= 0.0 {
            return Some(best.max(fhi));
        }
        // Tangent bound: below both tangents, so below where they cross.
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
    // Unsettled (an infinite slope at a rim, where the piece's side is upright): the largest the
    // value can be is the target's top over the lowest the profile and the move reach in the
    // bracket. The profile never falls with the distance, and the distance changes no faster than
    // the move goes in XY, so within the bracket it is never under the ends' mean less half the
    // bracket's length: at a rim that is the rim's height, not the tip's.
    let zmin = (a[2] + (b[2] - a[2]) * lo).min(a[2] + (b[2] - a[2]) * hi);
    let at = |t: f64| target.xy_distance(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
    let len = (b[0] - a[0]).det_hypot(b[1] - a[1]);
    let dmin = (0.5 * (at(lo) + at(hi) - (hi - lo) * len)).clamp(0.0, piece.radius);
    let h = piece.height(dmin).unwrap_or(piece.lift).max(piece.lift);
    Some(target.max[2] - h - zmin)
}

/// The interval of the move's parameter where its XY point is within `r` of the box's XY rectangle.
pub(crate) fn reach_interval(target: &Box3, r: f64, a: [f64; 3], b: [f64; 3]) -> Option<(f64, f64)> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut take = |s: Option<(f64, f64)>| {
        if let Some((s0, s1)) = s {
            lo = lo.min(s0);
            hi = hi.max(s1);
        }
    };
    // The rounded rectangle is the union of two crosses of the rectangle and four discs.
    take(clip_rect(a, dx, dy, [target.min[0] - r, target.min[1]], [target.max[0] + r, target.max[1]]));
    take(clip_rect(a, dx, dy, [target.min[0], target.min[1] - r], [target.max[0], target.max[1] + r]));
    for cx in [target.min[0], target.max[0]] {
        for cy in [target.min[1], target.max[1]] {
            take(clip_disc(a, dx, dy, cx, cy, r));
        }
    }
    (lo <= hi).then_some((lo, hi))
}

fn clip_rect(a: [f64; 3], dx: f64, dy: f64, min: [f64; 2], max: [f64; 2]) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, d, lo, hi) in [(a[0], dx, min[0], max[0]), (a[1], dy, min[1], max[1])] {
        if d == 0.0 {
            if p < lo || p > hi {
                return None;
            }
        } else {
            let (mut s0, mut s1) = ((lo - p) / d, (hi - p) / d);
            if s0 > s1 {
                std::mem::swap(&mut s0, &mut s1);
            }
            t0 = t0.max(s0);
            t1 = t1.min(s1);
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

fn clip_disc(a: [f64; 3], dx: f64, dy: f64, cx: f64, cy: f64, r: f64) -> Option<(f64, f64)> {
    let (px, py) = (a[0] - cx, a[1] - cy);
    let qa = dx * dx + dy * dy;
    let qb = 2.0 * (px * dx + py * dy);
    let qc = px * px + py * py - r * r;
    if qa == 0.0 {
        return (qc <= 0.0).then_some((0.0, 1.0));
    }
    let disc = qb * qb - 4.0 * qa * qc;
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let (s0, s1) = ((-qb - s) / (2.0 * qa), (-qb + s) / (2.0 * qa));
    let (t0, t1) = (s0.max(0.0), s1.min(1.0));
    (t0 <= t1).then_some((t0, t1))
}
