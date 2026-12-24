//! Closed outlines traced along cells (a waterline level, a stock section) fitted with lines and
//! arcs, within a band that says how far the fit may take in past the outline and leave out: the
//! kernel's region operations refuse loops of many short sides with tiny turns, and the 2D
//! clearing slows with every side. Shared by 3D adaptive roughing and the 2.5D strategies (Theo,
//! 2026-12-06), and by steep and shallow's edge band; cam-toolpath re-exports it as
//! `cam_toolpath::outline`.

use cad_geom::det::DetMath;
use solidcraft_math::prelude::*;

use cad_values::{Loop2, Region2, Seg2, Vec2};

/// Twice the signed area of a loop of corners: above zero counter-clockwise.
pub fn area2(lp: &[[f64; 2]]) -> f64 {
    (0..lp.len())
        .map(|k| {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

/// Whether `p` lies inside a loop of corners (even-odd).
pub fn inside(lp: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut odd = false;
    for k in 0..lp.len() {
        let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) {
            odd = !odd;
        }
    }
    odd
}

/// Distance from `p` to the segment `a`-`b`, and where along it (0..1) the nearest point is.
fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, f64) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let raw = if len2 > 0.0 { ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2 } else { 0.0 };
    let t = raw.clamp(0.0, 1.0);
    ((p[0] - a[0] - t * dx).det_hypot(p[1] - a[1] - t * dy), raw)
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).det_hypot(a[1] - b[1])
}

/// Smallest and largest radius an outline arc is given; outside them a line is used, or the
/// corners are kept.
const MIN_FIT_RADIUS: f64 = 0.1;
const MAX_FIT_RADIUS: f64 = 1.0e4;
/// Corners in a row an outline arc may miss before the fit stops reaching further.
const FIT_MISSES: usize = 12;
/// Smallest sweep an outline arc is given (radians); the kernel refuses slivers of arcs.
const MIN_FIT_SWEEP: f64 = 1.0e-3;

/// Whether the line from corner `i` to corner `j` (indices along the loop, `j` may wrap past the
/// end) takes in no more than `e` past the corners between (the area lies on the loop's left), and
/// leaves out no more than `inner`, with the corners in order along it.
fn line_fits(lp: &[[f64; 2]], i: usize, j: usize, e: f64, inner: f64) -> bool {
    let n = lp.len();
    let (a, b) = (lp[i % n], lp[j % n]);
    let len = dist(a, b);
    if !(len > 0.0) {
        return false;
    }
    let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
    let mut last = 0.0;
    for k in i + 1..j {
        let p = lp[k % n];
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        let t = (dx * ux + dy * uy) / len;
        let left = ux * dy - uy * dx;
        if left > e || left < -inner || t < last - 1e-9 || t > 1.0 + 1e-9 {
            return false;
        }
        last = t;
    }
    true
}

