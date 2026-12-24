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

use std::collections::{BTreeMap, HashMap};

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
    openings_where(tris, max_width, weld, &|_| true)
}

/// One closed opening's mouth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouth {
    /// The middle of its rim, seen from above.
    pub center: [f64; 2],
    /// Its extent along X or Y, the wider.
    pub width: f64,
    /// The rim's lowest point.
    pub low: f64,
    /// The rim is a circle seen from above (every point of it as far from the middle, within
    /// [`ROUND`]).
    pub round: bool,
}

/// Openings no wider than this (mm, 1 in) can be holes still to drill ([`undrilled`]).
pub const WIDEST_HOLE: f64 = 25.4;
/// A round opening no deeper than this share of its width is a shallow pocket, not a hole.
const HOLE_DEPTH: f64 = 0.5;
/// How far a round rim's points may be off one circle, as a share of its width.
const ROUND: f64 = 0.02;

/// Caps over the holes no drill has been in yet (George's part 7312-07, 2026-12-23: finishing went
/// down the walls of holes the stock still filled): round openings up to [`WIDEST_HOLE`], deep
/// enough to be holes, where `filled` says stock still stands above the height given at the
/// hole's middle. That height is half the hole's width under its rim (less in a shallow hole), so
/// a spot drill's mark still counts as filled and a drilled hole doesn't. Only openings wider than `wider` (mm; 0 for all). A hole
/// with any of `named`'s faces in it was picked to be cut, and is never covered. With how many, and
/// the widest one's width (0 for none).
pub fn undrilled(tris: &[[P3; 3]], named: &[[P3; 3]], weld: f64, wider: f64, filled: &dyn Fn([f64; 2], f64) -> bool) -> (Vec<[P3; 3]>, usize, f64) {
    let widest = std::cell::Cell::new(0.0f64);
    let (over, n) = openings_where(tris, WIDEST_HOLE, weld, &|m| {
        if !m.round || m.width <= wider {
            return false;
        }
        let inside = |t: &[P3; 3]| {
            t.iter().all(|p| (p[0] - m.center[0]).hypot(p[1] - m.center[1]) <= (0.5 + ROUND) * m.width) && t.iter().any(|p| p[2] < m.low - weld)
        };
        if named.iter().any(inside) {
            return false;
        }
        // The hole's floor at its middle; none, and it goes through.
        let floor = tris.iter().filter_map(|t| height_at(t, m.center)).filter(|z| *z < m.low - weld).fold(f64::NEG_INFINITY, f64::max);
        let depth = m.low - floor;
        let hole = depth >= HOLE_DEPTH * m.width && filled(m.center, m.low - 0.5 * depth.min(m.width));
        if hole {
            widest.set(widest.get().max(m.width));
        }
        hole
    });
    (over, n, widest.get())
}

/// The height of `t` at `at`, seen from above; `None` beside it, or where it stands upright.
fn height_at(t: &[P3; 3], at: [f64; 2]) -> Option<f64> {
    let turn = |a: P3, b: P3| (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0]);
    let (a, b, c) = (turn(t[1], t[2]), turn(t[2], t[0]), turn(t[0], t[1]));
    let area = a + b + c;
    if !(area.abs() > 1e-12) || [a, b, c].iter().any(|w| w / area < -1e-9) {
        return None;
    }
    Some((a * t[0][2] + b * t[1][2] + c * t[2][2]) / area)
}

/// [`openings_counted`], only over the openings whose mouth `keep` says yes to.
pub fn openings_where(tris: &[[P3; 3]], max_width: f64, weld: f64, keep: &dyn Fn(&Mouth) -> bool) -> (Vec<[P3; 3]>, usize) {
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
    // The rim: edges with no partner running the other way. In the order of their corners, never a
    // hash map's own, which is another in every run: a loop starting at another corner is cut into
    // other triangles, and the toolpath over them comes out different (Simone, 2026-12-23).
    let mut next: BTreeMap<usize, usize> = BTreeMap::new();
    let mut rim: Vec<(usize, usize)> = edges.iter().filter(|&(&(a, b), &n)| n == 1 && !edges.contains_key(&(b, a))).map(|(&e, _)| e).collect();
    rim.sort_unstable();
    next.extend(rim);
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
        if width > max_width || !keep(&mouth(&pts, lo, hi, width)) {
            continue;
        }
        caps.extend(cap(&pts, width));
        count += 1;
    }
    (caps, count)
}

