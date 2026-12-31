//! Exact offsets of planar regions, for tool-centre regions.
//!
//! The region a disk of radius `r` sweeps along a boundary segment is a band: for a line, a
//! rectangle with half-disk caps; for an arc of radius `R`, an annular sector between `R - r` and
//! `R + r` (a circular sector when `r >= R`) with full-disk caps at its ends. Each band is a union
//! of regions bounded by lines and arcs, so:
//! - growing `R` by `r` (Minkowski sum with the disk) is `R` united with every band;
//! - shrinking it (erosion: where the disk's centre may go and the disk stay inside `R`) is `R`
//!   minus every band.
//!
//! Both are booleans of regions through the kernel's [`Regions::region_boolean`], which keeps
//! every boundary a piece of an input boundary, never refitted: the offset is exact, lines and
//! arcs in, lines and arcs out.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::dilate::is_offset;
use crate::geom2::{TOL, check_regions};
use crate::{Stop, ToolpathError};

/// Gap (mm) the kernel closes between a loop's segment ends.
pub const BOOLEAN_TOLERANCE: f64 = 1e-6;

/// An outline of more sides than this is grown with looser joints before the booleans are asked: they
/// take seconds on one, and mostly refuse it.
const MANY_SIDES: usize = 100;

/// `regions` offset by `distance`: grown when positive, shrunk when negative, unchanged at 0.
/// Lines and arcs only ([`ToolpathError::FreeForm`] otherwise). A shrink can split a region
/// into several, or leave none.
pub fn offset_regions<K: Regions>(kernel: &K, regions: &[Region2], distance: f64) -> Result<Vec<Region2>, ToolpathError> {
    offset_regions_until(kernel, regions, distance, Stop::NEVER)
}

/// [`offset_regions`], stopping with [`ToolpathError::Cancelled`] once `stop` is set.
pub fn offset_regions_until<K: Regions>(kernel: &K, regions: &[Region2], distance: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    if !distance.is_finite() {
        return Err(ToolpathError::Parameter { name: "offset distance", value: distance });
    }
    check_regions(regions)?;
    if distance.abs() <= TOL || regions.is_empty() {
        return Ok(regions.to_vec());
    }
    let quick = |regions: &[Region2]| {
        if distance > 0.0 { grown_quickly(regions, distance, stop) } else { shrunk_quickly(regions, -distance, grown_quickly, stop) }
    };
    let first = quick(regions);
    stop.check()?;
    if let Some(q) = first {
        return Ok(q);
    }
    // Corners that miss each other by a hair stop the quick way and the booleans alike.
    let closed = crate::weld::welded(regions);
    if let Some(closed) = &closed
        && let Some(q) = quick(closed)
    {
        return Ok(q);
    }
    stop.check()?;
    // Every corner met, and slivers of a few millionths of a millimetre are what stopped the quick
    // way: they are closed over before the booleans are asked, which take half a second on thirty
    // sides.
    if closed.is_none() {
        let over =
            if distance > 0.0 { grown_over_slivers(regions, distance, stop) } else { shrunk_quickly(regions, -distance, grown_over_slivers, stop) };
        stop.check()?;
        if let Some(q) = over {
            return Ok(q);
        }
    }
    // Grown once more with looser joints, then without the sides no longer than a loose corner is
    // wide, which may be that corner's noise.
    let outline = closed.as_deref().unwrap_or(regions);
    let loosely = |regions: &[Region2]| match distance > 0.0 {
        true => grown_loosely(regions, distance, stop),
        false => shrunk_quickly(regions, -distance, grown_loosely, stop),
    };
    let loosened =
        || loosely(outline).or_else(|| crate::weld::without(regions, 0.9 * crate::weld::WIDEST_GAP).and_then(|r| quick(&r).or_else(|| loosely(&r))));
    // One whose corners all met is the booleans' as ever (a pinch is theirs to split), and is
    // loosened only when they refuse it. One that had to be closed they mostly refuse, slowly; one of
    // many sides too, after seconds, and a pocket beside a free-form wall asks at every ring.
    let noisy = closed.is_some();
    let many = outline.iter().flat_map(|r| r.loops()).map(|l| l.segs.len()).sum::<usize>() > MANY_SIDES;
    let early = if noisy || many { loosened() } else { None };
    if early.as_ref().is_some_and(|q| noisy || is_offset(q, outline, distance)) {
        return Ok(early.unwrap_or_default());
    }
    stop.check()?;
    let answered = offset_by_booleans(kernel, outline, distance, stop)
        .and_then(|a| if is_offset(&a, outline, distance) { Ok(a) } else { Err(ToolpathError::kernel("an outline could not be offset")) });
    match answered {
        Err(refused @ ToolpathError::Kernel(_)) if !noisy => {
            stop.check()?;
            let found = if many { early } else { loosened() };
            stop.check()?;
            found.ok_or(refused)
        }
        answered => answered,
    }
}

