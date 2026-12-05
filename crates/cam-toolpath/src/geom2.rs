//! Plane maths on lines and arcs the strategies need: segment crossings for link checks and
//! restarting a loop at a point. Feature maths on plain values (`crates/math` conventions).

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

use crate::ToolpathError;

/// Lengths closer than this are one point (mm).
pub(crate) const TOL: f64 = 1e-7;

/// Refuses a region with a free-form segment or a non-finite coordinate.
pub(crate) fn check_regions(regions: &[Region2]) -> Result<(), ToolpathError> {
    for region in regions {
        for lp in region.loops() {
            if lp.segs.is_empty() {
                return Err(ToolpathError::NoGeometry);
            }
            for s in &lp.segs {
                match *s {
                    Seg2::Line { a, b } => {
                        if ![a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite()) {
                            return Err(ToolpathError::Parameter { name: "line coordinate", value: f64::NAN });
                        }
                    }
                    Seg2::Arc { center, radius, start, sweep } => {
                        if ![center.x, center.y, radius, start, sweep].iter().all(|v| v.is_finite()) || radius <= 0.0 || sweep == 0.0 {
                            return Err(ToolpathError::Parameter { name: "arc", value: radius });
                        }
                    }
                    _ => return Err(ToolpathError::FreeForm),
                }
            }
        }
    }
    Ok(())
}

/// Whether the open segment `p`-`q` crosses or touches `s` anywhere but within [`TOL`] of `p`
/// or `q`.
pub(crate) fn line_hits_seg(p: Vec2, q: Vec2, s: &Seg2) -> bool {
    let d = q - p;
    let len = d.len();
    if len <= TOL {
        return false;
    }
    let inner = |t: f64| t * len > TOL && (1.0 - t) * len > TOL;
    match *s {
        Seg2::Line { a, b } => {
            let e = b - a;
            let den = d.cross(e);
            if den.abs() <= 1e-12 * len * e.len().max(TOL) {
                // Parallel: a hit only when collinear and overlapping inside the open segment.
                if (a - p).cross(d).abs() > TOL * len {
                    return false;
                }
                let ta = (a - p).dot(d) / (len * len);
                let tb = (b - p).dot(d) / (len * len);
                let (lo, hi) = if ta < tb { (ta, tb) } else { (tb, ta) };
                return hi * len > TOL && (1.0 - lo) * len > TOL;
            }
            let t = (a - p).cross(e) / den;
            let u = (a - p).cross(d) / den;
            (-1e-12..=1.0 + 1e-12).contains(&u) && inner(t)
        }
        Seg2::Arc { center, radius, start, sweep } => {
            // |p + t d - c|^2 = r^2
            let f = p - center;
            let aa = d.dot(d);
            let bb = 2.0 * f.dot(d);
            let cc = f.dot(f) - radius * radius;
            let disc = bb * bb - 4.0 * aa * cc;
            if disc < 0.0 {
                return false;
            }
            let sq = disc.sqrt();
            [(-bb - sq) / (2.0 * aa), (-bb + sq) / (2.0 * aa)]
                .into_iter()
                .any(|t| inner(t) && angle_on_arc((p + d * t - center).angle(), start, sweep))
        }
        _ => true,
    }
}

/// The points where the circular arc `arc` meets segment `s` (lines and arcs; any other
/// segment kind counts as a meeting at the arc's start, so a caller refuses it).
pub(crate) fn arc_meets_seg(arc: &Seg2, s: &Seg2) -> Vec<Vec2> {
    let Seg2::Arc { center: c, radius: r, start: a0, sweep: w } = *arc else {
        return vec![arc.start()];
    };
    let on_arc = |q: Vec2| angle_on_arc((q - c).angle(), a0, w);
    match *s {
        Seg2::Line { a, b } => {
            let d = b - a;
            let aa = d.dot(d);
            if aa <= TOL * TOL {
                return Vec::new();
            }
            let f = a - c;
            let bb = 2.0 * f.dot(d);
            let cc = f.dot(f) - r * r;
            let disc = bb * bb - 4.0 * aa * cc;
            if disc < 0.0 {
                return Vec::new();
            }
            let sq = disc.sqrt();
            [(-bb - sq) / (2.0 * aa), (-bb + sq) / (2.0 * aa)]
                .into_iter()
                .filter(|t| (-1e-12..=1.0 + 1e-12).contains(t))
                .map(|t| a + d * t)
                .filter(|q| on_arc(*q))
                .collect()
        }
        Seg2::Arc { center: c2, radius: r2, start: b0, sweep: w2 } => {
            let dv = c2 - c;
            let dist = dv.len();
            if dist <= TOL {
                // Concentric: they meet only on one circle, where they overlap.
                if (r - r2).abs() > TOL {
                    return Vec::new();
                }
                return [s.start(), s.end()].into_iter().filter(|q| on_arc(*q)).collect();
            }
            if dist > r + r2 + TOL || dist < (r - r2).abs() - TOL {
                return Vec::new();
            }
            let along = (dist * dist + r * r - r2 * r2) / (2.0 * dist);
            let h = (r * r - along * along).max(0.0).sqrt();
            let u = dv * (1.0 / dist);
            let base = c + u * along;
            [base + u.perp() * h, base - u.perp() * h].into_iter().filter(|q| on_arc(*q) && angle_on_arc((*q - c2).angle(), b0, w2)).collect()
        }
        _ => vec![arc.start()],
    }
}

