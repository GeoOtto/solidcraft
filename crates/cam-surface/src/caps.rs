//! Caps over openings in the part's top (George, 2026-12-09: "id like to be able to have the 3d
//! toolpaths avoid holes if i want", "and stitch weird holes and go over those is there are any",
//! "like on freeform surfaces"): finishing rides over a hole instead of dropping into it.
//!
//! The faces facing up (seen along the tool) are joined edge to edge; where they leave a closed
//! gap, a hole's or a pocket's mouth, whichever faces its rim runs over, the rim is a loop turning
//! clockwise seen from above (the faces' own outer edges turn counter-clockwise). Each such loop
//! no wider than the operation allows is spanned by a cap: the loop's polygon cut into triangles,
//! split finer, the inner points raised to a smooth blend of the rim's heights, so on a curved
//! face the cap follows the surface's run across the opening instead of a flat lid.
//!
//! A cap only ever lifts the tool (it is ridden on, like a helper surface): it can never put a
//! move into the part. Where a clockwise loop rings a boss's foot instead of a hole, its cap lies
//! inside the boss and changes nothing.

use std::collections::HashMap;

type P3 = [f64; 3];

/// A triangle faces up when its normal's Z share is above this.
const UP: f64 = 0.05;
/// Most times a cap triangle is split in four.
const MAX_SPLITS: u32 = 4;

/// Cap triangles (in the triangles' frame) over every closed opening in the up-facing ones among
/// `tris` no wider than `max_width` (its extent along X or Y), corners closer than `weld` taken as
/// one. Triangles turn counter-clockwise seen from their outside.
pub fn openings(tris: &[[P3; 3]], max_width: f64, weld: f64) -> Vec<[P3; 3]> {
    openings_counted(tris, max_width, weld).0
}

/// [`openings`], with how many openings were capped.
pub fn openings_counted(tris: &[[P3; 3]], max_width: f64, weld: f64) -> (Vec<[P3; 3]>, usize) {
    if !(max_width.is_finite() && max_width > 0.0 && weld.is_finite() && weld > 0.0) {
        return (Vec::new(), 0);
    }
    // Corners welded into ids.
    let mut ids: HashMap<[i64; 3], usize> = HashMap::new();
    let mut points: Vec<P3> = Vec::new();
    let key = |p: &P3| [(p[0] / weld).round() as i64, (p[1] / weld).round() as i64, (p[2] / weld).round() as i64];
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    for t in tris {
        let (u, v) = (sub(t[1], t[0]), sub(t[2], t[0]));
        let n = cross(u, v);
        let len = norm(n);
        if !(len > 0.0) || n[2] <= UP * len || !t.iter().flatten().all(|x| x.is_finite()) {
            continue;
        }
        let mut c = [0usize; 3];
        for (k, p) in t.iter().enumerate() {
            let id = *ids.entry(key(p)).or_insert_with(|| {
                points.push(*p);
                points.len() - 1
            });
            c[k] = id;
        }
        if c[0] == c[1] || c[1] == c[2] || c[2] == c[0] {
            continue;
        }
        for k in 0..3 {
            *edges.entry((c[k], c[(k + 1) % 3])).or_insert(0) += 1;
        }
    }
    // The rim: edges with no partner running the other way.
    let mut next: HashMap<usize, usize> = HashMap::new();
    for (&(a, b), &n) in &edges {
        if n == 1 && !edges.contains_key(&(b, a)) {
            next.insert(a, b);
        }
    }
    let mut caps = Vec::new();
    let mut count = 0;
    let mut used: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let starts: Vec<usize> = next.keys().copied().collect();
    for start in starts {
        if used.contains(&start) {
            continue;
        }
        let mut lp = Vec::new();
        let mut at = start;
        let closed = loop {
            if !used.insert(at) {
                break at == start;
            }
            lp.push(at);
            match next.get(&at) {
                Some(&n) => at = n,
                None => break false,
            }
            if lp.len() > points.len() {
                break false;
            }
        };
        if !closed || lp.len() < 3 {
            continue;
        }
        let pts: Vec<P3> = lp.iter().filter_map(|&i| points.get(i).copied()).collect();
        // Clockwise seen from above: an opening.
        if signed_area(&pts) >= 0.0 {
            continue;
        }
        let (lo, hi) = pts.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| {
            ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
        });
        let width = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        if width > max_width {
            continue;
        }
        caps.extend(cap(&pts, width));
        count += 1;
    }
    (caps, count)
}

