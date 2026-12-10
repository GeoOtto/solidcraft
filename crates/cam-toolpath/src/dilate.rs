//! Regions grown outward by a distance without booleans, for any regions of lines and arcs: also
//! where pieces meet as they grow, holes close and a loop's own stretches run into each other,
//! which [`crate::grow`] leaves to the booleans.
//!
//! The boundary of the grown region is made of pieces of two kinds of curve: each side moved the
//! distance to its right (away from the material), and at each corner that turns left a round
//! corner, an arc of that radius about the corner. Every such curve is cut where it meets any
//! other; a cut piece is on the grown region's boundary exactly when its middle is the full
//! distance from the regions (no side is nearer, and it is not inside a region), and those
//! pieces, joined end to start, are the grown region's loops. No piece is ever refitted: lines
//! and arcs in, pieces of the moved lines and arcs out, as the booleans give
//! ([`crate::offset::offset_regions`]), cut at the same crossings.
//!
//! The answer is `None`, and the caller grows by booleans, wherever a piece cannot be placed
//! surely (its middle within a hair of the distance from another side) or the kept pieces do not
//! close into loops that nest as regions: never a doubtful region.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

use crate::geom2::seg_meets_seg;

/// Ends this close (mm) are one joint: well inside what the kernel closes when it reads a loop.
const JOINT: f64 = 1e-6;

/// A cut piece shorter than this (mm) is a crossing found twice, not a piece.
const SHORT: f64 = 1e-7;

/// The kernel refuses arcs turning less than about a hundredth of a degree: a round corner
/// turning less than this is its chord instead (inside the exact growth by under a millionth of
/// the distance, never outside), as in [`crate::grow`].
const MIN_SWEEP: f64 = 1e-3;

/// A piece whose middle is nearer the regions than the distance by more than this (mm) is
/// surely inside the growth.
const SURELY_INSIDE: f64 = 1e-5;

/// Most pieces of boundary taken on: past it the booleans' answer is asked for instead.
const MAX_SIDES: usize = 20_000;

