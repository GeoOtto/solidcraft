//! Two regions of lines and arcs intersected without the kernel, where that can be done exactly
//! and checked cheaply: every place their boundaries cross is a clean crossing (the two curves
//! at a clear angle, away from a segment's ends or right at a corner of one of the loops) and
//! everywhere else the boundaries keep apart. Each boundary is then cut at the crossings; the pieces of one inside the other are the
//! new boundary, joined end to end into loops. Anything out of the ordinary (a touch, a graze, a
//! crossing at a corner, curves running together) gives `None` and the caller asks the kernel.
//!
//! 2D adaptive intersects every grown front with the piece it clears; on a big open level the
//! kernel spent half the time on that, for fronts that cross the walls cleanly.

use cad_geom::det::DetMath;
use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

use crate::geom2::seg_meets_seg;
use crate::grow::{seg_gap, winding};

/// Boundaries closer than this (mm) without crossing, or crossings this close to a segment's
/// end or to each other, are left to the kernel.
const GAP: f64 = 1e-5;

/// Two boundaries crossing at an angle whose sine is below this are left to the kernel.
const MIN_SINE: f64 = 1e-3;

/// Ends of two pieces this close (mm) are one joint: a loop's own joints are within `1e-7`.
const JOIN: f64 = 1e-6;

/// A crossing this close (mm) to a segment's end is at that corner of its loop.
const AT_CORNER: f64 = 1e-9;

/// `a ∩ b` for valid regions (outer loops counter-clockwise, holes clockwise, no loop crossing
/// another or itself), or `None` where the boundaries meet in any way but clean crossings.
pub(crate) fn intersect_exactly(a: &[Region2], b: &[Region2]) -> Option<Vec<Region2>> {
    let sa = segments(a)?;
    let sb = segments(b)?;
    let (ba, bb): (Vec<[f64; 4]>, Vec<[f64; 4]>) = (sa.iter().map(seg_box).collect(), sb.iter().map(seg_box).collect());
    // Where each segment is cut, as parameters along it.
    let mut cuts_a: Vec<Vec<(f64, Vec2)>> = vec![Vec::new(); sa.len()];
    let mut cuts_b: Vec<Vec<(f64, Vec2)>> = vec![Vec::new(); sb.len()];
    for (i, (s, x)) in sa.iter().zip(&ba).enumerate() {
        for (j, (t, y)) in sb.iter().zip(&bb).enumerate() {
            if x[0] - y[2] >= GAP || y[0] - x[2] >= GAP || x[1] - y[3] >= GAP || y[1] - x[3] >= GAP {
                continue;
            }
            let hits = seg_meets_seg(s, t);
            if hits.is_empty() {
                if seg_gap(s, t) < GAP {
                    return None;
                }
                continue;
            }
            for p in hits {
                // A crossing at a corner of one boundary (a front's round corner ending on a
                // wall) cuts only the other one, there; one near a corner but not at it, or at a
                // corner of both, is left to the kernel.
                let corner = |seg: &Seg2| [seg.start(), seg.end()].into_iter().min_by(|x, y| x.dist(p).total_cmp(&y.dist(p)));
                let (cs, ct) = (corner(s)?, corner(t)?);
                let (at_s, at_t) = (cs.dist(p) < AT_CORNER, ct.dist(p) < AT_CORNER);
                if (!at_s && cs.dist(p) < GAP) || (!at_t && ct.dist(p) < GAP) || (at_s && at_t) {
                    return None;
                }
                let (u, v) = (tangent(s, p)?, tangent(t, p)?);
                if u.cross(v).abs() < MIN_SINE {
                    return None;
                }
                if at_s {
                    cuts_b[j].push((param(t, cs)?, cs));
                } else if at_t {
                    cuts_a[i].push((param(s, ct)?, ct));
                } else {
                    cuts_a[i].push((param(s, p)?, p));
                    cuts_b[j].push((param(t, p)?, p));
                }
            }
        }
    }
    let mut kept = Vec::new();
    for (segs, cuts, other) in [(&sa, &mut cuts_a, b), (&sb, &mut cuts_b, a)] {
        for (s, c) in segs.iter().zip(cuts.iter_mut()) {
            c.sort_by(|x, y| x.0.total_cmp(&y.0));
            // A corner of the other boundary is found from both its segments: one cut.
            c.dedup_by(|x, y| x.1.dist(y.1) < JOIN);
            if c.windows(2).any(|w| w[0].1.dist(w[1].1) < GAP) || c.iter().any(|x| x.1.dist(s.start()) < GAP || x.1.dist(s.end()) < GAP) {
                return None;
            }
            for piece in split(s, c)? {
                if inside(other, piece.mid()) {
                    kept.push(flat_as_line(piece));
                }
            }
        }
    }
    let loops = join(kept)?;
    regions_of(loops)
}

