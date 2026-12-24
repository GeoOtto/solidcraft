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
    let band = boundary_band(kernel, regions, distance.abs(), stop)?;
    if band.is_empty() {
        return Ok(regions.to_vec());
    }
    let op = if distance > 0.0 { BoolOp::Union } else { BoolOp::Cut };
    let answered = kernel.region_boolean(regions, &band, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    // The booleans have been wrong without a word: what they answer is an offset, or is refused.
    if is_offset(&answered, regions, distance) {
        return Ok(answered);
    }
    stop.check()?;
    let grown = if distance > 0.0 { crate::dilate::grow_any(regions, distance, stop) } else { None };
    stop.check()?;
    grown.filter(|g| is_offset(g, regions, distance)).ok_or_else(|| ToolpathError::kernel("an outline could not be offset"))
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
    union_all(kernel, pieces, stop)
}

/// The union of `pieces`, merged pairwise so no boolean grows much larger than the others.
pub fn union_all<K: Regions>(kernel: &K, pieces: Vec<Region2>, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    let mut sets: Vec<Vec<Region2>> = pieces.into_iter().map(|r| vec![r]).collect();
    while sets.len() > 1 {
        let mut next = Vec::with_capacity(sets.len().div_ceil(2));
        let mut it = sets.into_iter();
        while let Some(a) = it.next() {
            stop.check()?;
            match it.next() {
                Some(b) => next.push(kernel.region_boolean(&a, &b, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?),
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

    /// An outline of a 3D Adaptive's fine steps round a 24 x 8 in made-up part, a 2 in tool. Its
    /// arcs touch the lines they end on, so it runs straight back at four points; the booleans
    /// grew it with most of it left out and no error (2026-12-23).
    #[test]
    fn an_offset_the_booleans_get_wrong_is_never_given() {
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
        right_at_every_point(&offset_regions(&Solidcore, &r, 25.4).expect("offset"), &r, 25.4);
        let grown = crate::dilate::grow_any(&r, 25.4, Stop::NEVER).expect("grown without booleans");
        right_at_every_point(&grown, &r, 25.4);
        assert!(is_offset(&grown, &r, 25.4));
        assert!(!is_offset(&r, &r, 25.4), "nothing moved");
        assert!(!is_offset(&[], &r, 25.4), "nothing left");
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