/// `regions` (outer loops counter-clockwise, holes clockwise, none overlapping another) grown by
/// `d` (> 0): every point within `d` of them. `None` where the construction cannot be sure of
/// its answer; the regions' union by booleans is then the way.
pub(crate) fn grow_any(regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
    if !(d.is_finite() && d > 0.0) || regions.is_empty() {
        return None;
    }
    let loops: Vec<&Loop2> = regions.iter().flat_map(|r| r.loops()).collect();
    let sides: Vec<&Seg2> = loops.iter().flat_map(|l| &l.segs).collect();
    if sides.len() > MAX_SIDES || sides.iter().any(|s| !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. })) {
        return None;
    }
    for r in regions {
        if r.outer.signed_area() <= 0.0 || r.holes.iter().any(|h| h.signed_area() >= 0.0) {
            return None;
        }
    }
    // A round corner's chord stands inside the exact growth by d (1 - cos(sweep / 2)).
    let on = 2e-7 * d + 1e-9;
    let mut curves: Vec<Seg2> = Vec::with_capacity(2 * sides.len());
    for lp in &loops {
        curves_of(lp, d, &mut curves)?;
    }
    let boxes: Vec<_> = curves.iter().map(|c| c.bounds()).collect();
    let side_boxes: Vec<_> = sides.iter().map(|s| s.bounds()).collect();

    let mut kept: Vec<Seg2> = Vec::new();
    for (k, c) in curves.iter().enumerate() {
        let len = c.length();
        if !(len.is_finite() && len > SHORT) {
            continue;
        }
        let mut cuts = vec![0.0, 1.0];
        for (j, other) in curves.iter().enumerate() {
            let (a, b) = (&boxes[k], &boxes[j]);
            if j == k || a.min.x > b.max.x + JOINT || b.min.x > a.max.x + JOINT || a.min.y > b.max.y + JOINT || b.min.y > a.max.y + JOINT {
                continue;
            }
            for p in seg_meets_seg(c, other) {
                let t = c.closest_param(p);
                if t.is_finite() && t * len > SHORT && (1.0 - t) * len > SHORT {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        for w in cuts.windows(2) {
            if (w[1] - w[0]) * len <= SHORT {
                continue;
            }
            let piece = if w[0] == 0.0 && w[1] == 1.0 { *c } else { c.part(w[0], w[1]) };
            let m = piece.mid();
            let mut near = f64::INFINITY;
            for (s, b) in sides.iter().zip(&side_boxes) {
                if m.x < b.min.x - d || m.x > b.max.x + d || m.y < b.min.y - d || m.y > b.max.y + d {
                    continue;
                }
                near = near.min(s.distance_to(m));
                if near < d - SURELY_INSIDE {
                    break;
                }
            }
            if near < d - SURELY_INSIDE {
                continue;
            }
            if near < d - on {
                // Neither surely on the boundary nor surely inside the growth.
                return None;
            }
            // The full distance from every side: on the boundary unless it is inside a region.
            let around: i64 = loops.iter().map(|l| crate::grow::winding(l, m)).sum();
            if around == 0 {
                kept.push(piece);
            }
        }
    }
    regions_of(join(kept)?)
}

/// The curves the grown boundary of `lp` is made of: each side moved `d` to its right, and a
/// round corner at each joint that turns left. `None` for a joint that doubles back.
fn curves_of(lp: &Loop2, d: f64, out: &mut Vec<Seg2>) -> Option<()> {
    let n = lp.segs.len();
    for (i, s) in lp.segs.iter().enumerate() {
        match *s {
            Seg2::Line { a, b } => {
                let right = -(b - a).normalized()?.perp() * d;
                out.push(Seg2::Line { a: a + right, b: b + right });
            }
            Seg2::Arc { center, radius, start, sweep } => {
                let moved = radius + sweep.signum() * d;
                // An arc turning right with a radius under the distance closes up: nothing of it
                // is left on the boundary.
                if moved > JOINT {
                    out.push(Seg2::Arc { center, radius: moved, start, sweep });
                }
                if sweep.abs() >= std::f64::consts::TAU - 1e-12 && n == 1 {
                    return Some(());
                }
            }
            _ => return None,
        }
        let next = &lp.segs[(i + 1) % n];
        let (t0, t1) = (s.end_tangent(), next.start_tangent());
        let turn = t0.cross(t1).atan2(t0.dot(t1));
        if !turn.is_finite() || turn.abs() > std::f64::consts::PI - 1e-6 {
            return None;
        }
        if turn <= 1e-12 {
            continue;
        }
        let corner = s.end();
        let from = (-t0.perp()).angle();
        if turn < MIN_SWEEP {
            let (a, b) = (corner + Vec2::from_angle(from) * d, corner + Vec2::from_angle(from + turn) * d);
            if a.dist(b) > SHORT {
                out.push(Seg2::Line { a, b });
            }
        } else {
            out.push(Seg2::Arc { center: corner, radius: d, start: from, sweep: turn });
        }
    }
    Some(())
}

/// The pieces joined end to start into closed loops: each piece's end must be the start of
/// exactly one other (or its own), else `None`.
fn join(pieces: Vec<Seg2>) -> Option<Vec<Loop2>> {
    let cell = 4.0 * JOINT;
    let key = |p: Vec2| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64);
    let mut starts: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
    for (i, s) in pieces.iter().enumerate() {
        starts.entry(key(s.start())).or_default().push(i);
    }
    let mut next = vec![usize::MAX; pieces.len()];
    let mut entered = vec![false; pieces.len()];
    for (i, s) in pieces.iter().enumerate() {
        let end = s.end();
        let (kx, ky) = key(end);
        let mut found = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &j in starts.get(&(kx.saturating_add(dx), ky.saturating_add(dy))).map_or(&[][..], Vec::as_slice) {
                    if pieces[j].start().dist(end) <= JOINT {
                        if found.is_some() {
                            return None;
                        }
                        found = Some(j);
                    }
                }
            }
        }
        let j = found?;
        if entered[j] {
            return None;
        }
        entered[j] = true;
        next[i] = j;
    }
    let mut used = vec![false; pieces.len()];
    let mut loops = Vec::new();
    for first in 0..pieces.len() {
        if used[first] {
            continue;
        }
        let mut segs = Vec::new();
        let mut i = first;
        while !used[i] {
            used[i] = true;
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

/// Loops as regions: each counter-clockwise loop an outer boundary, each clockwise one a hole of
/// the smallest outer loop round it. `None` for a loop with no area or a hole inside no outer.
fn regions_of(loops: Vec<Loop2>) -> Option<Vec<Region2>> {
    let mut outers: Vec<(f64, Region2)> = Vec::new();
    let mut holes: Vec<Loop2> = Vec::new();
    for lp in loops {
        let area = lp.signed_area();
        if !area.is_finite() || area == 0.0 {
            return None;
        }
        if area > 0.0 {
            outers.push((area, Region2 { outer: lp, holes: Vec::new() }));
        } else {
            holes.push(lp);
        }
    }
    if outers.is_empty() {
        return None;
    }
    // Smallest first, so the first outer loop that holds a hole is the nearest round it.
    outers.sort_by(|a, b| a.0.total_cmp(&b.0));
    for h in holes {
        let p = h.segs.first()?.mid();
        let home = outers.iter().position(|(_, r)| crate::grow::winding(&r.outer, p) != 0)?;
        outers[home].1.holes.push(h);
    }
    Some(outers.into_iter().map(|(_, r)| r).collect())
}

#[cfg(test)]
mod tests {
    use solidcraft_kernel::backend::Solidcore;
    use solidcraft_kernel_api::BoolOp;
    use solidcraft_kernel_api::regions::Regions;

    use super::*;
    use crate::offset::{BOOLEAN_TOLERANCE, offset_by_booleans};

    fn area(regions: &[Region2]) -> f64 {
        regions.iter().map(|r| r.outer.signed_area() + r.holes.iter().map(|h| h.signed_area()).sum::<f64>()).sum()
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
        Loop2::polygon(&[Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)])
    }

    /// The same region as the booleans' offset: neither holds area the other lacks.
    fn same_as_booleans(regions: &[Region2], d: f64) -> Vec<Region2> {
        let k = Solidcore;
        let quick = grow_any(regions, d).expect("grown without booleans");
        let slow = offset_by_booleans(&k, regions, d, crate::Stop::NEVER).expect("grown by booleans");
        for (a, b, what) in [(&quick, &slow, "more"), (&slow, &quick, "less")] {
            let extra = k.region_boolean(a, b, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
            assert!(area(&extra) < 1e-6, "{what} than the booleans by {} mm2 at d {d}", area(&extra));
        }
        assert!((area(&quick) - area(&slow)).abs() < 1e-6, "{} against {}", area(&quick), area(&slow));
        quick
    }

    /// A plate with a round hole and a square hole, grown until the holes close; an L; and a
    /// stair-stepped outline like a section of the material left.
    #[test]
    fn grown_is_the_region_the_booleans_give() {
        let plate = Region2 {
            outer: rect(0.0, 0.0, 60.0, 40.0),
            holes: vec![Loop2::circle(Vec2::new(15.0, 20.0), 6.0).reversed(), rect(35.0, 12.0, 47.0, 26.0).reversed()],
        };
        for d in [0.5, 3.0, 5.9, 6.5, 8.0] {
            let g = same_as_booleans(std::slice::from_ref(&plate), d);
            assert_eq!(g.len(), 1);
            assert_eq!(g[0].holes.len(), if d < 6.0 { 2 } else { 0 }, "holes left at d {d}");
        }
        let l = Region2 {
            outer: Loop2::polygon(&[
                Vec2::new(0.0, 0.0),
                Vec2::new(30.0, 0.0),
                Vec2::new(30.0, 8.0),
                Vec2::new(8.0, 8.0),
                Vec2::new(8.0, 25.0),
                Vec2::new(0.0, 25.0),
            ]),
            holes: Vec::new(),
        };
        for d in [1.0, 4.0, 12.0] {
            same_as_booleans(std::slice::from_ref(&l), d);
        }
        let mut pts = Vec::new();
        for i in 0..12 {
            let x = 2.5 * f64::from(i);
            pts.push(Vec2::new(x, 0.9 * f64::from(i % 3)));
            pts.push(Vec2::new(x + 2.5, 0.9 * f64::from(i % 3)));
        }
        pts.push(Vec2::new(30.0, 14.0));
        pts.push(Vec2::new(0.0, 11.0));
        let stairs = Region2 { outer: Loop2::polygon(&pts), holes: Vec::new() };
        for d in [0.3, 1.0, 3.175] {
            same_as_booleans(std::slice::from_ref(&stairs), d);
        }
    }

    /// Pieces that meet as they grow become one region, a ring between them a hole; a U whose
    /// legs close on each other keeps the slot's end as a hole or fills it.
    #[test]
    fn pieces_that_meet_and_loops_that_run_into_themselves_are_joined() {
        let islands: Vec<Region2> = [(0.0, 0.0), (14.0, 0.0), (0.0, 14.0), (14.0, 14.0)]
            .into_iter()
            .map(|(x, y)| Region2 { outer: rect(x, y, x + 8.0, y + 8.0), holes: Vec::new() })
            .collect();
        assert_eq!(same_as_booleans(&islands, 2.0).len(), 4, "still apart");
        let met = same_as_booleans(&islands, 3.5);
        assert_eq!((met.len(), met[0].holes.len()), (1, 1), "joined round the middle");
        assert_eq!(same_as_booleans(&islands, 6.0)[0].holes.len(), 0, "the middle closed");
        let u = Region2 {
            outer: Loop2::polygon(&[
                Vec2::new(0.0, 0.0),
                Vec2::new(30.0, 0.0),
                Vec2::new(30.0, 30.0),
                Vec2::new(20.0, 30.0),
                Vec2::new(20.0, 10.0),
                Vec2::new(10.0, 10.0),
                Vec2::new(10.0, 30.0),
                Vec2::new(0.0, 30.0),
            ]),
            holes: Vec::new(),
        };
        for d in [2.0, 4.9, 5.5, 9.0] {
            same_as_booleans(std::slice::from_ref(&u), d);
        }
        // A rounded slot and a disk beside a plate: arcs moved both ways, one closing up.
        let slot = Region2 {
            outer: Loop2 {
                segs: vec![
                    Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(40.0, 0.0) },
                    Seg2::Line { a: Vec2::new(40.0, 0.0), b: Vec2::new(40.0, 20.0) },
                    Seg2::Line { a: Vec2::new(40.0, 20.0), b: Vec2::new(24.0, 20.0) },
                    Seg2::Line { a: Vec2::new(24.0, 20.0), b: Vec2::new(24.0, 10.0) },
                    Seg2::Arc { center: Vec2::new(20.0, 10.0), radius: 4.0, start: 0.0, sweep: -std::f64::consts::PI },
                    Seg2::Line { a: Vec2::new(16.0, 10.0), b: Vec2::new(16.0, 20.0) },
                    Seg2::Line { a: Vec2::new(16.0, 20.0), b: Vec2::new(0.0, 20.0) },
                    Seg2::Line { a: Vec2::new(0.0, 20.0), b: Vec2::new(0.0, 0.0) },
                ],
            },
            holes: Vec::new(),
        };
        let disk = Region2 { outer: Loop2::circle(Vec2::new(52.0, 10.0), 5.0), holes: Vec::new() };
        for d in [1.0, 3.0, 4.5, 7.0] {
            same_as_booleans(&[slot.clone(), disk.clone()], d);
        }
    }

    /// Ragged outlines like sections of the material left (stair steps, notches, islands in
    /// pockets), grown by tool-sized distances and checked without the kernel, which refuses to
    /// grow some of them whole: a point is in the growth exactly when it is in a region or
    /// within the distance of one.
    #[test]
    fn ragged_regions_hold_exactly_the_points_within_the_distance() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut grown_ones = 0;
        for shape in 0..40 {
            // A ring of stair steps round the middle, with one or two square islands apart.
            let steps = 24 + shape % 17;
            let mut pts = Vec::new();
            for i in 0..steps {
                let ang = std::f64::consts::TAU * f64::from(i) / f64::from(steps);
                let r = 14.0 + 5.0 * rnd();
                let p = Vec2::from_angle(ang) * r;
                // Snapped to a grid, as cells are; a corner repeated is left out.
                let q = Vec2::new((p.x / 0.5).round() * 0.5, (p.y / 0.5).round() * 0.5);
                if pts.last().is_none_or(|l: &Vec2| l.dist(q) > 0.2) {
                    pts.push(q);
                }
            }
            let mut regions = vec![Region2 { outer: Loop2::polygon(&pts), holes: vec![rect(-3.0, -2.0, 2.0 + 3.0 * rnd(), 2.0).reversed()] }];
            if regions[0].outer.signed_area() <= 0.0 {
                continue;
            }
            regions.push(Region2 { outer: rect(24.0, -4.0, 30.0, 4.0 * rnd() + 1.0), holes: Vec::new() });
            if shape % 2 == 0 {
                regions.push(Region2 { outer: Loop2::circle(Vec2::new(-27.0, 3.0), 2.0 + 2.0 * rnd()), holes: Vec::new() });
            }
            if crate::geom2::check_regions(&regions).is_err() {
                continue;
            }
            for d in [0.635, 1.5875, 3.175, 6.35] {
                let Some(got) = grow_any(&regions, d) else { continue };
                grown_ones += 1;
                let sides: Vec<&Seg2> = regions.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).collect();
                for _ in 0..600 {
                    let p = Vec2::new(-40.0 + 80.0 * rnd(), -30.0 + 60.0 * rnd());
                    let near = sides.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                    let inside: i64 = regions.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, p)).sum();
                    if inside == 0 && (near - d).abs() < 1e-6 {
                        continue;
                    }
                    let have: i64 = got.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, p)).sum();
                    assert_eq!(have != 0, inside != 0 || near < d, "shape {shape} d {d} at {p:?}: {near} from the regions");
                }
                // Every loop closed, each piece starting where the one before ends.
                for lp in got.iter().flat_map(|r| r.loops()) {
                    for (i, s) in lp.segs.iter().enumerate() {
                        assert!(s.end().dist(lp.segs[(i + 1) % lp.segs.len()].start()) <= JOINT, "shape {shape} d {d}");
                    }
                }
            }
        }
        assert!(grown_ones >= 100, "only {grown_ones} grown without booleans");
    }

    /// What is not regions of lines and arcs the right way round, or no distance, is left alone.
    #[test]
    fn what_it_cannot_grow_is_none() {
        let sq = Region2 { outer: rect(0.0, 0.0, 10.0, 10.0), holes: Vec::new() };
        assert!(grow_any(std::slice::from_ref(&sq), 0.0).is_none());
        assert!(grow_any(std::slice::from_ref(&sq), f64::NAN).is_none());
        assert!(grow_any(&[], 1.0).is_none());
        let inside_out = Region2 { outer: rect(0.0, 0.0, 10.0, 10.0).reversed(), holes: Vec::new() };
        assert!(grow_any(&[inside_out], 1.0).is_none());
    }
}