/// Every segment of every loop of `regions`; `None` for a kind other than a line or an arc.
fn segments(regions: &[Region2]) -> Option<Vec<Seg2>> {
    let mut out = Vec::new();
    for lp in regions.iter().flat_map(|r| r.loops()) {
        for s in &lp.segs {
            match s {
                Seg2::Line { .. } | Seg2::Arc { .. } => out.push(*s),
                _ => return None,
            }
        }
    }
    Some(out)
}

/// Whether `p` lies inside `regions` (inside an outer loop and outside its holes).
fn inside(regions: &[Region2], p: Vec2) -> bool {
    regions.iter().any(|r| winding(&r.outer, p) != 0 && r.holes.iter().all(|h| winding(h, p) == 0))
}

/// A box round `s`: its ends, and for an arc its whole circle.
pub(crate) fn seg_box(s: &Seg2) -> [f64; 4] {
    match *s {
        Seg2::Arc { center, radius, .. } => [center.x - radius, center.y - radius, center.x + radius, center.y + radius],
        _ => {
            let (p, q) = (s.start(), s.end());
            [p.x.min(q.x), p.y.min(q.y), p.x.max(q.x), p.y.max(q.y)]
        }
    }
}

/// The unit direction `s` runs in at its point `p`.
fn tangent(s: &Seg2, p: Vec2) -> Option<Vec2> {
    match *s {
        Seg2::Line { a, b } => (b - a).normalized(),
        Seg2::Arc { center, sweep, .. } => (p - center).normalized().map(|u| u.perp() * sweep.signum()),
        _ => None,
    }
}

/// How far along `s` its point `p` lies, from 0 at its start to 1 at its end.
fn param(s: &Seg2, p: Vec2) -> Option<f64> {
    match *s {
        Seg2::Line { a, b } => {
            let d = b - a;
            let dd = d.dot(d);
            (dd > 0.0).then(|| ((p - a).dot(d) / dd).clamp(0.0, 1.0))
        }
        Seg2::Arc { center, start, sweep, .. } => {
            let turn = (((p - center).angle() - start) * sweep.signum()).rem_euclid(std::f64::consts::TAU);
            (sweep != 0.0).then(|| (turn / sweep.abs()).clamp(0.0, 1.0))
        }
        _ => None,
    }
}

/// `s` cut at the points `cuts` (sorted along it): the pieces between, each ending exactly at its
/// cut point.
fn split(s: &Seg2, cuts: &[(f64, Vec2)]) -> Option<Vec<Seg2>> {
    if cuts.is_empty() {
        return Some(vec![*s]);
    }
    let mut out = Vec::with_capacity(cuts.len() + 1);
    let mut from = (0.0, s.start());
    for &to in cuts.iter().chain(std::iter::once(&(1.0, s.end()))) {
        out.push(piece(s, from, to)?);
        from = to;
    }
    Some(out)
}

/// The piece of `s` from parameter and point `from` to `to`.
fn piece(s: &Seg2, from: (f64, Vec2), to: (f64, Vec2)) -> Option<Seg2> {
    match *s {
        Seg2::Line { .. } => Some(Seg2::Line { a: from.1, b: to.1 }),
        Seg2::Arc { center, radius, start, sweep } => {
            let w = sweep * (to.0 - from.0);
            (w.abs() > 0.0).then_some(Seg2::Arc { center, radius, start: start + sweep * from.0, sweep: w })
        }
        _ => None,
    }
}

/// How far (mm) an arc's control point may lie off its chord for the kernel to read the arc as
/// that line (its zone tolerance).
const READ_AS_LINE: f64 = 1e-5;

