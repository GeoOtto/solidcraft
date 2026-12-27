//! Growing an outline to keep off that holds a crumb: a place where it crosses itself, or a fin or slit
//! next to nothing wide. A section through a free-form face can come with one, and neither the quick
//! offsets nor the kernel's booleans take it.

use cad_values::{Loop2, Region2, Seg2};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::offset::{BOOLEAN_TOLERANCE, offset_regions, segment_band};

/// `region` grown by `by` where the outline crosses itself or holds a fin, slit or hole next to nothing wide,
/// which can't be grown as one. What it goes round is taken apart where it crosses itself, and each piece
/// is grown by itself. A piece, fin or slit next to nothing wide is left off, and each of its sides is grown
/// instead, so all of it is still kept off. `None` where that isn't what stops it.
pub(crate) fn grown_without<K: Regions>(kernel: &K, region: &Region2, by: f64) -> Option<Vec<Vec<Region2>>> {
    let reach = by - CRUMB_SHY;
    if by <= CRUMB {
        return None;
    }
    let mut crumbs: Vec<Seg2> = Vec::new();
    // The pieces of `lp` without their crumbs.
    let mut pieces_of = |lp: &Loop2| -> Option<Vec<Loop2>> {
        let sides: Vec<Seg2> = lp.segs.iter().filter(|s| s.length() > BOOLEAN_TOLERANCE).copied().collect();
        let mut out = Vec::new();
        for mut segs in simple_loops(split_where_crossed(&sides)?) {
            let long: f64 = segs.iter().map(|s| s.length()).sum();
            if is_crumb((Loop2 { segs: segs.clone() }).signed_area(), long, reach) {
                crumbs.append(&mut segs);
                continue;
            }
            while let Some((from, count)) = crumb_in(&segs, reach) {
                segs.rotate_left(from);
                let rest = segs.split_off(count);
                crumbs.append(&mut segs);
                segs = rest;
                if let (Some(a), Some(b)) = (segs.last().map(|s| s.end()), segs.first().map(|s| s.start()))
                    && a.dist(b) > BOOLEAN_TOLERANCE
                {
                    segs.push(Seg2::Line { a, b });
                }
            }
            out.push(Loop2 { segs });
        }
        Some(out)
    };
    let one_way = |l: Loop2| if l.signed_area() < 0.0 { l.reversed() } else { l };
    // Whichever way round it is gone, what a piece of the outline holds is kept off.
    let outers: Vec<Loop2> = pieces_of(&region.outer)?.into_iter().map(one_way).collect();
    let mut holes: Vec<Loop2> = Vec::new();
    for hole in &region.holes {
        let pieces = pieces_of(hole)?;
        let area = |l: &Loop2| l.signed_area();
        let most = pieces.iter().map(area).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
        // A piece gone round the other way than most of the hole may be metal, and is taken for it.
        holes.extend(pieces.into_iter().filter(|l| area(l) * most > 0.0));
    }
    let mut out = Vec::new();
    for outer in outers {
        let inside = |h: &&Loop2| h.segs.iter().all(|s| crate::grow::winding(&outer, s.mid()) != 0);
        let piece = Region2 { holes: holes.iter().filter(inside).cloned().collect(), outer };
        if piece == *region {
            return None;
        }
        out.push(offset_regions(kernel, &[piece], by).ok()?);
    }
    out.retain(|set| !set.is_empty());
    let mut grown: Vec<Seg2> = Vec::new();
    for side in crumbs {
        // The far side of a fin a hair wide is the near one again.
        if grown.iter().any(|had| [side.start(), side.mid(), side.end()].into_iter().all(|p| had.distance_to(p) <= CRUMB_SHY)) {
            continue;
        }
        grown.push(side);
        // Clear of the rest's own boundary: areas whose edges run on one line the kernel refuses to cut by.
        out.extend(segment_band(&side, reach).ok()?.into_iter().map(|r| vec![r]));
    }
    Some(out)
}

/// Whether a closed run of sides that never crosses itself, `long` in all round `area`, is next to nothing
/// wide, and so small that its sides grown by `reach` cover its middle: the widest circle in it is no
/// larger than the area is.
fn is_crumb(area: f64, long: f64, reach: f64) -> bool {
    let past = (reach - CRUMB).max(0.0);
    area.abs() <= 0.5 * CRUMB * long && area.abs() <= 3.0 * past * past
}

