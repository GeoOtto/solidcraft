//! Plane geometry the edits need: lines and circular arcs in the XY plane, their exact crossings
//! (closed form: line-line, line-circle, circle-circle), sub-pieces, and which side of a closed
//! boundary a point is on (crossing parity, so loops may run either way and holes need no
//! orientation).

use cad_geom::det::DetMath;
use std::f64::consts::TAU;

/// Points closer than this are the same point (mm).
pub(crate) const SAME: f64 = 1e-7;

pub(crate) type P2 = [f64; 2];

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

pub(crate) fn dist(a: P2, b: P2) -> f64 {
    let d = sub(a, b);
    dot(d, d).sqrt()
}

/// A line from `a` to `b`, or an arc about `c` of radius `r` from angle `a0` through `sweep`
/// (counter-clockwise positive; a full circle is `sweep = ±TAU`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Seg {
    Line { a: P2, b: P2 },
    Arc { c: P2, r: f64, a0: f64, sweep: f64 },
}

impl Seg {
    pub fn point(&self, t: f64) -> P2 {
        match *self {
            Seg::Line { a, b } => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
            Seg::Arc { c, r, a0, sweep } => {
                let ang = a0 + sweep * t;
                [c[0] + r * ang.det_cos(), c[1] + r * ang.det_sin()]
            }
        }
    }

    pub fn start(&self) -> P2 {
        self.point(0.0)
    }

    pub fn end(&self) -> P2 {
        self.point(1.0)
    }

    pub fn length(&self) -> f64 {
        match *self {
            Seg::Line { a, b } => dist(a, b),
            Seg::Arc { r, sweep, .. } => r * sweep.abs(),
        }
    }

    /// The piece from parameter `t0` to `t1` (either order: `t1 < t0` runs it backwards).
    pub fn piece(&self, t0: f64, t1: f64) -> Seg {
        match *self {
            Seg::Line { .. } => Seg::Line { a: self.point(t0), b: self.point(t1) },
            Seg::Arc { c, r, a0, sweep } => Seg::Arc { c, r, a0: a0 + sweep * t0, sweep: sweep * (t1 - t0) },
        }
    }

    pub fn reversed(&self) -> Seg {
        self.piece(1.0, 0.0)
    }

    /// The parameter of `p` on this piece, when `p` lies on it (within `SAME`, measured along it).
    pub fn param_of(&self, p: P2) -> Option<f64> {
        match *self {
            Seg::Line { a, b } => {
                let d = sub(b, a);
                let len2 = dot(d, d);
                if len2 <= SAME * SAME {
                    return (dist(a, p) <= SAME).then_some(0.0);
                }
                let t = dot(sub(p, a), d) / len2;
                let len = len2.sqrt();
                if t < -SAME / len || t > 1.0 + SAME / len {
                    return None;
                }
                let t = t.clamp(0.0, 1.0);
                (dist(self.point(t), p) <= 1e-6).then_some(t)
            }
            Seg::Arc { c, r, a0, sweep } => {
                if (dist(c, p) - r).abs() > 1e-6 || sweep == 0.0 {
                    return None;
                }
                let q = sub(p, c);
                let ang = q[1].det_atan2(q[0]);
                let along = if sweep > 0.0 { (ang - a0).rem_euclid(TAU) } else { (a0 - ang).rem_euclid(TAU) };
                let span = sweep.abs();
                let tol = SAME / r.max(SAME);
                if along <= span + tol {
                    Some((along / span).clamp(0.0, 1.0))
                } else if TAU - along <= tol {
                    Some(0.0)
                } else {
                    None
                }
            }
        }
    }
}

/// The points where the supporting line or circle of `a` meets that of `b` (no overlaps: a
/// piece lying along another has no crossing points, only touching ends).
fn candidates(a: &Seg, b: &Seg) -> Vec<P2> {
    match (*a, *b) {
        (Seg::Line { a: p, b: q }, Seg::Line { a: u, b: v }) => {
            let d = sub(q, p);
            let e = sub(v, u);
            let den = cross(d, e);
            if den.abs() <= 1e-15 * (dot(d, d).sqrt() * dot(e, e).sqrt()).max(1e-300) {
                return Vec::new();
            }
            let t = cross(sub(u, p), e) / den;
            vec![[p[0] + d[0] * t, p[1] + d[1] * t]]
        }
        (Seg::Line { a: p, b: q }, Seg::Arc { c, r, .. }) | (Seg::Arc { c, r, .. }, Seg::Line { a: p, b: q }) => line_circle(p, q, c, r),
        (Seg::Arc { c: c1, r: r1, .. }, Seg::Arc { c: c2, r: r2, .. }) => circle_circle(c1, r1, c2, r2),
    }
}