/// The points where two lines or arcs meet (a line or arc with any other kind meets nothing
/// here); collinear overlapping lines meet at the ends of their overlap.
pub(crate) fn seg_meets_seg(a: &Seg2, b: &Seg2) -> Vec<Vec2> {
    match (*a, *b) {
        (Seg2::Arc { .. }, _) => arc_meets_seg(a, b),
        (_, Seg2::Arc { .. }) => arc_meets_seg(b, a),
        (Seg2::Line { a: p, b: q }, Seg2::Line { a: r, b: s }) => {
            let (d, e) = (q - p, s - r);
            let den = d.cross(e);
            let scale = d.len() * e.len();
            if scale <= TOL * TOL {
                return Vec::new();
            }
            if den.abs() <= 1e-12 * scale {
                if (r - p).cross(d).abs() > TOL * d.len() {
                    return Vec::new();
                }
                return [p, q, r, s]
                    .into_iter()
                    .filter(|x| {
                        let x = *x;
                        let on = |u: Vec2, v: Vec2| (x - u).dot(v - u) >= -TOL * (v - u).len() && (x - v).dot(u - v) >= -TOL * (v - u).len();
                        on(p, q) && on(r, s)
                    })
                    .collect();
            }
            let t = (r - p).cross(e) / den;
            let u = (r - p).cross(d) / den;
            if (-1e-12..=1.0 + 1e-12).contains(&t) && (-1e-12..=1.0 + 1e-12).contains(&u) { vec![p + d * t] } else { Vec::new() }
        }
        _ => Vec::new(),
    }
}

/// Whether angle `a` lies on the arc from `start` sweeping `sweep` (either sign), with a little
/// slack.
pub(crate) fn angle_on_arc(a: f64, start: f64, sweep: f64) -> bool {
    let tau = std::f64::consts::TAU;
    if sweep.abs() >= tau - 1e-12 {
        return true;
    }
    let (lo, w) = if sweep >= 0.0 { (start, sweep) } else { (start + sweep, -sweep) };
    let rel = (a - lo).rem_euclid(tau);
    rel <= w + 1e-9 || rel >= tau - 1e-9
}

/// `lp` restarted at parameter `t` (0..1) of segment `i`, as a closed list of segments that
/// starts and ends at that point.
pub(crate) fn restart_loop(lp: &Loop2, i: usize, t: f64) -> Vec<Seg2> {
    let n = lp.segs.len();
    if n == 0 || i >= n {
        return lp.segs.clone();
    }
    let s = &lp.segs[i];
    let (head, tail) = if t <= 1e-12 {
        (None, Some(*s))
    } else if t >= 1.0 - 1e-12 {
        (Some(*s), None)
    } else {
        let (a, b) = s.split_at(t);
        (Some(a), Some(b))
    };
    let mut out = Vec::with_capacity(n + 1);
    out.extend(tail);
    out.extend((1..n).map(|k| lp.segs[(i + k) % n]));
    out.extend(head);
    out
}

/// Splits every full-circle arc into two half arcs, so no move starts and ends at one point.
pub(crate) fn split_full_circles(segs: Vec<Seg2>) -> Vec<Seg2> {
    let mut out = Vec::with_capacity(segs.len());
    for s in segs {
        match s {
            Seg2::Arc { sweep, .. } if sweep.abs() > std::f64::consts::PI + 1e-9 => {
                let (a, b) = s.split_at(0.5);
                out.push(a);
                out.push(b);
            }
            _ => out.push(s),
        }
    }
    out
}

/// The nearest segment start of `lp` to `p`: its index.
pub(crate) fn nearest_start(lp: &Loop2, p: Vec2) -> usize {
    let mut best = (0, f64::INFINITY);
    for (i, s) in lp.segs.iter().enumerate() {
        let d = s.start().dist(p);
        if d < best.1 {
            best = (i, d);
        }
    }
    best.0
}

/// Total length of a list of segments.
pub(crate) fn length(segs: &[Seg2]) -> f64 {
    segs.iter().map(|s| s.length()).sum()
}
