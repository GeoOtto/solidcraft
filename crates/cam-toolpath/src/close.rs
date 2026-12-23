//! Exact morphological closing of tool-centre regions, without the kernel where the exact growth
//! of [`crate::grow`] and [`crate::dilate`] can do it.
//!
//! Closing a region by `rho` (growing it by `rho`, then shrinking it by `rho`) fills its sharp
//! inside corners with arcs of radius `rho` and any gap in it narrower than `2 rho`, and leaves
//! the rest of its boundary where it was. Shrinking is growing the complement: the complement is
//! taken inside a frame well clear of the region, so it is a region too.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

use crate::Stop;
use crate::grow::winding;

/// `regions` grown by `d` exactly (without booleans), `None` when neither exact growth is sure.
pub(crate) fn grown(regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
    if regions.is_empty() {
        return Some(Vec::new());
    }
    crate::grow::grow_exactly(regions, d).or_else(|| crate::dilate::grow_any(regions, d, Stop::NEVER))
}

/// `regions` shrunk by `d` exactly: the complement grown by `d`, complemented back. `None` when
/// the growth is unsure or the regions nest (a region inside another's hole).
pub(crate) fn shrunk(regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
    if regions.is_empty() {
        return Some(Vec::new());
    }
    let (lo, hi) = bounds(regions)?;
    let m = 4.0 * d + 1.0;
    let frame = rect(Vec2::new(lo.x - m, lo.y - m), Vec2::new(hi.x + m, hi.y + m));
    let outside = complement(regions, frame)?;
    let grown = grown(&outside, d)?;
    Some(complement_back(&grown))
}

/// `regions` closed by `rho`: grown by `rho`, then shrunk by `rho`.
pub(crate) fn closed(regions: &[Region2], rho: f64) -> Option<Vec<Region2>> {
    if rho <= 0.0 {
        return Some(regions.to_vec());
    }
    shrunk(&grown(regions, rho)?, rho)
}

/// The box round every loop of `regions`.
fn bounds(regions: &[Region2]) -> Option<(Vec2, Vec2)> {
    regions
        .iter()
        .flat_map(|r| r.outer.segs.iter())
        .map(|s| s.bounds())
        .map(|b| (b.min, b.max))
        .reduce(|(lo, hi), (a, b)| (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y))))
}

/// A counter-clockwise rectangle from `lo` to `hi`.
fn rect(lo: Vec2, hi: Vec2) -> Loop2 {
    let (a, b, c, d) = (lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y));
    Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] }
}

/// What of `frame` lies outside `regions` (outer loops counter-clockwise, holes clockwise): the
/// frame with each region cut out of it, and each region's holes as regions of their own. `None`
/// when a region lies in another's hole (that region would sit in a hole's region, which this
/// does not nest).
fn complement(regions: &[Region2], frame: Loop2) -> Option<Vec<Region2>> {
    for (i, a) in regions.iter().enumerate() {
        for (j, b) in regions.iter().enumerate() {
            if i != j && a.holes.iter().any(|h| winding(h, b.outer.segs.first().map(|s| s.start()).unwrap_or_default()) != 0) {
                return None;
            }
        }
    }
    let mut out = vec![Region2 { outer: frame, holes: regions.iter().map(|r| r.outer.reversed()).collect() }];
    out.extend(regions.iter().flat_map(|r| r.holes.iter()).map(|h| Region2 { outer: h.reversed(), holes: Vec::new() }));
    Some(out)
}

/// The regions [`complement`] cut out of its frame, from the frame's region grown or shrunk:
/// the frame region is the one of largest area; each of its holes is a region, and every other
/// region (a former hole, grown) is a hole of the one it lies in.
fn complement_back(outside: &[Region2]) -> Vec<Region2> {
    let Some(fi) = (0..outside.len()).max_by(|&a, &b| outside[a].outer.signed_area().abs().total_cmp(&outside[b].outer.signed_area().abs())) else {
        return Vec::new();
    };
    let mut out: Vec<Region2> = outside[fi].holes.iter().map(|h| Region2 { outer: h.reversed(), holes: Vec::new() }).collect();
    for (k, g) in outside.iter().enumerate() {
        if k == fi {
            continue;
        }
        let Some(p) = g.outer.segs.first().map(|s| s.start()) else { continue };
        if let Some(r) = out.iter_mut().find(|r| winding(&r.outer, p) != 0) {
            r.holes.push(g.outer.reversed());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(rs: &[Region2]) -> f64 {
        rs.iter().map(|r| r.outer.signed_area() + r.holes.iter().map(|h| h.signed_area()).sum::<f64>()).sum()
    }

    #[test]
    fn closing_a_square_s_notch_fills_its_inside_corners_and_narrow_gap() {
        // A 10 x 10 square with a 1 wide notch cut 5 deep into its top side.
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (5.5, 10.0), (5.5, 5.0), (4.5, 5.0), (4.5, 10.0), (0.0, 10.0)];
        let segs = (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                Seg2::Line { a: Vec2::new(a.0, a.1), b: Vec2::new(b.0, b.1) }
            })
            .collect();
        let r = vec![Region2 { outer: Loop2 { segs }, holes: Vec::new() }];
        assert!((area(&r) - 95.0).abs() < 1e-9);
        let c = closed(&r, 1.0).expect("exact closing");
        // Closed by 1: the notch (1 wide, narrower than 2) is filled but for a shallow dent at its
        // mouth, an arc of radius 1 through both mouth corners (the disc can't reach in there).
        let dent = std::f64::consts::PI / 6.0 - 0.5 * (3.0f64).sqrt() / 2.0;
        assert!((area(&c) - (100.0 - dent)).abs() < 1e-6, "{}", area(&c));
        // Closed by 0.25: the notch stays; only its two bottom corners (where the region turns
        // in) get quarter-round fillets, and nothing is lost.
        let c = closed(&r, 0.25).expect("exact closing");
        assert!(area(&c) >= 95.0 - 1e-9 && area(&c) < 95.0 + 0.1, "{}", area(&c));
    }

    #[test]
    fn shrinking_keeps_a_hole_a_hole() {
        let r = vec![Region2 {
            outer: rect(Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0)),
            holes: vec![rect(Vec2::new(4.0, 4.0), Vec2::new(6.0, 6.0)).reversed()],
        }];
        let s = shrunk(&r, 1.0).expect("exact shrink");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].holes.len(), 1);
        // 8 x 8 less the hole grown by 1 (2 x 2 + four sides of 2 x 1 + four quarter discs).
        let want = 64.0 - (4.0 + 8.0 + std::f64::consts::PI);
        assert!((area(&s) - want).abs() < 1e-6, "{} vs {want}", area(&s));
    }
}