/// `s`, or the line between its ends where it is an arc the kernel reads as that line: the
/// middle control point of its quadratic, `r sin²(w/2) / cos(w/2)` off the chord for a sweep `w`,
/// within [`READ_AS_LINE`]. A piece of a front cut a hair from a wall is such an arc; given back
/// as the arc, too short for the next front's exact growth, it sent that growth to the booleans.
fn flat_as_line(s: Seg2) -> Seg2 {
    if let Seg2::Arc { radius, sweep, .. } = s {
        let half = sweep.abs() / 2.0;
        if half < std::f64::consts::FRAC_PI_4 && radius * half.det_sin().det_powi(2) / half.det_cos() <= READ_AS_LINE {
            return Seg2::Line { a: s.start(), b: s.end() };
        }
    }
    s
}

/// The pieces joined end to end into closed loops; `None` where a piece's end meets no start, or
/// more than one.
fn join(pieces: Vec<Seg2>) -> Option<Vec<Loop2>> {
    let n = pieces.len();
    let mut next = vec![usize::MAX; n];
    // Sorted by start x, so each end looks only at starts near it.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| pieces[i].start().x.total_cmp(&pieces[j].start().x));
    let xs: Vec<f64> = order.iter().map(|&i| pieces[i].start().x).collect();
    let mut taken = vec![false; n];
    for (i, p) in pieces.iter().enumerate() {
        let e = p.end();
        let lo = xs.partition_point(|&x| x < e.x - JOIN);
        let mut found = None;
        for &j in order[lo..].iter().take_while(|&&j| pieces[j].start().x <= e.x + JOIN) {
            if pieces[j].start().dist(e) <= JOIN {
                if found.is_some() {
                    return None;
                }
                found = Some(j);
            }
        }
        let j = found?;
        if taken[j] {
            return None;
        }
        taken[j] = true;
        next[i] = j;
    }
    let mut seen = vec![false; n];
    let mut loops = Vec::new();
    for first in 0..n {
        if seen[first] {
            continue;
        }
        let mut segs = Vec::new();
        let mut i = first;
        while !seen[i] {
            seen[i] = true;
            segs.push(pieces[i]);
            i = next[i];
        }
        if i != first {
            return None;
        }
        loops.push(Loop2 { segs });
    }
    Some(loops)
}