/// The mouth of a rim whose extent is `lo` to `hi`.
fn mouth(rim: &[P3], lo: [f64; 2], hi: [f64; 2], width: f64) -> Mouth {
    let center = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
    let far = |p: &P3| (p[0] - center[0]).hypot(p[1] - center[1]);
    let (near, wide) = rim.iter().map(far).fold((f64::INFINITY, 0.0_f64), |(a, b), d| (a.min(d), b.max(d)));
    // A square or a hexagon has every corner as far out too: a circle has more, close together.
    let round = wide - near <= ROUND * width && (0..rim.len()).all(|k| dist_xy(rim[k], rim[(k + 1) % rim.len()]) <= 0.45 * width);
    Mouth { center, width, low: rim.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min), round }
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

    /// The same input gives the same caps to the last bit, in the same order, over several holes
    /// each: every call has its own hash maps, each with another order.
    #[test]
    fn the_same_holes_get_the_same_caps_every_time() {
        let mut top = Vec::new();
        for i in 0..3 {
            let slope = |t: [P3; 3]| t.map(|p| [p[0] + 20.0 * f64::from(i), p[1], 3.0 + 0.1 * p[0] + 0.07 * p[1]]);
            top.extend(drilled(24, None).into_iter().map(slope));
        }
        let first = openings_counted(&top, 5.0, 1e-6);
        assert_eq!(first.1, 3);
        for again in 0..20 {
            assert!(openings_counted(&top, 5.0, 1e-6) == first, "another answer at try {again}");
        }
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

    /// A plate's top at 3 (0..10 square) with a hole of `sides` flats about (5, 5), 2 across, and
    /// its floor at `floor` if it has one.
    fn drilled(sides: usize, floor: Option<f64>) -> Vec<[P3; 3]> {
        let on = |k: usize, r: f64, z: f64| {
            let a = std::f64::consts::TAU * k as f64 / sides as f64;
            [5.0 + r * a.cos(), 5.0 + r * a.sin(), z]
        };
        let mut t = Vec::new();
        for k in 0..sides {
            t.push([on(k, 1.0, 3.0), on(k, 5.0, 3.0), on(k + 1, 5.0, 3.0)]);
            t.push([on(k, 1.0, 3.0), on(k + 1, 5.0, 3.0), on(k + 1, 1.0, 3.0)]);
            if let Some(z) = floor {
                t.push([[5.0, 5.0, z], on(k, 1.0, z), on(k + 1, 1.0, z)]);
            }
        }
        t
    }

    #[test]
    fn only_a_round_deep_opening_the_stock_fills_is_an_undrilled_hole() {
        let count = |t: &[[P3; 3]], stock: f64| undrilled(t, &[], 1e-6, 0.0, &|_, z| stock > z).1;
        // Through, and to a floor 2 down: stock at the top fills it, stock at its floor doesn't, and
        // a spot drill's mark .5 deep is not a hole.
        for floor in [None, Some(1.0)] {
            let t = drilled(24, floor);
            assert_eq!([3.2, 2.5, 1.0, -5.0].map(|stock| count(&t, stock)), [1, 1, 0, 0], "{floor:?}");
        }
        assert_eq!(count(&drilled(24, Some(2.2)), 3.2), 0, "a shallow round pocket");
        assert_eq!(count(&drilled(6, None), 3.2), 0, "a hexagon");
        assert_eq!(count(&drilled(4, None), 3.2), 0, "a square");
        assert_eq!(undrilled(&drilled(24, None), &[], 1e-6, 2.5, &|_, _| true).1, 0, "ridden over already");
        // Its wall picked to be cut; the top round it picked instead changes nothing.
        let t = drilled(24, None);
        let wall = [[[6.0, 5.0, 3.0], [6.0, 5.0, 0.0], [5.0, 6.0, 0.0]]];
        assert_eq!(undrilled(&t, &wall, 1e-6, 0.0, &|_, _| true).1, 0, "picked");
        let (_, n, widest) = undrilled(&t, &t, 1e-6, 0.0, &|_, _| true);
        assert_eq!(n, 1, "the top picked");
        assert!((widest - 2.0).abs() < 1e-9, "{widest}");
    }
}
