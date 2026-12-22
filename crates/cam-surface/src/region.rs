//! Checks on a region given as closed loops of straight lines (a `Boundary3d::Region`, or any
//! tool-centre region handed to a strategy): a loop that has no area, crosses itself or another
//! loop, or runs the wrong way is refused as an invalid value, never cut around (Verify Vera,
//! 2026-12-06).

use crate::SurfaceError;
use cad_geom::det::DetMath;

/// Most lines over all a region's loops this check takes (it compares every pair).
pub const MAX_REGION_LINES: usize = 5000;

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Twice the loop's signed area (positive counter-clockwise).
pub fn area2(lp: &[[f64; 2]]) -> f64 {
    (0..lp.len()).map(|k| cross([0.0, 0.0], lp[k], lp[(k + 1) % lp.len()])).sum()
}

/// Whether `p` is inside the loop (even-odd).
fn inside(lp: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut odd = false;
    for k in 0..lp.len() {
        let (c, d) = (lp[k], lp[(k + 1) % lp.len()]);
        if (c[1] <= p[1]) != (d[1] <= p[1]) && p[0] < c[0] + (d[0] - c[0]) * (p[1] - c[1]) / (d[1] - c[1]) {
            odd = !odd;
        }
    }
    odd
}

/// Whether two segments meet anywhere (touching counts).
fn meet(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let (d1, d2, d3, d4) = (cross(a, b, c), cross(a, b, d), cross(c, d, a), cross(c, d, b));
    let on =
        |p: [f64; 2], q: [f64; 2], r: [f64; 2]| r[0] >= p[0].min(q[0]) && r[0] <= p[0].max(q[0]) && r[1] >= p[1].min(q[1]) && r[1] <= p[1].max(q[1]);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0)) {
        return true;
    }
    (d1 == 0.0 && on(a, b, c)) || (d2 == 0.0 && on(a, b, d)) || (d3 == 0.0 && on(c, d, a)) || (d4 == 0.0 && on(c, d, b))
}

/// Where two segments that meet do so: their crossing, else (along one line) the first end of
/// one lying on the other.
fn crossing(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> [f64; 2] {
    let (r, s) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
    let den = r[0] * s[1] - r[1] * s[0];
    if den != 0.0 {
        let t = ((c[0] - a[0]) * s[1] - (c[1] - a[1]) * s[0]) / den;
        return [a[0] + t * r[0], a[1] + t * r[1]];
    }
    let on = |p: [f64; 2], q: [f64; 2], x: [f64; 2]| x[0] >= p[0].min(q[0]) && x[0] <= p[0].max(q[0]) && x[1] >= p[1].min(q[1]) && x[1] <= p[1].max(q[1]);
    [c, d, a, b].into_iter().find(|&x| on(a, b, x) && on(c, d, x)).unwrap_or(a)
}

/// Refuses a region whose loops are not simple, disjoint, of some area, and oriented as nested
/// (outer loops counter-clockwise, a loop inside an odd number of others clockwise).
pub fn check_region(loops: &[Vec<[f64; 2]>]) -> Result<(), SurfaceError> {
    let bad = |why, p: [f64; 2]| Err(SurfaceError::Region { why, x: p[0], y: p[1] });
    let lines: usize = loops.iter().map(Vec::len).sum();
    if loops.is_empty() || lines > MAX_REGION_LINES {
        return Err(SurfaceError::Parameter { name: "region (no loops, or too many lines)", value: lines as f64 });
    }
    for lp in loops {
        if lp.len() < 3 || lp.iter().any(|p| !(p[0].is_finite() && p[1].is_finite())) {
            return bad("a loop has fewer than 3 points, or a point that is not a number", lp.iter().copied().find(|p| p[0].is_finite() && p[1].is_finite()).unwrap_or([0.0; 2]));
        }
        let scale = lp.iter().fold(1.0f64, |m, p| m.max(p[0].abs()).max(p[1].abs()));
        if area2(lp).abs() <= 1e-12 * scale * scale {
            return bad("a loop has no area", lp[0]);
        }
    }
    // Every pair of lines meets only where neighbours share an end.
    let segs: Vec<(usize, usize, [f64; 2], [f64; 2])> =
        loops.iter().enumerate().flat_map(|(l, lp)| (0..lp.len()).map(move |k| (l, k, lp[k], lp[(k + 1) % lp.len()]))).collect();
    for (i, &(li, ki, a, b)) in segs.iter().enumerate() {
        if a == b {
            return bad("a loop has a line of no length", a);
        }
        for &(lj, kj, c, d) in &segs[i + 1..] {
            if li == lj {
                let n = loops[li].len();
                if kj == ki + 1 || (ki == 0 && kj == n - 1) {
                    // Neighbours share one end; they may not run back over each other.
                    let (shared, other_a, other_b) = if kj == ki + 1 { (b, a, d) } else { (a, b, c) };
                    if cross(shared, other_a, other_b) == 0.0
                        && (other_a[0] - shared[0]) * (other_b[0] - shared[0]) + (other_a[1] - shared[1]) * (other_b[1] - shared[1]) > 0.0
                    {
                        return bad("a loop doubles back on itself", shared);
                    }
                    continue;
                }
            }
            if meet(a, b, c, d) {
                return bad("its loops cross or touch", crossing(a, b, c, d));
            }
        }
    }
    // Orientation by nesting.
    for (i, lp) in loops.iter().enumerate() {
        let depth = loops.iter().enumerate().filter(|&(j, other)| j != i && inside(other, lp[0])).count();
        let ccw = area2(lp) > 0.0;
        if ccw != depth.is_multiple_of(2) {
            return bad("a loop runs the wrong way (outer loops counter-clockwise, holes clockwise)", lp[0]);
        }
    }
    Ok(())
}

/// Distance from `p` to the segment `a`-`b`.
fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).det_hypot(p[1] - a[1] - t * dy)
}