/// [`offset_regions_until`] by the bands and the kernel's booleans alone: the reference the
/// quick constructions are held to.
pub(crate) fn offset_by_booleans<K: Regions>(kernel: &K, regions: &[Region2], distance: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    if distance.abs() <= TOL || regions.is_empty() {
        return Ok(regions.to_vec());
    }
    let band = boundary_band(kernel, regions, distance.abs(), stop)?;
    if band.is_empty() {
        return Ok(regions.to_vec());
    }
    let op = if distance > 0.0 { BoolOp::Union } else { BoolOp::Cut };
    kernel.region_boolean(regions, &band, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

/// `regions` grown by `d` (> 0) without booleans ([`crate::grow`], then [`crate::dilate`]), or
/// `None` where neither is sure of its answer. One kernel boolean per side made a contour round a
/// part outline of a few dozen sides take about a second; this takes milliseconds.
fn grown_quickly(regions: &[Region2], d: f64, stop: Stop) -> Option<Vec<Region2>> {
    crate::grow::grow_exactly(regions, d).or_else(|| crate::dilate::grow_any(regions, d, stop)).filter(|g| clear_of_itself(g))
}

/// [`grown_quickly`] closed over the slivers that stopped it ([`crate::dilate::grow_over_slivers`]).
fn grown_over_slivers(regions: &[Region2], d: f64, stop: Stop) -> Option<Vec<Region2>> {
    crate::dilate::grow_over_slivers(regions, d, clear_of_itself, stop)
}

/// [`grown_quickly`] where a noisy corner stopped it ([`crate::dilate::grow_loosely`]).
fn grown_loosely(regions: &[Region2], d: f64, stop: Stop) -> Option<Vec<Region2>> {
    crate::dilate::grow_loosely(regions, d, clear_of_itself, stop)
}

/// How far (mm) what [`grown_about`] gives may lie from the exact boundary.
pub(crate) const ABOUT: f64 = 0.01;

/// `regions` grown by `d` (> 0) to within [`ABOUT`], for a clearance or a look at what is left: the
/// booleans take a minute on an outline of thousands of sides, and are only asked where nothing else
/// closes.
///
/// # Errors
/// The kernel refused the region operation.
pub(crate) fn grown_about<K: Regions>(kernel: &K, regions: &[Region2], d: f64) -> Result<Vec<Region2>, ToolpathError> {
    match grown_unasked(regions, d) {
        Some(g) => Ok(g),
        None => offset_regions(kernel, regions, d),
    }
}

/// [`grown_about`] without the kernel, or `None` where only it can tell.
pub(crate) fn grown_unasked(regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
    if !(d.is_finite() && d > 0.0) || crate::geom2::check_regions(regions).is_err() {
        return None;
    }
    crate::remaining::grown_quick(regions, d)
        .or_else(|| grown_over_slivers(regions, d, Stop::NEVER))
        .or_else(|| grown_loosely(regions, d, Stop::NEVER))
}

/// Two sides nearer than this (mm), and not neighbours, make a pinch the quick offsets leave to
/// the booleans: inside the zone where the kernel itself decides whether they meet.
const PINCH: f64 = 1e-5;

/// Whether no side of `regions` comes within [`PINCH`] of another side that is not its
/// neighbour. A shrink that pinches to nothing at a point (a keyhole's circle, grown, just
/// touching a wall: Sam's slit contour, 2026-12-10) gives the same area as one loop touching
/// itself or as two loops; the booleans split it in two, and so a touch, or a gap too thin for
/// the kernel to tell from one, is theirs to decide.
fn clear_of_itself(regions: &[Region2]) -> bool {
    let segs: Vec<(usize, usize, usize, &Seg2)> = regions
        .iter()
        .flat_map(|r| r.loops())
        .enumerate()
        .flat_map(|(l, lp)| lp.segs.iter().enumerate().map(move |(i, s)| (l, i, lp.segs.len(), s)))
        .collect();
    let boxes: Vec<_> = segs.iter().map(|(_, _, _, s)| s.bounds()).collect();
    for a in 0..segs.len() {
        for b in a + 1..segs.len() {
            let (ba, bb) = (&boxes[a], &boxes[b]);
            if ba.min.x > bb.max.x + PINCH || bb.min.x > ba.max.x + PINCH || ba.min.y > bb.max.y + PINCH || bb.min.y > ba.max.y + PINCH {
                continue;
            }
            let ((la, ia, n, sa), (lb, ib, _, sb)) = (segs[a], segs[b]);
            if la == lb && (n <= 2 || (ia + 1) % n == ib || (ib + 1) % n == ia) {
                continue;
            }
            if crate::grow::seg_gap(sa, sb) <= PINCH {
                return false;
            }
        }
    }
    true
}

/// `regions` shrunk by `d` (> 0) without booleans, or `None` where that can't be done surely.
/// Shrinking a region is growing what lies outside it: a box round everything with each region
/// as a hole in it, and each of their holes as an island. That is grown by `d` ([`grown_quickly`]);
/// the holes of the grown box are the shrunk regions, and a grown island lying in one is a hole
/// of it. A region inside another's hole is left to the booleans, as is anything the pieces
/// don't say plainly (an island in no piece or in two, a grown island with a hole).
fn shrunk_quickly(regions: &[Region2], d: f64, grown: fn(&[Region2], f64, Stop) -> Option<Vec<Region2>>, stop: Stop) -> Option<Vec<Region2>> {
    use crate::grow::winding;
    let first = |l: &Loop2| l.segs.first().map(|s| s.start());
    for (i, a) in regions.iter().enumerate() {
        for (j, b) in regions.iter().enumerate() {
            if i != j && a.holes.iter().any(|h| first(&b.outer).is_some_and(|p| winding(h, p) != 0)) {
                return None;
            }
        }
    }
    let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
    for s in regions.iter().flat_map(|r| r.outer.segs.iter()) {
        let b = s.bounds();
        lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
        hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
    }
    if !(lo.x.is_finite() && hi.x.is_finite()) {
        return None;
    }
    let m = 2.0 * d + 1.0;
    let (lo, hi) = (Vec2::new(lo.x - m, lo.y - m), Vec2::new(hi.x + m, hi.y + m));
    let frame = Loop2::polygon(&[lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)]);
    let mut outside = vec![Region2 { outer: frame, holes: regions.iter().map(|r| r.outer.reversed()).collect() }];
    outside.extend(regions.iter().flat_map(|r| r.holes.iter()).map(|h| Region2 { outer: h.reversed(), holes: Vec::new() }));
    let grown = grown(&outside, d, stop)?;
    // The grown box is the one region reaching past the box's own corner.
    let mut boxes = grown.iter().enumerate().filter(|(_, r)| winding(&r.outer, lo) != 0);
    let (at, frame) = boxes.next()?;
    if boxes.next().is_some() {
        return None;
    }
    let mut pieces: Vec<Region2> = frame.holes.iter().map(|h| Region2 { outer: h.reversed(), holes: Vec::new() }).collect();
    for (i, island) in grown.iter().enumerate() {
        if i == at {
            continue;
        }
        if !island.holes.is_empty() {
            return None;
        }
        let p = first(&island.outer)?;
        let mut within = pieces.iter_mut().filter(|piece| winding(&piece.outer, p) != 0);
        let piece = within.next()?;
        if within.next().is_some() {
            return None;
        }
        piece.holes.push(island.outer.reversed());
    }
    clear_of_itself(&pieces).then_some(pieces)
}

/// The union of the radius-`r` bands round every boundary segment of `regions`.
pub fn boundary_band<K: Regions>(kernel: &K, regions: &[Region2], r: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    let mut pieces = Vec::new();
    for region in regions {
        for lp in region.loops() {
            for s in &lp.segs {
                pieces.extend(segment_band(s, r)?);
            }
        }
    }
    union_by(pieces, stop, |a, b| kernel.region_boolean(a, b, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel))
}

/// The union of `pieces`, merged pairwise so no boolean grows much larger than the others.
pub fn union_all<K: Regions>(kernel: &K, pieces: Vec<Region2>, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    union_by(pieces, stop, |a, b| crate::remaining::combine(kernel, a, b, BoolOp::Union))
}

/// [`union_all`] with `both` joining two of its sets.
fn union_by(
    pieces: Vec<Region2>,
    stop: Stop,
    both: impl Fn(&[Region2], &[Region2]) -> Result<Vec<Region2>, ToolpathError>,
) -> Result<Vec<Region2>, ToolpathError> {
    let mut sets: Vec<Vec<Region2>> = pieces.into_iter().map(|r| vec![r]).collect();
    while sets.len() > 1 {
        let mut next = Vec::with_capacity(sets.len().div_ceil(2));
        let mut it = sets.into_iter();
        while let Some(a) = it.next() {
            stop.check()?;
            match it.next() {
                Some(b) => next.push(both(&a, &b)?),
                None => next.push(a),
            }
        }
        sets = next;
    }
    Ok(sets.into_iter().next().unwrap_or_default())
}

/// The region a disk of radius `r` sweeps along `seg`, as regions whose union it is.
pub fn segment_band(seg: &Seg2, r: f64) -> Result<Vec<Region2>, ToolpathError> {
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "band radius", value: r });
    }
    let region = |segs: Vec<Seg2>| Region2 { outer: Loop2 { segs }, holes: Vec::new() };
    match *seg {
        Seg2::Line { a, b } => {
            let Some(d) = (b - a).normalized() else {
                return Ok(vec![region(vec![circle(a, r)])]);
            };
            let n = d.perp();
            let ang = (-n).angle();
            Ok(vec![region(vec![
                Seg2::Line { a: a - n * r, b: b - n * r },
                Seg2::Arc { center: b, radius: r, start: ang, sweep: std::f64::consts::PI },
                Seg2::Line { a: b + n * r, b: a + n * r },
                Seg2::Arc { center: a, radius: r, start: ang + std::f64::consts::PI, sweep: std::f64::consts::PI },
            ])])
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let (lo, w) = if sweep >= 0.0 { (start, sweep) } else { (start + sweep, -sweep) };
            let outer_r = radius + r;
            let at = |rad: f64, ang: f64| center + Vec2::from_angle(ang) * rad;
            if w >= std::f64::consts::TAU - 1e-12 {
                // A full circle: an annulus, or a disk when the band reaches the centre.
                let holes = if radius - r > TOL { vec![Loop2 { segs: vec![circle(center, radius - r)] }.reversed()] } else { Vec::new() };
                return Ok(vec![Region2 { outer: Loop2 { segs: vec![circle(center, outer_r)] }, holes }]);
            }
            let caps = [region(vec![circle(at(radius, lo), r)]), region(vec![circle(at(radius, lo + w), r)])];
            let body = if radius - r > TOL {
                let inner_r = radius - r;
                region(vec![
                    Seg2::Arc { center, radius: outer_r, start: lo, sweep: w },
                    Seg2::Line { a: at(outer_r, lo + w), b: at(inner_r, lo + w) },
                    Seg2::Arc { center, radius: inner_r, start: lo + w, sweep: -w },
                    Seg2::Line { a: at(inner_r, lo), b: at(outer_r, lo) },
                ])
            } else {
                // The band covers the centre: a circular sector out to `radius + r`.
                region(vec![
                    Seg2::Line { a: center, b: at(outer_r, lo) },
                    Seg2::Arc { center, radius: outer_r, start: lo, sweep: w },
                    Seg2::Line { a: at(outer_r, lo + w), b: center },
                ])
            };
            let [c0, c1] = caps;
            Ok(vec![body, c0, c1])
        }
        _ => Err(ToolpathError::FreeForm),
    }
}