/// The circle through `a`, `m` and `b`: centre, radius.
fn circle3(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> Option<([f64; 2], f64)> {
    let d = 2.0 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let (aa, mm, bb) = (a[0] * a[0] + a[1] * a[1], m[0] * m[0] + m[1] * m[1], b[0] * b[0] + b[1] * b[1]);
    let c = [(aa * (m[1] - b[1]) + mm * (b[1] - a[1]) + bb * (a[1] - m[1])) / d, (aa * (b[0] - m[0]) + mm * (a[0] - b[0]) + bb * (m[0] - a[0])) / d];
    let r = dist(c, a);
    (r.is_finite() && c[0].is_finite() && c[1].is_finite()).then_some((c, r))
}

/// The arc from corner `i` to corner `j` through the corner between them, when it takes in no
/// more than `2e` past the corners and sides between (`e` past the corners and sides, `e` more
/// where it bulges between two corners) and leaves out no more than `inner`, with the corners in
/// order along it: `Seg2::Arc` starting exactly at corner `i`.
fn arc_fits(lp: &[[f64; 2]], i: usize, j: usize, e: f64, inner: f64) -> Option<Seg2> {
    if j < i + 2 {
        return None;
    }
    // The circle through the two ends and a corner near the middle. The corners are stair steps,
    // so the middles standing farthest out from the area (right of the line from end to end) are
    // tried first: that circle runs along the steps' outer corners, with the rest on the area's
    // side, where the fit may leave more out.
    let n = lp.len();
    let (a, b) = (lp[i % n], lp[j % n]);
    let half = (j - i) / 2;
    let spread = (half / 2).min(20);
    let right = |k: usize| {
        let p = lp[k % n];
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let mut mids: Vec<usize> = (i + half - spread..=i + half + spread).filter(|&m| m > i && m < j).collect();
    mids.sort_by(|&x, &y| right(x).total_cmp(&right(y)));
    mids.into_iter().take(3).find_map(|mid| arc_through(lp, i, mid, j, e, inner))
}

fn arc_through(lp: &[[f64; 2]], i: usize, mid: usize, j: usize, e: f64, inner: f64) -> Option<Seg2> {
    let n = lp.len();
    let (a, m, b) = (lp[i % n], lp[mid % n], lp[j % n]);
    let (c, r) = circle3(a, m, b)?;
    if !(MIN_FIT_RADIUS..=MAX_FIT_RADIUS).contains(&r) {
        return None;
    }
    let ccw = (m[0] - a[0]) * (b[1] - m[1]) - (m[1] - a[1]) * (b[0] - m[0]) > 0.0;
    let ang = |p: [f64; 2]| (p[1] - c[1]).det_atan2(p[0] - c[0]);
    let start = ang(a);
    // Angle from the start, along the arc's direction, in [0, 2pi).
    let along = |p: [f64; 2]| {
        let d = if ccw { ang(p) - start } else { start - ang(p) };
        d.rem_euclid(std::f64::consts::TAU)
    };
    let sweep = along(b);
    if !(MIN_FIT_SWEEP..=1.5 * std::f64::consts::PI).contains(&sweep) {
        return None;
    }
    // How far a point lies on the side the arc leaves out (the area is on the loop's left: inside
    // a counter-clockwise arc, outside a clockwise one); below zero, the arc takes it in.
    let side = if ccw { 1.0 } else { -1.0 };
    let out = |d: f64| side * (d - r);
    let mut last = 0.0;
    for k in i..j {
        let (p, q) = (lp[k % n], lp[(k + 1) % n]);
        let t = if k + 1 == j { sweep } else { along(q) };
        let uq = out(dist(q, c));
        if t < last - 1e-12 || t > sweep + 1e-12 || uq < -e || uq > inner {
            return None;
        }
        // Along a side the distance from the centre is largest at an end and smallest nearest
        // the centre.
        let (dc, _) = to_segment(c, p, q);
        if (ccw && out(dc) < -e) || (!ccw && out(dc) > inner) {
            return None;
        }
        // The arc between the two corners' places on it bulges from the side by at most its sagitta.
        if r * (1.0 - (0.5 * (t - last)).det_cos()) > e {
            return None;
        }
        last = t;
    }
    Some(Seg2::Arc { center: Vec2::new(c[0], c[1]), radius: r, start, sweep: if ccw { sweep } else { -sweep } })
}

/// A closed loop of corners as lines and arcs that take in at most `slack` past the loop (the
/// area is on its left) and leave out at most half of it plus `steps`, the size of the loop's
/// stair steps ([`fit_band`]). A loop traced along cells has many short sides with tiny turns:
/// the 2D clearing takes several times longer for each side, and the kernel refuses some such
/// loops.
pub fn fit_outline(lp: &[[f64; 2]], slack: f64, steps: f64) -> Loop2 {
    fit_band(lp, slack, 0.5 * slack + steps)
}

/// A closed loop of corners (the area on its left; at least three) as lines and arcs (each
/// starting and ending on a corner, but for the rounded corners between two lines, which are one
/// tangent arc each: [`tangent_corners`]) that take in at most `take_in` past the loop (half at the
/// corners and sides, half where an arc bulges between two corners) and leave out at most
/// `leave_out`. With `leave_out` 0 the fitted area holds the loop's: right for a superset, such
/// as the material left (cam-toolpath's `remaining`).
pub fn fit_band(lp: &[[f64; 2]], take_in: f64, leave_out: f64) -> Loop2 {
    let v = |p: [f64; 2]| Vec2::new(p[0], p[1]);
    let n = lp.len();
    if n < 3 || !(take_in >= 0.0 && leave_out >= 0.0) {
        return Loop2 { segs: (0..n).map(|k| Seg2::Line { a: v(lp[k]), b: v(lp[(k + 1) % n]) }).collect() };
    }
    let e = 0.5 * take_in;
    let inner = leave_out;
    // Start at the sharpest corner, so the loop's seam falls where a piece ends anyway.
    let turn = |k: usize| {
        let (a, b, c) = (lp[(k + n - 1) % n], lp[k], lp[(k + 1) % n]);
        let (u, w) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
        (u[0] * w[1] - u[1] * w[0]).det_atan2(u[0] * w[0] + u[1] * w[1]).abs()
    };
    let first = (0..n).max_by(|&x, &y| turn(x).total_cmp(&turn(y))).unwrap_or(0);
    let mut segs = Vec::new();
    // The corners each piece runs between (the second may wrap past the end).
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = first;
    let end = first + n;
    while i < end {
        // The farthest corner a line reaches, then the farthest an arc reaches past it.
        let mut j = i + 1;
        while j < end && line_fits(lp, i, j + 1, e, inner) {
            j += 1;
        }
        // Stair steps make the reach uneven: a corner past one the arc misses may still be
        // reached, so a few misses in a row are allowed before giving up.
        let mut arc = None;
        let mut misses = 0;
        for k in j + 1..=end {
            match arc_fits(lp, i, k, e, inner) {
                Some(a) => {
                    arc = Some((k, a));
                    misses = 0;
                }
                None => {
                    misses += 1;
                    if misses > FIT_MISSES {
                        break;
                    }
                }
            }
        }
        match arc {
            Some((k, a)) if k > j => {
                segs.push(a);
                spans.push((i, k));
                i = k;
            }
            _ => {
                segs.push(Seg2::Line { a: v(lp[i % n]), b: v(lp[j % n]) });
                spans.push((i, j));
                i = j;
            }
        }
    }
    // Every piece ends on a corner of the loop; arcs end there to rounding, so their neighbours
    // start where they end.
    let ends: Vec<Vec2> = segs.iter().map(|s| s.end()).collect();
    for k in 0..segs.len() {
        let prev = ends[(k + segs.len() - 1) % segs.len()];
        if let Seg2::Line { a, .. } = &mut segs[k] {
            *a = prev;
        }
    }
    Loop2 { segs: tangent_corners(lp, segs, &spans, e, inner) }
}

/// Smallest and largest turn between two lines (radians) that [`tangent_corners`] rounds with
/// one arc.
const MIN_CORNER_TURN: f64 = 0.05;
const MAX_CORNER_TURN: f64 = 3.0;
/// Points along each side of the loop at which a rounded corner is held to the fit.
const CORNER_SIDE_CHECKS: usize = 8;

/// The fitted pieces with each rounded corner between two lines as ONE arc tangent to both.
///
/// The greedy fit ends every piece on a corner of the loop, so where an arc meets a line the
/// direction jumps a little, and the loop's seam can split a corner into two arcs. Offsetting
/// such a join leaves a tiny piece beside a tiny arc at every step, which the 2D clearing pays
/// for on every pass. Here the arcs between two lines give way to the fillet tangent to both
/// lines, when one holds the loop's corners and sides to the same fit (`e` taken in at the
/// corners, `2e` along the sides, `inner` left out); else the pieces stay as they were. `spans`
/// are the corners each piece runs between.
fn tangent_corners(lp: &[[f64; 2]], segs: Vec<Seg2>, spans: &[(usize, usize)], e: f64, inner: f64) -> Vec<Seg2> {
    let (n, m) = (lp.len(), segs.len());
    if m < 3 || spans.len() != m {
        return segs;
    }
    let is_line = |k: usize| matches!(segs[k % m], Seg2::Line { .. });
    // What takes the place of the pieces after line `k`, up to the next line: the line's new
    // end, the arc, the next line's new start.
    let mut fillets: Vec<Option<(usize, Vec2, Seg2, Vec2)>> = vec![None; m];
    for k in 0..m {
        if !is_line(k) || is_line(k + 1) {
            continue;
        }
        let Some(run) = (1..m).find(|&d| is_line(k + 1 + d)) else { continue };
        let next = (k + 1 + run) % m;
        if next == k {
            continue;
        }
        let (Seg2::Line { a: a1, b: b1 }, Seg2::Line { a: a2, b: b2 }) = (segs[k], segs[next]) else { continue };
        let radii: Vec<f64> = (1..=run).filter_map(|d| if let Seg2::Arc { radius, .. } = segs[(k + d) % m] { Some(radius) } else { None }).collect();
        // The corners the fillet answers for: from the middle of the first line to the middle of
        // the second (the far halves belong to the corners at the lines' other ends).
        let (s1, e1) = spans[k];
        let (mut s2, mut e2) = spans[next];
        while s2 < e1 {
            s2 += n;
            e2 += n;
        }
        let range = (s1 + e1).div_ceil(2)..=(s2 + e2) / 2;
        if let Some((t1, arc, t2)) = fillet(lp, [a1, b1], [a2, b2], &radii, range, e, inner) {
            fillets[k] = Some((run, t1, arc, t2));
        }
    }
    if fillets.iter().all(Option::is_none) {
        return segs;
    }
    let mut out = Vec::with_capacity(m);
    let mut starts: Vec<Option<Vec2>> = vec![None; m];
    let mut skip = vec![false; m];
    for (k, f) in fillets.iter().enumerate() {
        if let Some((run, _, _, t2)) = f {
            for d in 1..=*run {
                skip[(k + d) % m] = true;
            }
            starts[(k + 1 + run) % m] = Some(*t2);
        }
    }
    for k in 0..m {
        if skip[k] {
            continue;
        }
        match (segs[k], &fillets[k]) {
            (Seg2::Line { a, b }, f) => {
                let a = starts[k].unwrap_or(a);
                match f {
                    Some((_, t1, arc, _)) => {
                        out.push(Seg2::Line { a, b: *t1 });
                        out.push(*arc);
                    }
                    None => out.push(Seg2::Line { a, b }),
                }
            }
            (other, _) => out.push(other),
        }
    }
    out
}

/// The arc tangent to the lines `l1` and `l2` (each start, end; `l1` comes first along the loop)
/// that holds the loop's corners in `range` and the sides between them to the fit, tried at the
/// radii the two lines' ends suggest and at `radii`: where it leaves `l1`, the arc, where it
/// meets `l2`.
fn fillet(
    lp: &[[f64; 2]],
    l1: [Vec2; 2],
    l2: [Vec2; 2],
    radii: &[f64],
    range: std::ops::RangeInclusive<usize>,
    e: f64,
    inner: f64,
) -> Option<(Vec2, Seg2, Vec2)> {
    let n = lp.len();
    let (len1, len2) = (dist([l1[0].x, l1[0].y], [l1[1].x, l1[1].y]), dist([l2[0].x, l2[0].y], [l2[1].x, l2[1].y]));
    if !(len1 > 0.0 && len2 > 0.0) {
        return None;
    }
    let u1 = [(l1[1].x - l1[0].x) / len1, (l1[1].y - l1[0].y) / len1];
    let u2 = [(l2[1].x - l2[0].x) / len2, (l2[1].y - l2[0].y) / len2];
    let cross = u1[0] * u2[1] - u1[1] * u2[0];
    let turn = cross.det_atan2(u1[0] * u2[0] + u1[1] * u2[1]);
    if !(MIN_CORNER_TURN..=MAX_CORNER_TURN).contains(&turn.abs()) {
        return None;
    }
    // Where the two lines cross: `l1`'s end plus `w` along it.
    let w = ((l2[0].x - l1[1].x) * u2[1] - (l2[0].y - l1[1].y) * u2[0]) / cross;
    let x = [l1[1].x + w * u1[0], l1[1].y + w * u1[1]];
    // Along `l1` from its start to the crossing, and along `l2` from the crossing to its end.
    let d1 = len1 + w;
    let d2 = (l2[1].x - x[0]) * u2[0] + (l2[1].y - x[1]) * u2[1];
    let half = (0.5 * turn.abs()).det_tan();
    let side = if turn > 0.0 { 1.0 } else { -1.0 };
    // The tangent lengths that put the arc's ends at the lines' ends, and between; then the
    // fitted arcs' own radii.
    let (g1, g2) = (w.abs(), (d2 - len2).abs());
    let mut tries = vec![0.5 * (g1 + g2) / half, g1 / half, g2 / half];
    tries.extend_from_slice(radii);
    for scale in [0.9, 1.1, 0.8, 1.2, 0.7, 1.3] {
        tries.push(scale * 0.5 * (g1 + g2) / half);
    }
    tries.into_iter().find_map(|r| {
        if !(MIN_FIT_RADIUS..=MAX_FIT_RADIUS).contains(&r) {
            return None;
        }
        let t = r * half;
        // Each line keeps at least half its length, so the corners at its two ends never meet.
        if !(d1 - t >= 0.5 * len1 && d2 - t >= 0.5 * len2) {
            return None;
        }
        let t1 = [x[0] - t * u1[0], x[1] - t * u1[1]];
        let t2 = [x[0] + t * u2[0], x[1] + t * u2[1]];
        let c = [t1[0] - side * r * u1[1], t1[1] + side * r * u1[0]];
        // How far a point of the loop is left out of the fitted area (below zero: taken in).
        let out = |p: [f64; 2]| {
            if (p[0] - t1[0]) * u1[0] + (p[1] - t1[1]) * u1[1] <= 0.0 {
                -(u1[0] * (p[1] - t1[1]) - u1[1] * (p[0] - t1[0]))
            } else if (p[0] - t2[0]) * u2[0] + (p[1] - t2[1]) * u2[1] >= 0.0 {
                -(u2[0] * (p[1] - t2[1]) - u2[1] * (p[0] - t2[0]))
            } else {
                side * (dist(p, c) - r)
            }
        };
        for k in range.clone() {
            let p = lp[k % n];
            let o = out(p);
            if o < -e || o > inner {
                return None;
            }
            if k == *range.end() {
                break;
            }
            let q = lp[(k + 1) % n];
            for i in 1..=CORNER_SIDE_CHECKS {
                let f = i as f64 / (CORNER_SIDE_CHECKS + 1) as f64;
                let o = out([p[0] + f * (q[0] - p[0]), p[1] + f * (q[1] - p[1])]);
                if o < -2.0 * e || o > inner {
                    return None;
                }
            }
        }
        let start = (t1[1] - c[1]).det_atan2(t1[0] - c[0]);
        Some((Vec2::new(t1[0], t1[1]), Seg2::Arc { center: Vec2::new(c[0], c[1]), radius: r, start, sweep: turn }, Vec2::new(t2[0], t2[1])))
    })
}

/// Loops (outer counter-clockwise, holes clockwise, as [`crate::waterline::level`] gives them) as regions:
/// each hole in the smallest outer loop holding it.
pub fn regions_of(loops: &[Vec<[f64; 2]>], slack: f64, steps: f64) -> Vec<Region2> {
    let outers: Vec<usize> = (0..loops.len()).filter(|&i| loops[i].len() >= 3 && area2(&loops[i]) > 0.0).collect();
    let mut holes: Vec<Vec<Loop2>> = vec![Vec::new(); outers.len()];
    for lp in loops {
        if lp.len() < 3 || area2(lp) >= 0.0 {
            continue;
        }
        let holder =
            outers.iter().enumerate().filter(|(_, o)| inside(&loops[**o], lp[0])).min_by(|a, b| area2(&loops[*a.1]).total_cmp(&area2(&loops[*b.1])));
        if let Some((k, _)) = holder {
            holes[k].push(fit_outline(lp, slack, steps));
        }
    }
    outers.iter().zip(holes).map(|(&o, h)| Region2 { outer: fit_outline(&loops[o], slack, steps), holes: h }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loop's corners and points along the fit (512 a piece, so the chords between them sit
    /// within 1e-7 of an arc): how far the fit takes in past the loop (the
    /// area is on its left) and leaves out, both measured as distance to the other.
    fn sides(lp: &[[f64; 2]], fit: &Loop2) -> (f64, f64) {
        let on_fit: Vec<[f64; 2]> = fit.segs.iter().flat_map(|s| (0..=512).map(move |k| s.point_at(k as f64 / 512.0))).map(|p| [p.x, p.y]).collect();
        let near =
            |p: [f64; 2], pts: &[[f64; 2]]| (0..pts.len()).map(|k| to_segment(p, pts[k], pts[(k + 1) % pts.len()]).0).fold(f64::INFINITY, f64::min);
        let (mut take_in, mut leave_out) = (0.0f64, 0.0f64);
        for &p in &on_fit {
            let d = near(p, lp);
            if inside(lp, p) { leave_out = leave_out.max(d) } else { take_in = take_in.max(d) }
        }
        for &p in lp {
            let d = near(p, &on_fit);
            if !inside(&on_fit, p) {
                leave_out = leave_out.max(d)
            }
        }
        (take_in, leave_out)
    }

    /// A circle of radius 10 traced along 0.1 cells: stair steps.
    fn stairs() -> Vec<[f64; 2]> {
        let c = 0.1;
        let mut lp: Vec<[f64; 2]> = Vec::new();
        for k in 0..2000 {
            let t = std::f64::consts::TAU * k as f64 / 2000.0;
            let p = [(10.0 * t.det_cos() / c).round() * c, (10.0 * t.det_sin() / c).round() * c];
            if lp.last() != Some(&p) {
                lp.push(p);
            }
        }
        while lp.len() > 1 && lp.first() == lp.last() {
            lp.pop();
        }
        lp
    }

    #[test]
    fn a_fitted_stair_loop_stays_in_its_band_with_few_sides() {
        let lp = stairs();
        assert!(area2(&lp) > 0.0);
        for (take, leave) in [(0.1, 0.25), (0.05, 0.0)] {
            let fit = fit_band(&lp, take, leave);
            let (ti, lo) = sides(&lp, &fit);
            if leave > 0.0 {
                assert!(fit.segs.len() < lp.len() / 4, "{} sides from {}", fit.segs.len(), lp.len());
            }
            assert!(ti <= take + 1e-6, "took in {ti} > {take}");
            assert!(lo <= leave + 1e-6, "left out {lo} > {leave}");
        }
    }

    #[test]
    fn a_closed_fit_joins_end_to_start() {
        let fit = fit_band(&stairs(), 0.1, 0.1);
        for k in 0..fit.segs.len() {
            let (a, b) = (fit.segs[k].end(), fit.segs[(k + 1) % fit.segs.len()].start());
            assert!((a.x - b.x).det_hypot(a.y - b.y) < 1e-6);
        }
    }

    #[test]
    fn regions_put_each_hole_in_its_smallest_outer_loop() {
        let sq = |h: f64, ccw: bool| {
            let mut v = vec![[-h, -h], [h, -h], [h, h], [-h, h]];
            if !ccw {
                v.reverse();
            }
            v
        };
        let rs = regions_of(&[sq(10.0, true), sq(5.0, false), sq(3.0, true), sq(1.0, false)], 0.1, 0.0);
        assert_eq!(rs.len(), 2);
        assert_eq!(rs.iter().map(|r| r.holes.len()).sum::<usize>(), 2);
        assert!(!inside(&sq(1.0, true), [2.0, 0.0]));
    }
}