/// `segs`, a closed outline cut in two wherever it crosses itself, as loops that never do: each time it
/// comes back to a corner it has been to, what it went round since is one.
fn simple_loops(segs: Vec<Seg2>) -> Vec<Vec<Seg2>> {
    let (mut out, mut open) = (Vec::new(), Vec::<Seg2>::new());
    for s in segs {
        open.push(s);
        if let Some(from) = open.iter().position(|o| o.start().dist(s.end()) <= 10.0 * BOOLEAN_TOLERANCE) {
            out.push(open.split_off(from));
        }
    }
    if !open.is_empty() {
        out.push(open);
    }
    out
}

/// How wide (mm, .002 in) a fin or slit may be to be a crumb ([`grown_without`]).
const CRUMB: f64 = 0.0508;
/// How much less (mm, .00008 in) a crumb's sides are grown than what they were left off.
const CRUMB_SHY: f64 = 0.002;
/// Most sides an outline is looked through for crumbs with: every pair of them is asked.
const CRUMB_SIDES: usize = 1000;

/// `segs`, a closed outline, with each side cut in two where another crosses it. `None` past
/// [`CRUMB_SIDES`].
fn split_where_crossed(segs: &[Seg2]) -> Option<Vec<Seg2>> {
    if segs.len() > CRUMB_SIDES {
        return None;
    }
    let boxes: Vec<_> = segs.iter().map(|s| s.bounds()).collect();
    let mut out = Vec::with_capacity(segs.len());
    for (i, (s, b)) in segs.iter().zip(&boxes).enumerate() {
        let near = |o: &solidcraft_math::Aabb2| !(o.min.x > b.max.x || b.min.x > o.max.x || o.min.y > b.max.y || b.min.y > o.max.y);
        let crossed = segs.iter().zip(&boxes).enumerate().filter(|(j, (_, o))| *j != i && near(o));
        let mut at: Vec<f64> = crossed.flat_map(|(_, (o, _))| crate::geom2::seg_meets_seg(s, o)).map(|p| s.closest_param(p)).collect();
        let len = s.length();
        at.retain(|t| t * len > BOOLEAN_TOLERANCE && (1.0 - t) * len > BOOLEAN_TOLERANCE);
        at.sort_by(f64::total_cmp);
        at.dedup_by(|b, a| (*b - *a) * len <= BOOLEAN_TOLERANCE);
        let ends = std::iter::once(0.0).chain(at.iter().copied());
        out.extend(ends.zip(at.iter().copied().chain(std::iter::once(1.0))).map(|(a, b)| if (a, b) == (0.0, 1.0) { *s } else { s.part(a, b) }));
    }
    Some(out)
}