fn circle(center: Vec2, radius: f64) -> Seg2 {
    Seg2::Arc { center, radius, start: 0.0, sweep: std::f64::consts::TAU }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_kernel::backend::Solidcore;

    fn area(r: &[Region2]) -> f64 {
        r.iter().flat_map(|r| r.loops()).map(|l| l.signed_area()).sum()
    }

    /// `quick` holds no area the booleans' offset lacks, nor the other way.
    fn same_region(k: &Solidcore, quick: &[Region2], slow: &[Region2], what: &str) {
        let scale = area(slow).abs().max(1.0);
        assert!((area(quick) - area(slow)).abs() <= 1e-9 * scale, "{what}: {} vs {}", area(quick), area(slow));
        for (a, b) in [(quick, slow), (slow, quick)] {
            let extra = k.region_boolean(a, b, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
            assert!(area(&extra).abs() <= 1e-9 * scale, "{what}: {} mm2 apart", area(&extra));
        }
    }

    /// A 50.8 x 25.4 bar outline with round corners, a chamfered end and a slit into one side,
    /// and two holes: a part outline of a few dozen lines and arcs.
    fn bar() -> Region2 {
        let v = Vec2::new;
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        let arc = |cx: f64, cy: f64, start: f64| Seg2::Arc { center: v(cx, cy), radius: 3.0, start, sweep: std::f64::consts::FRAC_PI_2 };
        let h = std::f64::consts::FRAC_PI_2;
        let outer = Loop2 {
            segs: vec![
                line(v(3.0, 0.0), v(45.8, 0.0)),
                line(v(45.8, 0.0), v(50.8, 5.0)),
                line(v(50.8, 5.0), v(50.8, 22.4)),
                arc(47.8, 22.4, 0.0),
                line(v(47.8, 25.4), v(26.4, 25.4)),
                line(v(26.4, 25.4), v(26.4, 12.0)),
                line(v(26.4, 12.0), v(24.4, 12.0)),
                line(v(24.4, 12.0), v(24.4, 25.4)),
                line(v(24.4, 25.4), v(3.0, 25.4)),
                arc(3.0, 22.4, h),
                line(v(0.0, 22.4), v(0.0, 3.0)),
                arc(3.0, 3.0, 2.0 * h),
            ],
        };
        let hole = |x: f64, y: f64, r: f64| Loop2::circle(v(x, y), r).reversed();
        Region2 { outer, holes: vec![hole(10.0, 8.0, 3.0), hole(40.0, 12.0, 2.5)] }
    }

    #[test]
    fn a_part_outline_grows_and_shrinks_quickly_as_the_booleans_do() {
        let k = Solidcore;
        let b = [bar()];
        for d in [0.5, 1.5875, 3.175, 6.35] {
            for dist in [d, -d] {
                let quick = if dist > 0.0 { grown_quickly(&b, d, Stop::NEVER) } else { shrunk_quickly(&b, d, grown_quickly, Stop::NEVER) };
                let quick = quick.unwrap_or_else(|| panic!("offset {dist} not made quickly"));
                let slow = offset_by_booleans(&k, &b, dist, Stop::NEVER).expect("booleans");
                same_region(&k, &quick, &slow, &format!("offset {dist}"));
            }
        }
        // Shrunk till the holes meet the walls, then gone.
        let deep = shrunk_quickly(&b, 5.0, grown_quickly, Stop::NEVER).expect("shrunk quickly");
        same_region(&k, &deep, &offset_by_booleans(&k, &b, -5.0, Stop::NEVER).expect("booleans"), "deep");
        let gone = offset_regions(&k, &b, -20.0).expect("gone");
        assert!(area(&gone).abs() < 1e-9, "{}", area(&gone));
    }

    #[test]
    fn a_shrink_that_pinches_to_a_point_is_left_to_the_booleans() {
        // Sam's slit contour (2026-12-10): a 50.8 x 25.4 plate with a keyhole cut in from the
        // bottom (slit 21.59..29.21 up to 7.62, circle r 6.35 at (25.4, 12.7)). Shrunk by 3.175
        // the circle's top meets the shrunk top edge exactly: the booleans give two regions, and
        // the quick shrink, which would give one loop touching itself there, gives way.
        let k = Solidcore;
        let v = Vec2::new;
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        let (c, r) = (v(25.4, 12.7), 6.35);
        let (y0, x0, x1) = (7.62, 21.59, 29.21);
        let a0 = (v(x0, y0) - c).angle();
        let a1 = (v(x1, y0) - c).angle();
        let sweep = (a1 - a0).rem_euclid(std::f64::consts::TAU) - std::f64::consts::TAU;
        let outer = Loop2 {
            segs: vec![
                line(v(0.0, 0.0), v(x0, 0.0)),
                line(v(x0, 0.0), v(x0, y0)),
                Seg2::Arc { center: c, radius: r, start: a0, sweep },
                line(v(x1, y0), v(x1, 0.0)),
                line(v(x1, 0.0), v(50.8, 0.0)),
                line(v(50.8, 0.0), v(50.8, 25.4)),
                line(v(50.8, 25.4), v(0.0, 25.4)),
                line(v(0.0, 25.4), v(0.0, 0.0)),
            ],
        };
        let plate = [Region2 { outer, holes: Vec::new() }];
        assert!(shrunk_quickly(&plate, 3.175, grown_quickly, Stop::NEVER).is_none());
        let shrunk = offset_regions(&k, &plate, -3.175).expect("shrunk");
        let slow = offset_by_booleans(&k, &plate, -3.175, Stop::NEVER).expect("booleans");
        assert_eq!(shrunk.len(), slow.len());
        same_region(&k, &shrunk, &slow, "pinched");
        // A hair less and the neck is real: still the booleans' one region, made quickly.
        let quick = shrunk_quickly(&plate, 3.1, grown_quickly, Stop::NEVER).expect("a neck shrinks quickly");
        same_region(&k, &quick, &offset_by_booleans(&k, &plate, -3.1, Stop::NEVER).expect("booleans"), "neck");
    }

    #[test]
    fn random_shapes_offset_quickly_as_the_booleans_do() {
        // Seeded unions of disks and boxes, some with a box cut out: wherever a quick offset
        // answers, it is the booleans' region, and it answers for most of them.
        let k = Solidcore;
        let mut seed: u64 = 0x0ff5_e700_2026_1210;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let (mut tried, mut quick_grow, mut quick_shrink) = (0, 0, 0);
        while tried < 60 {
            let mut pieces = Vec::new();
            for _ in 0..(2 + (next() * 4.0) as usize) {
                let (x, y) = (next() * 30.0, next() * 20.0);
                let outer = if next() < 0.5 {
                    Loop2::circle(Vec2::new(x, y), 3.0 + next() * 8.0)
                } else {
                    let (w, h) = (4.0 + next() * 16.0, 4.0 + next() * 10.0);
                    Loop2::polygon(&[Vec2::new(x, y), Vec2::new(x + w, y), Vec2::new(x + w, y + h), Vec2::new(x, y + h)])
                };
                pieces.push(Region2 { outer, holes: Vec::new() });
            }
            let Ok(mut shape) =
                pieces.into_iter().try_fold(
                    Vec::new(),
                    |acc: Vec<Region2>, p| {
                        if acc.is_empty() { Ok(vec![p]) } else { k.region_boolean(&acc, &[p], BoolOp::Union, 1e-6) }
                    },
                )
            else {
                continue;
            };
            if next() < 0.5 {
                let (x, y) = (5.0 + next() * 20.0, 3.0 + next() * 12.0);
                let cut = Region2 { outer: Loop2::circle(Vec2::new(x, y), 1.0 + next() * 2.0), holes: Vec::new() };
                let Ok(c) = k.region_boolean(&shape, &[cut], BoolOp::Cut, 1e-6) else { continue };
                shape = c;
            }
            tried += 1;
            let d = 0.3 + next() * 4.0;
            if let Some(g) = grown_quickly(&shape, d, Stop::NEVER) {
                quick_grow += 1;
                let b = offset_by_booleans(&k, &shape, d, Stop::NEVER).expect("booleans");
                same_region(&k, &g, &b, &format!("shape {tried} grown {d}"));
            }
            if let Some(s) = shrunk_quickly(&shape, d, grown_quickly, Stop::NEVER) {
                quick_shrink += 1;
                let b = offset_by_booleans(&k, &shape, -d, Stop::NEVER).expect("booleans");
                same_region(&k, &s, &b, &format!("shape {tried} shrunk {d}"));
            }
        }
        println!("60 shapes: {quick_grow} grown and {quick_shrink} shrunk quickly");
        assert!(quick_grow >= 45 && quick_shrink >= 45, "{quick_grow} grown, {quick_shrink} shrunk quickly");
    }

    /// A long bar with slight tapers, steps and rounds, each corner's two sides missing each other
    /// by up to about `noise`: what a STEP file from another CAD gives.
    fn loose_bar(seed: u64, noise: f64) -> Region2 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rnd = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut corners = Vec::new();
        for x in [0.0, 90.0, 200.0, 330.0, 455.0, 660.0] {
            corners.push(Vec2::new(x + 40.0 * rnd() * f64::from(u8::from(x > 0.0 && x < 600.0)), 20.0 * rnd()));
        }
        for x in [660.0, 480.0, 300.0, 120.0, 0.0] {
            corners.push(Vec2::new(x, 120.0 - 20.0 * rnd()));
        }
        let turned = Vec2::from_angle(6.0 * rnd());
        let corners: Vec<Vec2> = corners.iter().map(|p| turned * p.x + turned.perp() * p.y).collect();
        let n = corners.len();
        let mut off = move |p: Vec2| Vec2::new(p.x + noise * (rnd() - 0.5), p.y + noise * (rnd() - 0.5));
        // Each corner as where its first side ends, its round if it has one, and where the next side starts.
        let joints: Vec<(Vec2, Option<Seg2>, Vec2)> = (0..n)
            .map(|i| {
                let (before, at, after) = (corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]);
                let (d0, d1) = ((at - before).normalized().expect("a side"), (after - at).normalized().expect("a side"));
                let turn = d0.cross(d1).atan2(d0.dot(d1));
                // A round hardly longer than the corner is loose is no round to anyone.
                if i % 2 == 0 || 12.0 * turn.abs() < 20.0 * noise {
                    return (off(at), None, off(at));
                }
                let radius = 12.0;
                let from = at - d0 * (radius * (turn.abs() / 2.0).tan());
                let center = off(from + d0.perp() * (radius * turn.signum()));
                let arc = Seg2::Arc { center, radius, start: (from - center).angle(), sweep: turn };
                (off(arc.start()), Some(arc), off(arc.end()))
            })
            .collect();
        let segs = (0..n)
            .flat_map(|i| {
                let line = Seg2::Line { a: joints[(i + n - 1) % n].2, b: joints[i].0 };
                std::iter::once(line).chain(joints[i].1)
            })
            .collect();
        Region2 { outer: Loop2 { segs }, holes: Vec::new() }
    }

    /// George's bar, 2026-12-23: a 2 in tool round flat, straight sides whose corners don't quite
    /// meet was "an edge not read exactly in the plane" and no toolpath. The offset is made, stands
    /// the distance off all along, and closes.
    #[test]
    fn an_outline_whose_corners_miss_by_a_hair_is_offset_all_the_same() {
        let d = 25.4;
        for noise in [0.0, 1e-7, 1e-6, 5e-6, 2e-5, 1e-4, 1e-3, 6e-3] {
            for seed in 1..=12 {
                let bar = [loose_bar(seed, noise)];
                for dist in [d, -d] {
                    let got = offset_regions(&Solidcore, &bar, dist).unwrap_or_else(|e| panic!("bar {seed}, corners {noise} loose, {dist}: {e}"));
                    assert_eq!((got.len(), got[0].holes.len()), (1, 0), "bar {seed}, corners {noise} loose, {dist}");
                    let segs = &got[0].outer.segs;
                    for (i, s) in segs.iter().enumerate() {
                        let gap = s.end().dist(segs[(i + 1) % segs.len()].start());
                        assert!(gap <= 1e-6, "bar {seed}, corners {noise} loose, {dist}: open by {gap}");
                        for k in 0..=8 {
                            let p = s.point_at(f64::from(k) / 8.0);
                            let off = bar[0].outer.segs.iter().map(|b| b.distance_to(p)).fold(f64::INFINITY, f64::min);
                            assert!((off - d).abs() <= 2e-3 + 2.0 * noise, "bar {seed}, corners {noise} loose, {dist}: {off} off at {p:?}");
                        }
                    }
                }
            }
        }
    }

    /// Whether `offset` is `regions` offset by `d`, by points over the whole of both: each is in
    /// the offset or not by how far it stands from the outline.
    fn right_at_every_point(offset: &[Region2], regions: &[Region2], d: f64) {
        let holds = |g: &[Region2], p: Vec2| g.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, p)).sum::<i64>() != 0;
        for i in 0..175 {
            for j in 0..50 {
                let p = Vec2::new(-60.0 + 4.0 * (f64::from(i) + 0.37), -60.0 + 4.0 * (f64::from(j) + 0.41));
                let far = regions.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                if (far - d.abs()).abs() < 1e-3 {
                    continue;
                }
                let inside = holds(regions, p);
                let want = if d > 0.0 { inside || far < d } else { inside && far > -d };
                assert_eq!(holds(offset, p), want, "{p:?}, {far} from the outline");
            }
        }
    }

    // Two outlines of a 3D Adaptive's fine steps round a 24 x 8 in made-up part, a 2 in tool. The
    // booleans took about half a second on each and left out most of it without a word.

    /// Its arcs touch the lines they end on, so the outline runs straight back at four points.
    #[test]
    fn an_outline_with_sickle_points_is_grown_quickly_and_right() {
        let v = Vec2::new;
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        let arc = |x: f64, y: f64, radius: f64, start: f64, sweep: f64| Seg2::Arc { center: v(x, y), radius, start, sweep };
        let outer = Loop2 {
            segs: vec![
                arc(76.04881139722237, 38.22885513082949, 76.77970457007034, -2.7896045932551883, 0.7060507984098315),
                line(v(38.3820739807186, -28.67659999999998), v(571.2290479669987, -28.676599999999937)),
                arc(533.3896940224487, 38.459067266550846, 77.06500195462236, -1.0575525255077316, 0.9913631135025873),
                arc(559.5971829896359, 36.72187133313555, 50.8, -0.06618941200514389, 0.06618941200514389),
                line(v(610.3971829896359, 36.72187133313555), v(610.3971829896359, 37.476536731402675)),
                arc(559.5971829896359, 37.476536731402675, 50.8, 0.0, 1.5707963267948832),
                line(v(559.5971829896366, 88.27653673140267), v(559.5971829896359, 37.476536731402675)),
                arc(533.5382202891666, 39.27799606919436, 26.121156038165115, -0.06902031557639178, -0.602301024529981),
                arc(533.6172344777223, 38.50847359087891, 25.58661368867541, -0.6496916274451051, -0.841044786909562),
                line(v(535.6635089303078, 13.003815959022571), v(74.0239038760529, 13.003815959026259)),
                arc(76.34542419728928, 39.21381216856218, 26.31260834478028, -1.6591396326165897, -1.4163805095234827),
                line(v(50.090229816724445, 37.476536731402675), v(50.09022981672442, 88.27653673140267)),
                arc(50.090229816724445, 37.476536731402675, 50.8, 1.5707963267948972, 1.0654358165107203),
                arc(-0.7097701832755519, 37.476536731403606, 25.4, 1.3181160716528002, -1.3181160716528002),
                line(v(24.690229816724447, 37.476536731403606), v(24.690229816724433, 36.721871333136015)),
                arc(-0.7097701832755661, 36.72187133313649, 25.4, -1.8742662714931778e-14, -1.3852330002665354),
            ],
        };
        let hole = Loop2 {
            segs: vec![
                arc(533.6172344777223, 38.50847359087891, 50.986613688675405, -0.9605908263912403, 0.30549768067927574),
                arc(533.5382202891666, 39.27799606919436, 51.52115603816512, -0.6660031810370777, 0.5969828654606858),
                arc(559.5971829896359, 37.476536731402675, 25.4, -0.06902031557639154, 0.06902031557637814),
                line(v(584.9971829896359, 37.476536731402334), v(584.9971829896359, 36.72187133313555)),
                arc(559.5971829896359, 36.72187133313555, 25.4, 0.0, -0.06618941200514387),
                arc(533.3896940224487, 38.459067266550846, 51.66500195462236, -0.0661894120051439, -0.8742431357077513),
                line(v(563.843043670507, -3.276599999999952), v(562.8343938270339, -3.276599999999881)),
            ],
        };
        let r = [Region2 { outer, holes: vec![hole] }];
        let quick = grown_quickly(&r, 25.4, Stop::NEVER).expect("grown quickly");
        right_at_every_point(&quick, &r, 25.4);
        right_at_every_point(&offset_regions(&Solidcore, &r, 25.4).expect("offset"), &r, 25.4);
        // What the booleans must not get away with: nothing moved, and a piece left out.
        assert!(is_offset(&quick, &r, 25.4));
        assert!(!is_offset(&r, &r, 25.4));
        let one = Region2 { outer: r[0].outer.clone(), holes: Vec::new() };
        let far = Region2 { outer: Loop2 { segs: vec![circle(v(2000.0, 0.0), 5.0)] }, holes: Vec::new() };
        assert!(!is_offset(&quick, &[one, far], 25.4), "the far circle is left out");
    }

    /// A corner turning in by a thousandth of a radian, whose moved sides run past each other.
    #[test]
    fn an_outline_with_slivers_is_shrunk_without_booleans_and_right() {
        let v = Vec2::new;
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        let arc = |x: f64, y: f64, radius: f64, start: f64, sweep: f64| Seg2::Arc { center: v(x, y), radius, start, sweep };
        let r = [Region2 {
            outer: Loop2 {
                segs: vec![
                    arc(50.090229816724424, 35.64377790703968, 50.8, 3.1415926535897274, 0.05772837056515712),
                    arc(74.90075319594312, 37.07764216374679, 75.65192220045402, -3.083864283024702, 0.591900992205137),
                    arc(76.265151310487, 37.14618516780997, 76.78373274507939, -2.5020011481495845, 0.3903115803326394),
                    line(v(36.72905935617119, -28.676599999999986), v(572.951561242709, -28.676599999999965)),
                    arc(533.288126604276, 37.52772180997914, 77.17642304251031, -1.0310341251127553, 0.9595479560135763),
                    arc(559.5971829896359, 35.64377790703968, 50.8, -0.07148616909917915, 0.07148616909917915),
                    line(v(610.3971829896359, 35.64377790703968), v(610.3971829896359, 36.3984433053068)),
                    arc(559.5971829896359, 36.3984433053068, 50.8, 0.0, 1.5707963267949392),
                    line(v(559.5971829896338, 87.1984433053068), v(559.5971829896359, 36.3984433053068)),
                    arc(533.5382202892164, 38.199902643104515, 26.121156038115853, -0.06902031557675364, -0.602301024530988),
                    arc(533.6800780969518, 37.37426979046738, 25.502630586545056, -0.6494303855861554, -0.8562284547039057),
                    line(v(535.3400809024791, 11.925722532923881), v(74.34733190388165, 11.92572253293038)),
                    arc(76.28374548398595, 38.10312714964124, 26.248927788010835, -1.6446345535264442, -1.4319693731004262),
                    line(v(50.090229816724474, 36.39844330530679), v(50.09022981672441, 87.1984433053068)),
                    arc(50.090229816724474, 36.398443305306806, 50.8, 1.570796326794898, 1.5707963267948297),
                    line(v(-0.7097701832755234, 36.39844330531015), v(-0.7097701832755732, 35.643777907043024)),
                ],
            },
            holes: Vec::new(),
        }];
        let quick = shrunk_quickly(&r, 25.4, grown_over_slivers, Stop::NEVER).expect("shrunk without booleans");
        right_at_every_point(&quick, &r, -25.4);
        right_at_every_point(&offset_regions(&Solidcore, &r, -25.4).expect("offset"), &r, -25.4);
        assert!(is_offset(&quick, &r, -25.4));
    }

    #[test]
    fn an_offset_with_a_piece_lost_is_seen() {
        // Two 2 in squares joined by a .25 in neck: shrunk by .2 in
        // the neck closes and there are two pieces.
        let (i, k) = (25.4, Solidcore);
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| Region2 {
            outer: Loop2::polygon(&[Vec2::new(x0 * i, y0 * i), Vec2::new(x1 * i, y0 * i), Vec2::new(x1 * i, y1 * i), Vec2::new(x0 * i, y1 * i)]),
            holes: Vec::new(),
        };
        let bell = union_all(&k, vec![rect(0.0, 0.0, 2.0, 2.0), rect(1.5, 0.875, 4.5, 1.125), rect(4.0, 0.0, 6.0, 2.0)], Stop::NEVER).expect("union");
        let two = offset_regions(&k, &bell, -0.2 * i).expect("shrunk");
        assert_eq!(two.len(), 2);
        assert!(is_offset(&two, &bell, -0.2 * i));
        for one in &two {
            assert!(!is_offset(std::slice::from_ref(one), &bell, -0.2 * i), "the other piece is lost");
        }
        assert!(!is_offset(&[], &bell, -0.2 * i), "both are lost");
        // Shrunk away to nothing, nothing is right.
        assert!(is_offset(&[], &bell, -1.1 * i));
        // Grown, two squares apart are two pieces; one lost is seen, and so is a hole filled in.
        let apart = [rect(0.0, 0.0, 2.0, 2.0), rect(4.0, 0.0, 6.0, 2.0)];
        let grown = offset_regions(&k, &apart, 0.2 * i).expect("grown");
        assert_eq!(grown.len(), 2);
        assert!(!is_offset(&grown[..1], &apart, 0.2 * i));
        let mut framed = rect(0.0, 0.0, 6.0, 4.0);
        framed.holes.push(rect(2.0, 1.0, 4.0, 3.0).outer.reversed());
        let framed = [framed];
        let round = offset_regions(&k, &framed, -0.2 * i).expect("shrunk");
        assert!(is_offset(&round, &framed, -0.2 * i));
        let filled = [Region2 { outer: round[0].outer.clone(), holes: Vec::new() }];
        assert!(!is_offset(&filled, &framed, -0.2 * i), "the hole is filled in");
        // A hole drawn the other way round is a hole all the same.
        let [mut turned] = framed.clone();
        turned.holes = turned.holes.iter().map(|h| h.reversed()).collect();
        assert!(is_offset(&round, &[turned], -0.2 * i));
        // A hole that runs out over the edge is a notch in it.
        let plate = rect(0.0, 0.0, 6.0, 4.0);
        let disk = Loop2 { segs: vec![circle(Vec2::new(6.0 * i, 2.0 * i), 0.5 * i)] };
        let notched = k
            .region_boolean(std::slice::from_ref(&plate), &[Region2 { outer: disk.clone(), holes: Vec::new() }], BoolOp::Cut, BOOLEAN_TOLERANCE)
            .expect("cut");
        let over = [Region2 { outer: plate.outer, holes: vec![disk.reversed()] }];
        let right = offset_regions(&k, &notched, -0.2 * i).expect("shrunk");
        assert!(is_offset(&right, &notched, -0.2 * i) && is_offset(&right, &over, -0.2 * i));
    }
}