/// Closed loops sorted into regions: each counter-clockwise loop an outer, each clockwise one a
/// hole of the smallest outer round it.
fn regions_of(loops: Vec<Loop2>) -> Option<Vec<Region2>> {
    let (outers, holes): (Vec<(f64, Loop2)>, Vec<(f64, Loop2)>) =
        loops.into_iter().map(|lp| (lp.signed_area(), lp)).partition(|(area, _)| *area > 0.0);
    let mut regions: Vec<(f64, Region2)> = outers.into_iter().map(|(area, outer)| (area, Region2 { outer, holes: Vec::new() })).collect();
    for (_, hole) in holes {
        let p = hole.segs.first()?.mid();
        let home = regions.iter_mut().filter(|(_, r)| winding(&r.outer, p) != 0).min_by(|x, y| x.0.total_cmp(&y.0))?;
        home.1.holes.push(hole);
    }
    Some(regions.into_iter().map(|(_, r)| r).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_kernel::backend::Solidcore;
    use solidcraft_kernel_api::BoolOp;
    use solidcraft_kernel_api::regions::Regions;

    fn v(x: f64, y: f64) -> Vec2 {
        Vec2::new(x, y)
    }

    fn area(r: &[Region2]) -> f64 {
        r.iter().flat_map(|g| g.loops()).map(|lp| lp.signed_area()).sum()
    }

    /// A plate with a round and a square island, as the big-level timing part.
    fn plate() -> Vec<Region2> {
        vec![Region2 {
            outer: Loop2::polygon(&[v(0.0, 0.0), v(100.0, 0.0), v(100.0, 80.0), v(0.0, 80.0)]),
            holes: vec![
                // Two half circles, as the kernel gives a round island back: a front's point on
                // their shared chord must count as in the island.
                Loop2 {
                    segs: vec![
                        Seg2::Arc { center: v(30.0, 40.0), radius: 8.0, start: std::f64::consts::PI, sweep: -std::f64::consts::PI },
                        Seg2::Arc { center: v(30.0, 40.0), radius: 8.0, start: 0.0, sweep: -std::f64::consts::PI },
                    ],
                },
                Loop2::polygon(&[v(60.0, 25.0), v(75.0, 25.0), v(75.0, 55.0), v(60.0, 55.0)]).reversed(),
            ],
        }]
    }

    /// How far apart two regions are as point sets: the area in one and not the other, by the
    /// kernel.
    fn apart(a: &[Region2], b: &[Region2]) -> Option<f64> {
        let k = Solidcore;
        let ab = k.region_boolean(a, b, BoolOp::Cut, 1e-6).ok()?;
        let ba = k.region_boolean(b, a, BoolOp::Cut, 1e-6).ok()?;
        Some(area(&ab) + area(&ba))
    }

    #[test]
    fn clean_crossings_give_the_kernels_intersection() {
        let piece = plate();
        let disk = |x: f64, y: f64, r: f64| vec![Region2 { outer: Loop2::circle(v(x, y), r), holes: vec![] }];
        // In the open, over one wall, over a corner, round the round island, over the square one,
        // round both islands, and past the whole plate (its loops all inside the disk).
        for (x, y, r) in
            [(20.0, 20.0, 10.0), (50.0, 5.0, 12.0), (95.0, 75.0, 9.0), (30.0, 40.0, 14.0), (65.0, 40.0, 12.0), (50.0, 40.0, 33.0), (50.0, 40.0, 90.0)]
        {
            let front = disk(x, y, r);
            let ours = intersect_exactly(&front, &piece).unwrap_or_else(|| panic!("disk {x} {y} {r}"));
            let kernel = Solidcore.region_boolean(&front, &piece, BoolOp::Intersect, 1e-6).unwrap();
            assert!((area(&ours) - area(&kernel)).abs() < 1e-6 * area(&kernel).max(1.0), "disk {x} {y} {r}: {} vs {}", area(&ours), area(&kernel));
            assert!(apart(&ours, &kernel).unwrap() < 1e-5, "disk {x} {y} {r}");
            for r in &ours {
                assert!(r.outer.signed_area() > 0.0 && r.holes.iter().all(|h| h.signed_area() < 0.0));
            }
        }
        // A front's corner (a round corner ending) right on a wall: a sector of a circle round a
        // point of the square island's side, touching it there, and the same front moved left so
        // that its arc crosses the side.
        for dx in [0.0, -4.0] {
            let quarter = vec![Region2 {
                outer: Loop2 {
                    segs: vec![
                        Seg2::Arc {
                            center: v(75.0 + dx, 44.0 + 11.0),
                            radius: 11.0,
                            start: -std::f64::consts::FRAC_PI_2,
                            sweep: std::f64::consts::FRAC_PI_2,
                        },
                        Seg2::Line { a: v(86.0 + dx, 55.0), b: v(78.0 + dx, 62.0) },
                        Seg2::Line { a: v(78.0 + dx, 62.0), b: v(75.0 + dx, 44.0) },
                    ],
                },
                holes: vec![],
            }];
            let ours = intersect_exactly(&quarter, &piece).expect("corner on the wall");
            let kernel = Solidcore.region_boolean(&quarter, &piece, BoolOp::Intersect, 1e-6).unwrap();
            assert!(apart(&ours, &kernel).unwrap() < 1e-5, "dx {dx}");
        }
        // A front round the round island whose own hole (not yet cleared) lies inside the island:
        // that hole is not the answer's, the island is.
        let ring = vec![Region2 { outer: Loop2::circle(v(30.0, 40.0), 20.0), holes: vec![Loop2::circle(v(30.0, 40.0), 6.0).reversed()] }];
        let ours = intersect_exactly(&ring, &piece).expect("ring round the island");
        let kernel = Solidcore.region_boolean(&ring, &piece, BoolOp::Intersect, 1e-6).unwrap();
        assert!(apart(&ours, &kernel).unwrap() < 1e-5 && (area(&ours) - area(&kernel)).abs() < 1e-6);
        // A front whose side passes through the plate's corner.
        let square = vec![Region2 { outer: Loop2::polygon(&[v(-5.0, -5.0), v(5.0, 5.0), v(-5.0, 15.0), v(-15.0, 5.0)]), holes: vec![] }];
        let ours = intersect_exactly(&square, &piece).expect("through the plate's corner");
        let kernel = Solidcore.region_boolean(&square, &piece, BoolOp::Intersect, 1e-6).unwrap();
        assert!(apart(&ours, &kernel).unwrap() < 1e-5);
        // Outside the plate, and inside an island: nothing.
        assert!(intersect_exactly(&disk(300.0, 40.0, 5.0), &piece).unwrap().is_empty());
        assert!(intersect_exactly(&disk(30.0, 40.0, 3.0), &piece).unwrap().is_empty());
    }

    #[test]
    fn touches_grazes_and_near_corner_crossings_are_left_to_the_kernel() {
        let piece = plate();
        let disk = |x: f64, y: f64, r: f64| vec![Region2 { outer: Loop2::circle(v(x, y), r), holes: vec![] }];
        // Touching the bottom wall, a hair short of it, and round the round island touching it.
        assert!(intersect_exactly(&disk(50.0, 10.0, 10.0), &piece).is_none());
        assert!(intersect_exactly(&disk(50.0, 10.0, 10.0 - 1e-6), &piece).is_none());
        assert!(intersect_exactly(&disk(30.0, 40.0, 8.0 + 1e-6), &piece).is_none());
        // A front corner a hair off a wall.
        let near = vec![Region2 { outer: Loop2::polygon(&[v(40.0, 1e-6), v(50.0, -5.0), v(50.0, 10.0)]), holes: vec![] }];
        assert!(intersect_exactly(&near, &piece).is_none());
        // A front whose side runs along a wall.
        let along = vec![Region2 { outer: Loop2::polygon(&[v(10.0, 0.0), v(20.0, 0.0), v(20.0, 10.0), v(10.0, 10.0)]), holes: vec![] }];
        assert!(intersect_exactly(&along, &piece).is_none());
    }

    #[test]
    fn random_grown_fronts_give_the_kernels_intersection() {
        // Fronts like adaptive's: star-shaped polygons grown exactly (lines and round corners),
        // with holes now and then, thrown at random over the plate.
        let piece = plate();
        let mut seed: u64 = 0x7121_2026_1209;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let (mut checked, mut crossed) = (0, 0);
        for _ in 0..300 {
            let (cx, cy, size) = (rnd() * 110.0 - 5.0, rnd() * 90.0 - 5.0, 3.0 + rnd() * 30.0);
            let n = 5 + (rnd() * 9.0) as usize;
            let pts: Vec<Vec2> = (0..n)
                .map(|i| {
                    let a = std::f64::consts::TAU * (i as f64 + 0.4 * rnd()) / n as f64;
                    let r = size * (0.4 + 0.6 * rnd());
                    v(cx + r * a.det_cos(), cy + r * a.det_sin())
                })
                .collect();
            let mut star = Region2 { outer: Loop2::polygon(&pts), holes: vec![] };
            if rnd() < 0.3 {
                star.holes.push(Loop2::circle(v(cx, cy), 0.2 * size).reversed());
            }
            let Some(front) = crate::grow::grow_exactly(&[star], 0.5 + rnd() * 3.0) else { continue };
            let Some(ours) = intersect_exactly(&front, &piece) else { continue };
            let Ok(kernel) = Solidcore.region_boolean(&front, &piece, BoolOp::Intersect, 1e-6) else { continue };
            let Some(gap) = apart(&ours, &kernel) else { continue };
            assert!(gap < 1e-5 * area(&front).max(1.0), "front at {cx} {cy} size {size}: {gap}");
            assert!((area(&ours) - area(&kernel)).abs() < 1e-6 * area(&front).max(1.0));
            checked += 1;
            if (area(&ours) - area(&front)).abs() > 1e-6 {
                crossed += 1;
            }
        }
        assert!(checked >= 100 && crossed >= 40, "checked {checked}, crossing a wall {crossed}");
    }
}