/// The longest run of `segs`, a closed outline, that comes back to within [`CRUMB`] of where it began
/// and is a crumb closed that way ([`is_crumb`]): its first side and how many. Never half the outline.
fn crumb_in(segs: &[Seg2], reach: f64) -> Option<(usize, usize)> {
    let n = segs.len();
    let whole: f64 = segs.iter().map(|s| s.length()).sum();
    let mut best: Option<(f64, usize, usize)> = None;
    for from in 0..n {
        let start = segs.get(from)?.start();
        let (mut len, mut area, mut far) = (0.0, 0.0, 0.0_f64);
        for (count, s) in segs.iter().cycle().skip(from).take(n - 1).enumerate() {
            let (a, b) = (s.start() - start, s.end() - start);
            len += s.length();
            if 2.0 * len >= whole {
                break;
            }
            far = far.max(b.len());
            // Between the side and lines to the start: its chord's share, and the bulge of an arc.
            area += 0.5 * a.cross(b);
            if let Seg2::Arc { radius, sweep, .. } = *s {
                area += 0.5 * radius * radius * (sweep - sweep.det_sin());
            }
            // A run that has gone nowhere yet is a short side, not a crumb.
            let back = b.len() <= CRUMB && far > 2.0 * b.len();
            let shut = Seg2::Line { a: start, b: s.end() };
            // Closed across another of its sides it is two loops, whose areas may cancel.
            let across = || {
                let inner = segs.iter().cycle().skip(from + 1).take(count.saturating_sub(1));
                inner.flat_map(|o| crate::geom2::seg_meets_seg(o, &shut)).any(|p| p.dist(start).min(p.dist(s.end())) > BOOLEAN_TOLERANCE)
            };
            if back && is_crumb(area, len, reach) && best.is_none_or(|(l, ..)| len > l) && !across() {
                best = Some((len, from, count + 1));
            }
        }
    }
    best.map(|(_, from, count)| (from, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vec2;
    use crate::fixtures::grown_apart;
    use solidcraft_kernel::backend::Solidcore;

    /// A part's outline with a crumb in its top side, as a section through a free-form face can come:
    /// the tool is kept off all of it, the crumb too, and off no more.
    #[test]
    fn an_outline_with_a_crossing_or_a_fin_in_it_is_kept_off_whole() {
        let v = Vec2::new;
        let crossing = [v(41.0, 30.0), v(41.02, 30.03), v(40.97, 30.021), v(41.013, 30.044), v(40.98, 30.0)];
        let fin = [v(41.0, 30.0), v(41.6, 33.1), v(41.6, 33.14), v(40.99, 30.0)];
        let slit = [v(41.0, 30.0), v(40.2, 24.0), v(40.17, 24.0), v(40.98, 30.0)];
        for (name, crumb) in [("crossing", &crossing[..]), ("fin", &fin[..]), ("slit", &slit[..])] {
            let mut points = vec![v(0.0, 0.0), v(80.0, 0.0), v(80.0, 30.0)];
            points.extend(crumb);
            points.push(v(0.0, 30.0));
            let next = points.iter().cycle().skip(1);
            let segs: Vec<Seg2> = points.iter().zip(next).map(|(a, b)| Seg2::Line { a: *a, b: *b }).collect();
            let part = Region2 { outer: Loop2 { segs: segs.clone() }, holes: Vec::new() };
            for by in [2.37, 4.75, 12.69] {
                let apart = grown_without(&Solidcore, &part, by).unwrap_or_else(|| panic!("{name}, {by}"));
                let (whole, lost) = grown_apart(&Solidcore, vec![vec![part.clone()]], by).unwrap();
                assert!(!lost, "{name}, {by}");
                for (sets, how) in [(&apart, "apart"), (&whole, "as asked")] {
                    let held = |p: Vec2| sets.iter().flatten().any(|r| r.loops().map(|l| crate::grow::winding(l, p)).sum::<i64>() != 0);
                    for i in 0..60 {
                        for j in 0..40 {
                            let p = v(-15.0 + 1.87 * f64::from(i), -15.0 + 1.57 * f64::from(j));
                            let off = segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                            let inside = p.x > 0.0 && p.x < 80.0 && p.y > 0.0 && p.y < 30.0;
                            if (off - by).abs() > 0.05 {
                                assert_eq!(held(p), inside || off < by, "{name}, {how}, {by}: {p:?} is {off} off");
                            }
                        }
                    }
                }
            }
        }
    }

    /// Next to nothing wide over all its length, but with room for the tool at one end: kept off there too.
    #[test]
    fn a_half_of_an_outline_that_the_tool_fits_in_is_no_crumb() {
        let v = Vec2::new;
        let square = [v(6.0, 0.0), v(6.0, 6.0), v(0.0, 6.0), v(0.0, 0.0)];
        // A strip .02 wide out to 1,200 mm with the square on its end, and a long bar crossed by it.
        let mut points = vec![v(0.0, 0.0)];
        points.extend(square[..3].iter().copied());
        points.extend([v(0.0, 0.02), v(-1200.0, 0.02), v(-1200.0, -40.0), v(-1900.0, -40.0), v(-1900.0, 40.0), v(-1200.0, 40.0), v(-1200.0, 0.0)]);
        let next = points.iter().cycle().skip(1);
        let segs: Vec<Seg2> = points.iter().zip(next).map(|(a, b)| Seg2::Line { a: *a, b: *b }).collect();
        let part = Region2 { outer: Loop2 { segs }, holes: Vec::new() };
        // Kept off, or not taken for something this can grow, which is said in red.
        for by in [1.5, 2.37, 4.75] {
            if let Some(sets) = grown_without(&Solidcore, &part, by) {
                for p in [v(3.0, 3.0), v(-1500.0, 0.0), v(-600.0, by - 0.1)] {
                    assert!(sets.iter().flatten().any(|r| r.loops().map(|l| crate::grow::winding(l, p)).sum::<i64>() != 0), "{by}: {p:?}");
                }
            }
        }
    }

    /// A run that comes back beside its start past another of its own sides holds two areas, not a sliver.
    #[test]
    fn a_run_closed_across_its_own_side_is_no_crumb() {
        let v = Vec2::new;
        let run = [v(0.0, 0.02), v(-20.0, 9.0), v(-20.0, -9.0), v(0.0, 0.0), v(20.0, 9.0), v(20.0, -9.0), v(0.0, -0.02)];
        let rest = [v(0.0, -200.0), v(300.0, -200.0), v(300.0, 200.0), v(0.0, 200.0)];
        let points: Vec<Vec2> = run.into_iter().chain(rest).collect();
        let segs: Vec<Seg2> = points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| Seg2::Line { a: *a, b: *b }).collect();
        assert_eq!(crumb_in(&segs, 30.0), None);
    }
}