/// The cap over one opening (its rim clockwise seen from above).
fn cap(rim: &[P3], width: f64) -> Vec<[P3; 3]> {
    let mut poly: Vec<P3> = rim.iter().rev().copied().collect();
    let mut flat = ears(&mut poly);
    // Split until no edge is longer than a sixth of the opening.
    let want = width / 6.0;
    for _ in 0..MAX_SPLITS {
        let longest = flat.iter().flat_map(|t| (0..3).map(move |k| dist_xy(t[k], t[(k + 1) % 3]))).fold(0.0, f64::max);
        if longest <= want {
            break;
        }
        flat = flat
            .iter()
            .flat_map(|t| {
                let m = |a: P3, b: P3| [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])];
                let (ab, bc, ca) = (m(t[0], t[1]), m(t[1], t[2]), m(t[2], t[0]));
                [[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]]
            })
            .collect();
    }
    // Every point off the rim raised to the rim's heights blended by nearness.
    let lift = |p: P3| -> P3 {
        let (mut sw, mut sz) = (0.0, 0.0);
        for q in rim {
            let d2 = (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2);
            if d2 <= 1e-18 {
                return *q;
            }
            let w = 1.0 / d2;
            sw += w;
            sz += w * q[2];
        }
        if sw > 0.0 { [p[0], p[1], sz / sw] } else { p }
    };
    flat.into_iter().map(|t| [lift(t[0]), lift(t[1]), lift(t[2])]).collect()
}

/// `poly` (counter-clockwise seen from above) cut into triangles by clipping ears; what is left
/// when no ear is found (a rim crossing itself seen from above) is fanned from its first corner.
fn ears(poly: &mut Vec<P3>) -> Vec<[P3; 3]> {
    let mut out = Vec::new();
    let turn = |a: P3, b: P3, c: P3| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    while poly.len() > 3 {
        let n = poly.len();
        let mut cut = None;
        for i in 0..n {
            let (a, b, c) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
            if turn(a, b, c) <= 0.0 {
                continue;
            }
            let inside = poly.iter().enumerate().any(|(k, &p)| {
                k != i && k != (i + n - 1) % n && k != (i + 1) % n && turn(a, b, p) >= 0.0 && turn(b, c, p) >= 0.0 && turn(c, a, p) >= 0.0
            });
            if !inside {
                cut = Some(i);
                break;
            }
        }
        match cut {
            Some(i) => {
                let n = poly.len();
                out.push([poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]]);
                poly.remove(i);
            }
            None => {
                for k in 1..poly.len() - 1 {
                    out.push([poly[0], poly[k], poly[k + 1]]);
                }
                return out;
            }
        }
    }
    if poly.len() == 3 {
        out.push([poly[0], poly[1], poly[2]]);
    }
    out
}

fn signed_area(p: &[P3]) -> f64 {
    (0..p.len())
        .map(|k| {
            let (a, b) = (p[k], p[(k + 1) % p.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        * 0.5
}

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: P3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn dist_xy(a: P3, b: P3) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square plate top (0..10) with a square hole (4..6) as triangles facing up.
    fn plate_with_hole(z_of: impl Fn(f64, f64) -> f64) -> Vec<[P3; 3]> {
        let ring = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = [[4.0, 4.0], [6.0, 4.0], [6.0, 6.0], [4.0, 6.0]];
        let p = |q: [f64; 2]| [q[0], q[1], z_of(q[0], q[1])];
        let mut t = Vec::new();
        for k in 0..4 {
            let (a, b) = (ring[k], ring[(k + 1) % 4]);
            let (c, d) = (hole[k], hole[(k + 1) % 4]);
            t.push([p(a), p(b), p(d)]);
            t.push([p(a), p(d), p(c)]);
        }
        t
    }

    #[test]
    fn a_hole_in_a_flat_top_gets_a_flat_cap_over_all_of_it() {
        let caps = openings(&plate_with_hole(|_, _| 3.0), 5.0, 1e-6);
        assert!(!caps.is_empty());
        let area: f64 = caps.iter().map(|t| 0.5 * cross(sub(t[1], t[0]), sub(t[2], t[0]))[2]).sum();
        assert!((area - 4.0).abs() < 1e-9, "cap area {area}");
        assert!(caps.iter().flatten().all(|p| (p[2] - 3.0).abs() < 1e-12));
        assert!(caps.iter().all(|t| cross(sub(t[1], t[0]), sub(t[2], t[0]))[2] > 0.0), "faces up");
    }

    #[test]
    fn a_hole_wider_than_asked_is_left_open() {
        assert!(openings(&plate_with_hole(|_, _| 3.0), 1.5, 1e-6).is_empty());
    }

    #[test]
    fn on_a_sloped_top_the_cap_follows_the_slope_between_the_rims_heights() {
        let caps = openings(&plate_with_hole(|x, _| 0.5 * x), 5.0, 1e-6);
        for p in caps.iter().flatten() {
            assert!(p[2] >= 2.0 - 1e-9 && p[2] <= 3.0 + 1e-9, "{p:?}");
        }
    }
}