fn line_circle(p: P2, q: P2, c: P2, r: f64) -> Vec<P2> {
    let d = sub(q, p);
    let f = sub(p, c);
    let aa = dot(d, d);
    if aa <= SAME * SAME {
        return Vec::new();
    }
    let bb = 2.0 * dot(f, d);
    let cc = dot(f, f) - r * r;
    let disc = bb * bb - 4.0 * aa * cc;
    if disc < 0.0 {
        return Vec::new();
    }
    let s = disc.sqrt();
    let mut out = vec![];
    for t in [(-bb - s) / (2.0 * aa), (-bb + s) / (2.0 * aa)] {
        out.push([p[0] + d[0] * t, p[1] + d[1] * t]);
    }
    if s == 0.0 {
        out.truncate(1);
    }
    out
}

fn circle_circle(c1: P2, r1: f64, c2: P2, r2: f64) -> Vec<P2> {
    let d = dist(c1, c2);
    if d <= SAME || d > r1 + r2 + SAME || d < (r1 - r2).abs() - SAME {
        return Vec::new();
    }
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let u = [(c2[0] - c1[0]) / d, (c2[1] - c1[1]) / d];
    let m = [c1[0] + u[0] * a, c1[1] + u[1] * a];
    if h <= SAME {
        return vec![m];
    }
    vec![[m[0] - u[1] * h, m[1] + u[0] * h], [m[0] + u[1] * h, m[1] - u[0] * h]]
}

/// Where `a` and `b` meet: pairs of parameters `(on a, on b)`.
pub(crate) fn crossings(a: &Seg, b: &Seg) -> Vec<(f64, f64)> {
    candidates(a, b).into_iter().filter_map(|p| Some((a.param_of(p)?, b.param_of(p)?))).collect()
}

/// A closed boundary: one or more loops of pieces.
#[derive(Clone, Debug, Default)]
pub(crate) struct Boundary {
    pub segs: Vec<Seg>,
    /// Bounding box `(min, max)` of every piece, to skip far pieces quickly.
    boxes: Vec<(P2, P2)>,
}

pub(crate) fn bbox(s: &Seg) -> (P2, P2) {
    match *s {
        Seg::Line { a, b } => ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]),
        // The whole circle's box: larger than the arc's, never smaller.
        Seg::Arc { c, r, .. } => ([c[0] - r, c[1] - r], [c[0] + r, c[1] + r]),
    }
}

fn boxes_meet(a: &(P2, P2), b: &(P2, P2)) -> bool {
    a.0[0] <= b.1[0] + 1e-6 && b.0[0] <= a.1[0] + 1e-6 && a.0[1] <= b.1[1] + 1e-6 && b.0[1] <= a.1[1] + 1e-6
}

impl Boundary {
    pub fn new(segs: Vec<Seg>) -> Boundary {
        let boxes = segs.iter().map(bbox).collect();
        Boundary { segs, boxes }
    }

    /// The parameters along `s` where it crosses the boundary, sorted, inside (0, 1).
    pub fn cuts(&self, s: &Seg) -> Vec<f64> {
        let sb = bbox(s);
        let mut ts: Vec<f64> = self
            .segs
            .iter()
            .zip(&self.boxes)
            .filter(|(_, b)| boxes_meet(&sb, b))
            .flat_map(|(b, _)| crossings(s, b).into_iter().map(|(t, _)| t))
            .filter(|t| *t > 1e-12 && *t < 1.0 - 1e-12)
            .collect();
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
        ts
    }

    /// Whether `p` is inside: an odd number of crossings on a ray from it. The ray's direction is
    /// an odd angle so that it passes through a boundary's corner only on a set of measure zero.
    pub fn contains(&self, p: P2) -> bool {
        let far = 1.0e7;
        let a = 35f64.to_radians();
        let dir = [a.det_cos(), a.det_sin()];
        let ray = Seg::Line { a: p, b: [p[0] + dir[0] * far, p[1] + dir[1] * far] };
        let rb = bbox(&ray);
        let mut n = 0usize;
        for (b, bx) in self.segs.iter().zip(&self.boxes) {
            if !boxes_meet(&rb, bx) {
                continue;
            }
            let mut ts: Vec<f64> = crossings(&ray, b).into_iter().map(|(t, _)| t).filter(|t| *t > 0.0).collect();
            ts.dedup_by(|a, b| (*a - *b).abs() <= 1e-15);
            n += ts.len();
        }
        n % 2 == 1
    }
}