/// Whether the segment from `a` to `b` lies in the region's closure: it crosses no loop's line
/// strictly, and its middle is inside or within `slack` of a loop (a pass ends on the boundary).
pub fn holds(loops: &[Vec<[f64; 2]>], a: [f64; 2], b: [f64; 2], slack: f64) -> bool {
    let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    let mut odd = false;
    let mut on = false;
    for lp in loops {
        for k in 0..lp.len() {
            let (c, d) = (lp[k], lp[(k + 1) % lp.len()]);
            let (d1, d2, d3, d4) = (cross(a, b, c), cross(a, b, d), cross(c, d, a), cross(c, d, b));
            let strictly = |u: f64, v: f64| (u > 0.0 && v < 0.0) || (u < 0.0 && v > 0.0);
            // A crossing strictly inside both, and not where `a` or `b` sit on the line.
            if strictly(d1, d2) && strictly(d3, d4) && to_segment(a, c, d) > slack && to_segment(b, c, d) > slack {
                return false;
            }
            if to_segment(m, c, d) <= slack {
                on = true;
            }
        }
        if inside(lp, m) {
            odd = !odd;
        }
    }
    odd || on
}

/// Whether the band of half-width `s` round the segment `a`-`b` lies in the region: the segment
/// holds and no loop's line comes within `s` of it.
pub fn holds_band(loops: &[Vec<[f64; 2]>], a: [f64; 2], b: [f64; 2], s: f64) -> bool {
    if !holds(loops, a, b, 0.0) {
        return false;
    }
    loops.iter().all(|lp| (0..lp.len()).all(|k| segment_gap(a, b, lp[k], lp[(k + 1) % lp.len()]) > s))
}

/// The least distance between two segments.
fn segment_gap(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let (d1, d2, d3, d4) = (cross(a, b, c), cross(a, b, d), cross(c, d, a), cross(c, d, b));
    let crosses = |u: f64, v: f64| (u > 0.0 && v < 0.0) || (u < 0.0 && v > 0.0);
    if crosses(d1, d2) && crosses(d3, d4) {
        return 0.0;
    }
    to_segment(a, c, d).min(to_segment(b, c, d)).min(to_segment(c, a, b)).min(to_segment(d, a, b))
}
