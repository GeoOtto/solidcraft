//! Regions grown outward by a distance without booleans, where that can be done exactly and
//! checked cheaply: each loop's segments moved to their right, a round corner (an arc about the
//! old corner) at each left turn and the two moved segments cut where they cross at each right
//! turn. At a narrow notch, where a right turn's two moved segments do not reach each other (the
//! seam where two fronts met behind an island), the loop is cut across between moved segments a
//! few apart and the ones between are left out, each checked to lie inside the result. Every loop
//! of the result is then checked to cross no other loop and not itself; where it would (two pieces
//! meeting, a hole closing), or anything else is out of the ordinary, the answer is `None` and the
//! caller grows the regions by booleans instead. The result is the same region the booleans give: the points within the
//! distance of the region.

use cad_geom::det::DetMath;
use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

use crate::geom2::seg_meets_seg;

/// Two points this close (mm) are one joint.
const JOINT: f64 = 1e-7;

/// The kernel refuses arcs turning less than about a hundredth of a degree: a round corner
/// turning less than this is its chord instead (a hair inside the exact growth, never outside),
/// and a moved arc cut shorter than this leaves the growth to the booleans.
const MIN_SWEEP: f64 = 1e-3;

/// `regions` grown by `d` (> 0), or `None` where the quick construction does not apply.
pub(crate) fn grow_exactly(regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
    if !(d.is_finite() && d > 0.0) {
        return None;
    }
    // An island inside another region's hole can grow round that hole as it shrinks, and no
    // loops cross, yet the regions then overlap: leave any such nesting to the booleans.
    for (i, a) in regions.iter().enumerate() {
        for (j, b) in regions.iter().enumerate() {
            if i != j
                && let Some(seg) = b.outer.segs.first()
                && a.holes.iter().any(|h| h.contains(seg.start()))
            {
                return None;
            }
        }
    }
    let mut out = Vec::with_capacity(regions.len());
    for region in regions {
        if region.outer.signed_area() <= 0.0 || region.holes.iter().any(|h| h.signed_area() >= 0.0) {
            return None;
        }
        let outer = grow_loop(&region.outer, d)?;
        let mut holes = Vec::with_capacity(region.holes.len());
        for h in &region.holes {
            let g = grow_loop(h, d)?;
            // A hole the growth closes turns round; the booleans handle that.
            if g.signed_area() >= 0.0 {
                return None;
            }
            holes.push(g);
        }
        if outer.signed_area() <= 0.0 {
            return None;
        }
        out.push(Region2 { outer, holes });
    }
    let loops: Vec<&Loop2> = out.iter().flat_map(|r| r.loops()).collect();
    if simple(&loops) {
        return Some(out);
    }
    // Where fronts closing round an island first meet, a grown outer loop crosses itself: its two
    // stretches overlap. Split there, the overlap is dropped and the floor they closed round
    // becomes a hole; then every loop must be simple again.
    let mut untangled = Vec::with_capacity(out.len());
    for region in out {
        let mut parts = untangle(&region.outer)?;
        let outer_at = parts.iter().position(|l| l.signed_area() > 0.0)?;
        let outer = parts.swap_remove(outer_at);
        if parts.iter().any(|l| l.signed_area() >= 0.0) {
            return None;
        }
        let mut holes = region.holes;
        holes.extend(parts);
        untangled.push(Region2 { outer, holes });
    }
    let loops: Vec<&Loop2> = untangled.iter().flat_map(|r| r.loops()).collect();
    simple(&loops).then_some(untangled)
}

/// A grown loop that crosses itself, as simple loops: its segments split where they cross and
/// joined again, at each crossing turning onto the other stretch. Only loops on the boundary of
/// what the loop winds round at least once are kept (the original loop winds once on their left
/// and not at all on their right); an overlap it winds round twice is dropped. `None` where the
/// crossings are not plain (more than two stretches at one point) or the parts don't close.
fn untangle(lp: &Loop2) -> Option<Vec<Loop2>> {
    let segs = &lp.segs;
    let n = segs.len();
    if n < 3 {
        return None;
    }
    let boxes: Vec<_> = segs.iter().map(|s| s.bounds()).collect();
    // Each crossing: its point, and where it lies on each of its two segments.
    let mut cuts: Vec<Vec<(f64, usize)>> = vec![Vec::new(); n];
    let mut points: Vec<Vec2> = Vec::new();
    for a in 0..n {
        for b in a + 1..n {
            let (ba, bb) = (&boxes[a], &boxes[b]);
            if ba.min.x > bb.max.x + JOINT || bb.min.x > ba.max.x + JOINT || ba.min.y > bb.max.y + JOINT || bb.min.y > ba.max.y + JOINT {
                continue;
            }
            let neighbours = b == a + 1 || (a == 0 && b == n - 1);
            for x in seg_meets_seg(&segs[a], &segs[b]) {
                let at_joint = [segs[a].start(), segs[a].end(), segs[b].start(), segs[b].end()].iter().any(|j| j.dist(x) <= 1e-6);
                if at_joint {
                    if neighbours {
                        continue;
                    }
                    // A crossing through a joint is not a plain one.
                    return None;
                }
                if points.iter().any(|p| p.dist(x) <= 1e-6) {
                    return None;
                }
                let k = points.len();
                points.push(x);
                cuts[a].push((segs[a].closest_param(x), k));
                cuts[b].push((segs[b].closest_param(x), k));
            }
        }
    }
    if points.is_empty() {
        return Some(vec![lp.clone()]);
    }
    // The loop's pieces in order; a piece that ends at a crossing names it.
    let mut pieces: Vec<(Seg2, Option<usize>)> = Vec::new();
    for (i, s) in segs.iter().enumerate() {
        let mut c = cuts[i].clone();
        c.sort_by(|p, q| p.0.total_cmp(&q.0));
        let mut t0 = 0.0;
        for (t, k) in c {
            if !(t > t0 + 1e-12 && t < 1.0 - 1e-12) {
                return None;
            }
            pieces.push((s.part(t0, t), Some(k)));
            t0 = t;
        }
        pieces.push((if t0 == 0.0 { *s } else { s.part(t0, 1.0) }, None));
    }
    let m = pieces.len();
    // At each crossing, the two pieces that leave it.
    let mut leaving: Vec<Vec<usize>> = vec![Vec::new(); points.len()];
    for (i, (_, ends_at)) in pieces.iter().enumerate() {
        if let Some(k) = ends_at {
            leaving[*k].push((i + 1) % m);
        }
    }
    if leaving.iter().any(|l| l.len() != 2) {
        return None;
    }
    let mut used = vec![false; m];
    let mut out = Vec::new();
    for first in 0..m {
        if used[first] {
            continue;
        }
        let mut lp_segs = Vec::new();
        let mut i = first;
        loop {
            if used[i] {
                if i != first {
                    return None;
                }
                break;
            }
            used[i] = true;
            lp_segs.push(pieces[i].0);
            i = match pieces[i].1 {
                // Turn onto the other stretch through the crossing.
                Some(k) => leaving[k].iter().copied().find(|&j| j != (i + 1) % m)?,
                None => (i + 1) % m,
            };
        }
        let part = Loop2 { segs: lp_segs };
        // Kept where the original loop winds round nothing just to its right.
        let outside = part.segs.iter().all(|s| {
            let Some(t) = s.derivative(0.5).normalized() else { return false };
            winding(lp, s.mid() + Vec2::new(t.y, -t.x) * 1e-6) == 0
        });
        if outside {
            out.push(part);
        }
    }
    Some(out)
}

/// How many times `lp` (lines and arcs, closed, perhaps crossing itself) winds round `p`
/// counter-clockwise.
pub(crate) fn winding(lp: &Loop2, p: Vec2) -> i64 {
    let tau = std::f64::consts::TAU;
    let mut turn = 0.0;
    for s in &lp.segs {
        let (a, b) = (s.start() - p, s.end() - p);
        let mut along = a.cross(b).det_atan2(a.dot(b));
        // An arc goes round `p` once more than its chord when `p` lies between the two; with `p`
        // on the chord itself (a half circle's centre) the chord's turn is a half turn either
        // way, and the arc's is the half turn its own way.
        if let Seg2::Arc { center, radius, sweep, .. } = *s
            && (p - center).len() < radius
        {
            let chord = s.end() - s.start();
            let side = |q: Vec2| chord.cross(q - s.start());
            if sweep.abs() >= tau - 1e-12 {
                along += sweep.signum() * tau;
            } else if side(p).abs() <= 1e-12 * chord.dot(chord) {
                along = sweep.signum() * std::f64::consts::PI;
            } else if side(p) * side(s.mid()) > 0.0 {
                along += sweep.signum() * tau;
            }
        }
        turn += along;
    }
    (turn / tau).round() as i64
}

/// A segment shorter than this share of the growth distance is a tiny piece [`grow_tidied`]
/// takes out.
const TINY_SHARE: f64 = 0.1;

/// The most [`grow_tidied`] may give up of the growth distance, as a share of it.
const TIDY_MOST: f64 = 0.25;

/// `regions` grown by a little under `d`, for regions [`grow_exactly`] gives up on because of
/// tiny pieces in their loops (a step a few hundredths long where two fronts met, the offset
/// image of a short piece of a fitted outline): at a right turn the two moved segments of such
/// pieces never cross. Each run of pieces shorter than [`TINY_SHARE`] of `d` is taken out and its
/// two neighbours are run on (or cut back) to where they meet, which moves the loop by at most
/// `eps` (the sum, over the loop's runs, of how far a neighbour's end moved, with a margin for an
/// arc's bulge). The tidied regions are then grown by `d - eps`.
///
/// The result `G` holds `regions` and lies within `d` of them (the caller's rule: a front a hair
/// narrower, never wider). Every point of the tidied regions `T` is within `eps` of `regions`
/// and the other way round, so `G = T ⊕ (d - eps)` lies inside `regions ⊕ d`, and `regions`
/// lies inside `T ⊕ eps`, which is inside `G` as `eps <= d / 4`.
///
/// `None` where there is no tiny piece, the neighbours do not meet beside the run, more than
/// [`TIDY_MOST`] of `d` would be given up, a new piece comes within `eps` of a piece it does not
/// join, or the tidied regions do not grow exactly either.
pub(crate) fn grow_tidied(regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
    if !(d.is_finite() && d > 0.0) {
        return None;
    }
    let tiny = TINY_SHARE * d;
    let mut eps = 0.0f64;
    let mut changed = false;
    let mut tidied = Vec::with_capacity(regions.len());
    for region in regions {
        let mut tidy = |lp: &Loop2| -> Option<Loop2> {
            let (t, moved) = tidy_loop(lp, tiny)?;
            changed |= moved > 0.0;
            eps = eps.max(moved);
            Some(t)
        };
        let outer = tidy(&region.outer)?;
        let holes = region.holes.iter().map(&mut tidy).collect::<Option<Vec<_>>>()?;
        tidied.push(Region2 { outer, holes });
    }
    if !changed || eps > TIDY_MOST * d {
        return None;
    }
    // A neighbour run on to where it meets the other can cross, or come up against, another
    // piece of the loops (a narrow channel, an island beside the step): every new piece must keep
    // `eps` clear of every piece it does not join (Verify Vera, #299), or the tidied regions may
    // not be regions at all.
    if !clear_of_the_rest(regions, &tidied, eps) {
        return None;
    }
    grow_exactly(&tidied, d - eps)
}

/// Whether each piece of `tidied` that is not a piece of `regions` (a neighbour run on or cut
/// back by [`tidy_loop`]) stays at least `eps` from every piece of every loop it does not join.
fn clear_of_the_rest(regions: &[Region2], tidied: &[Region2], eps: f64) -> bool {
    let old: Vec<&Seg2> = regions.iter().flat_map(|r| std::iter::once(&r.outer).chain(&r.holes)).flat_map(|l| &l.segs).collect();
    let loops: Vec<&Loop2> = tidied.iter().flat_map(|r| std::iter::once(&r.outer).chain(&r.holes)).collect();
    for (li, lp) in loops.iter().enumerate() {
        let n = lp.segs.len();
        for (i, s) in lp.segs.iter().enumerate() {
            if old.contains(&s) {
                continue;
            }
            for (lj, other) in loops.iter().enumerate() {
                for (j, t) in other.segs.iter().enumerate() {
                    let joined = li == lj && (j == i || j == (i + 1) % n || (j + 1) % n == i);
                    if !joined && seg_gap(s, t) < eps {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// How near two lines or arcs come (0 where they meet): the nearest of either one's ends to the
/// other, or, where it is nearer, a point inside both on the line through a centre (an arc's
/// nearest approach to a line or another arc lies there).
pub(crate) fn seg_gap(a: &Seg2, b: &Seg2) -> f64 {
    if !seg_meets_seg(a, b).is_empty() {
        return 0.0;
    }
    let mut gap = [a.distance_to(b.start()), a.distance_to(b.end()), b.distance_to(a.start()), b.distance_to(a.end())]
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    let on_arc = |s: &Seg2, p: Vec2| match *s {
        Seg2::Arc { center, start, sweep, .. } => crate::geom2::angle_on_arc((p - center).angle(), start, sweep),
        _ => false,
    };
    let near_line = |line: &Seg2, arc: &Seg2| -> Option<f64> {
        let (Seg2::Line { a: p, b: q }, Seg2::Arc { center, radius, .. }) = (*line, *arc) else { return None };
        let dir = q - p;
        let t = (center - p).dot(dir) / dir.dot(dir);
        let foot = p + dir * t;
        let u = (foot - center).normalized()?;
        let on = center + u * radius;
        ((0.0..=1.0).contains(&t) && on_arc(arc, on)).then(|| (foot.dist(center) - radius).abs())
    };
    let near_arcs = || -> Option<f64> {
        let (Seg2::Arc { center: c0, radius: r0, .. }, Seg2::Arc { center: c1, radius: r1, .. }) = (*a, *b) else { return None };
        let u = (c1 - c0).normalized()?;
        let mut best = f64::INFINITY;
        for p in [c0 + u * r0, c0 - u * r0] {
            for q in [c1 + u * r1, c1 - u * r1] {
                if on_arc(a, p) && on_arc(b, q) {
                    best = best.min(p.dist(q));
                }
            }
        }
        Some(best)
    };
    for g in [near_line(a, b), near_line(b, a), near_arcs()].into_iter().flatten() {
        gap = gap.min(g);
    }
    gap
}

/// `lp` with each run of segments shorter than `tiny` taken out, the segments before and after
/// the run ending and starting where their lines or circles meet nearest the run; and how far
/// the loop moved at most (0 with no such run). `None` where the two do not meet within `tiny`
/// of the run, or fewer than two segments would be left.
fn tidy_loop(lp: &Loop2, tiny: f64) -> Option<(Loop2, f64)> {
    let mut segs: Vec<Seg2> = lp.segs.iter().copied().filter(|s| s.length() > JOINT).collect();
    let mut moved = 0.0;
    // Every pass takes out one run; a loop has at most as many as it has segments.
    for _ in 0..lp.segs.len() {
        let n = segs.len();
        let Some(first) = (0..n).find(|&i| segs[i].length() < tiny && segs[(i + n - 1) % n].length() >= tiny) else {
            // No tiny segment, or nothing but tiny segments.
            return (segs.iter().all(|s| s.length() >= tiny)).then_some((Loop2 { segs }, moved));
        };
        let mut len = 1;
        while len < n && segs[(first + len) % n].length() < tiny {
            len += 1;
        }
        if n - len < 2 {
            return None;
        }
        let (before, after) = ((first + n - 1) % n, (first + len) % n);
        let (from, to) = (segs[first].start(), segs[(first + len - 1) % n].end());
        let mid = (from + to) * 0.5;
        let run: f64 = (0..len).map(|k| segs[(first + k) % n].length()).sum();
        let x = curves_meet(&segs[before], &segs[after]).into_iter().min_by(|a, b| a.dist(mid).total_cmp(&b.dist(mid)))?;
        if x.dist(mid) > run + tiny {
            return None;
        }
        let a = ending_at(&segs[before], x)?;
        let b = starting_at(&segs[after], x)?;
        // A line whose end moved by `m` lies within `m` of where it was; an arc run on or cut
        // back along its circle by a chord `m` lies within `m` too (the piece of circle between
        // two points `m` apart is within `m` of both, short of a half turn). The run taken out
        // was within its own length of its ends. Twice the larger, for the bulge and rounding.
        moved += 2.0 * x.dist(from).max(x.dist(to)).max(run);
        let mut next = Vec::with_capacity(n - len);
        for (k, s) in segs.iter().enumerate() {
            let in_run = (k + n - first) % n < len;
            if in_run {
                continue;
            }
            next.push(if k == before {
                a
            } else if k == after {
                b
            } else {
                *s
            });
        }
        segs = next;
    }
    None
}

/// Where the whole lines or circles `a` and `b` lie on meet (none for parallel lines, circles
/// apart, or a kind that is neither).
pub(crate) fn curves_meet(a: &Seg2, b: &Seg2) -> Vec<Vec2> {
    // A line as a point and a unit direction; a circle as its centre and radius.
    let line = |s: &Seg2| match *s {
        Seg2::Line { a, b } => (b - a).normalized().map(|d| (a, d)),
        _ => None,
    };
    let circle = |s: &Seg2| match *s {
        Seg2::Arc { center, radius, .. } => Some((center, radius)),
        _ => None,
    };
    let line_circle = |(p, d): (Vec2, Vec2), (c, r): (Vec2, f64)| -> Vec<Vec2> {
        let along = (c - p).dot(d);
        let foot = p + d * along;
        let h2 = r * r - foot.dist(c).det_powi(2);
        if h2 < 0.0 {
            return Vec::new();
        }
        let h = h2.sqrt();
        vec![foot + d * h, foot - d * h]
    };
    match (line(a), line(b), circle(a), circle(b)) {
        (Some((p, d)), Some((q, e)), _, _) => {
            let den = d.cross(e);
            if den.abs() <= 1e-9 {
                return Vec::new();
            }
            vec![p + d * ((q - p).cross(e) / den)]
        }
        (Some(l), _, _, Some(c)) | (_, Some(l), Some(c), _) => line_circle(l, c),
        (_, _, Some((c0, r0)), Some((c1, r1))) => {
            let between = c1 - c0;
            let dist = between.len();
            if dist <= JOINT || dist > r0 + r1 || dist < (r0 - r1).abs() {
                return Vec::new();
            }
            let along = (dist * dist + r0 * r0 - r1 * r1) / (2.0 * dist);
            let h = (r0 * r0 - along * along).max(0.0).sqrt();
            let u = between * (1.0 / dist);
            let foot = c0 + u * along;
            vec![foot + u.perp() * h, foot - u.perp() * h]
        }
        _ => Vec::new(),
    }
}

/// The angle `a` brought within half a turn of 0.
fn wrapped(a: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let r = a.rem_euclid(tau);
    if r > std::f64::consts::PI { r - tau } else { r }
}

/// `s` ending at `x` (a point of its line or circle near its end) instead of where it ends.
pub(crate) fn ending_at(s: &Seg2, x: Vec2) -> Option<Seg2> {
    match *s {
        Seg2::Line { a, .. } => (x.dist(a) > JOINT).then_some(Seg2::Line { a, b: x }),
        Seg2::Arc { center, radius, start, sweep } => {
            let grown = sweep + wrapped((x - center).angle() - (start + sweep));
            (grown * sweep > 0.0 && grown.abs() < std::f64::consts::TAU && grown.abs() >= MIN_SWEEP).then_some(Seg2::Arc {
                center,
                radius,
                start,
                sweep: grown,
            })
        }
        _ => None,
    }
}

/// `s` starting at `x` (a point of its line or circle near its start) instead of where it starts.
pub(crate) fn starting_at(s: &Seg2, x: Vec2) -> Option<Seg2> {
    match *s {
        Seg2::Line { b, .. } => (x.dist(b) > JOINT).then_some(Seg2::Line { a: x, b }),
        Seg2::Arc { center, radius, start, sweep } => {
            let turn = wrapped((x - center).angle() - start);
            let left = sweep - turn;
            (left * sweep > 0.0 && left.abs() < std::f64::consts::TAU && left.abs() >= MIN_SWEEP).then_some(Seg2::Arc {
                center,
                radius,
                start: start + turn,
                sweep: left,
            })
        }
        _ => None,
    }
}

/// The most moved segments [`grow_loop`] leaves out at one narrow notch. A sharp seam between
/// fronts made of short arcs (a few tenths of a millimetre each) needs a dozen or more on each side
/// before the moved segments cross; every cut is checked by [`notch_cut_holds`] whatever its span.
const MAX_SWALLOWED: usize = 32;

/// One loop's segments moved `d` to their right and joined again.
fn grow_loop(lp: &Loop2, d: f64) -> Option<Loop2> {
    let segs: Vec<Seg2> = lp.segs.iter().copied().filter(|s| s.length() > JOINT).collect();
    let n = segs.len();
    if n == 0 {
        return None;
    }
    let moved: Vec<Seg2> = segs.iter().map(|s| moved_right(s, d)).collect::<Option<_>>()?;
    // Each moved segment's kept part, as parameters on it, and the round corner after it.
    let mut keep = vec![(0.0, 1.0); n];
    let mut corner: Vec<Option<Seg2>> = vec![None; n];
    let mut notches: Vec<usize> = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        let joint = segs[i].end();
        if joint.dist(segs[j].start()) > 1e-6 {
            return None;
        }
        let (t_out, t_in) = (segs[i].end_tangent(), segs[j].start_tangent());
        let (cross, dot) = (t_out.cross(t_in), t_out.dot(t_in));
        let (e, s) = (moved[i].end(), moved[j].start());
        if e.dist(s) <= JOINT {
            // Tangent (or a turn too small to see at this distance): the moved ends meet.
            if dot <= 0.0 {
                return None;
            }
            continue;
        }
        if cross > 0.0 {
            // A left turn: the region's corner sticks out, so the grown region rounds it.
            let start = (e - joint).angle();
            let sweep = cross.det_atan2(dot);
            if !(sweep > 0.0 && sweep < std::f64::consts::PI) {
                return None;
            }
            corner[i] = Some(if sweep < MIN_SWEEP { Seg2::Line { a: e, b: s } } else { Seg2::Arc { center: joint, radius: d, start, sweep } });
        } else {
            // A right turn: the moved segments overlap, cut at their crossing nearest the corner.
            let hits = seg_meets_seg(&moved[i], &moved[j]);
            match hits.into_iter().min_by(|a, b| a.dist(joint).total_cmp(&b.dist(joint))) {
                Some(x) if x.dist(joint) <= 4.0 * d + segs[i].length().max(segs[j].length()) => {
                    keep[i].1 = moved[i].closest_param(x);
                    keep[j].0 = moved[j].closest_param(x);
                }
                // The two moved segments do not reach each other: a narrow notch (see below).
                _ => notches.push(i),
            }
        }
    }
    // A narrow notch, such as the seam where two fronts closing round an island meet: the
    // growth swallows a few short moved segments on each side of the turn, and the grown loop
    // cuts straight across from a moved segment before the turn to one after it. Take the pair
    // nearest the turn (fewest segments swallowed, at most `MAX_SWALLOWED`) whose moved segments
    // cross; the moved segments and round corners between are left out, and each must then lie
    // inside the grown loop (checked below).
    let mut swallowed = vec![false; n];
    let mut joined = vec![false; n];
    for &i in &notches {
        let joint = segs[i].end();
        let mut found = None;
        'span: for span in 1..=MAX_SWALLOWED.min(n.saturating_sub(3)) {
            for back in 0..=span {
                let (a, b) = ((i + n - back) % n, (i + 1 + span - back) % n);
                let reach = 4.0 * d + (0..=span + 1).map(|k| segs[(a + k) % n].length()).sum::<f64>();
                let hits = seg_meets_seg(&moved[a], &moved[b]);
                if let Some(x) = hits.into_iter().filter(|x| x.dist(joint) <= reach).min_by(|p, q| p.dist(joint).total_cmp(&q.dist(joint))) {
                    found = Some((a, b, span, x));
                    break 'span;
                }
            }
        }
        let (a, b, span, x) = found?;
        let (t1, t0) = (moved[a].closest_param(x), moved[b].closest_param(x));
        // Another notch or turn already cut these two further than this one would.
        if swallowed[a] || swallowed[b] || !(t1 > keep[a].0 + 1e-9 && t0 < keep[b].1 - 1e-9) {
            return None;
        }
        keep[a].1 = t1;
        keep[b].0 = t0;
        joined[a] = true;
        for k in 1..=span {
            swallowed[(a + k) % n] = true;
            joined[(a + k) % n] = true;
        }
    }
    let mut out = Vec::with_capacity(2 * n);
    let mut left_out: Vec<Seg2> = Vec::new();
    for i in 0..n {
        if swallowed[i] {
            left_out.push(moved[i]);
            left_out.extend(corner[i]);
            continue;
        }
        let (t0, t1) = keep[i];
        if t1 - t0 <= 1e-9 {
            // The growth swallows this segment: its neighbours' cuts no longer meet here.
            return None;
        }
        let part = if t0 == 0.0 && t1 == 1.0 { moved[i] } else { moved[i].part(t0, t1) };
        if part.length() <= JOINT || matches!(part, Seg2::Arc { sweep, .. } if sweep.abs() < MIN_SWEEP) {
            return None;
        }
        out.push(part);
        if let Some(c) = corner[i] {
            if joined[i] { left_out.push(c) } else { out.push(c) }
        }
    }
    // The kept parts must meet end to start: a crossing found off the corner breaks that.
    for k in 0..out.len() {
        if out[k].end().dist(out[(k + 1) % out.len()].start()) > 1e-6 {
            return None;
        }
    }
    let grown = Loop2 { segs: out };
    let gone: Vec<Seg2> = (0..n).filter(|&k| swallowed[k]).map(|k| segs[k]).collect();
    if !notch_cut_holds(&grown, &left_out, &gone, d) || !all_covered(lp, &left_out, d) {
        return None;
    }
    #[cfg(test)]
    if !gone.is_empty() {
        NOTCH_CUTS.with(|c| c.set(c.get() + 1));
    }
    Some(grown)
}

#[cfg(test)]
thread_local! {
    /// How many notches [`grow_loop`] has cut across on this thread (the tests count them).
    static NOTCH_CUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether a loop grown by `d` and cut across at narrow notches is the grown region's boundary
/// there: every moved segment or round corner left out (`left_out`) lies inside it (its middle
/// inside, and it crosses the loop nowhere but at its ends), so the loop is not too small; and
/// every original segment whose moved image was left out (`gone`) is at least `d` from every
/// piece of the loop, so no point of the loop lies nearer than `d` to the region and the loop is
/// not too big.
fn notch_cut_holds(grown: &Loop2, left_out: &[Seg2], gone: &[Seg2], d: f64) -> bool {
    for s in left_out {
        if !grown.contains(s.mid()) {
            return false;
        }
        for g in &grown.segs {
            if seg_meets_seg(s, g).into_iter().any(|x| x.dist(s.start()) > 1e-6 && x.dist(s.end()) > 1e-6) {
                return false;
            }
        }
    }
    gone.iter().all(|o| grown.segs.iter().all(|g| seg_gap(o, g) >= d - 1e-9))
}

/// Whether no floor is lost behind the pieces left out at a notch: each part of them between the
/// others lies in `lp`, or nearer than `d` to it. A cut across the mouth of a strip bent nearly
/// into a ring leaves out the whole wall round the middle: those pieces lie inside the grown loop
/// too, and the middle, farther than `d` from the strip, was taken for grown over.
fn all_covered(lp: &Loop2, left_out: &[Seg2], d: f64) -> bool {
    let near = |q: Vec2| {
        let at = Seg2::Line { a: q, b: q };
        (lp.is_ccw() && lp.contains(q)) || lp.segs.iter().any(|s| seg_gap(&at, s) < d - COVERED)
    };
    left_out.iter().enumerate().all(|(i, s)| {
        let mut cuts: Vec<f64> = left_out
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != i)
            .flat_map(|(_, o)| seg_meets_seg(s, o))
            .map(|x| s.closest_param(x))
            .chain([0.0, 1.0])
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts.windows(2).all(|w| (w[1] - w[0]) * s.length() <= JOINT || near(s.point_at(0.5 * (w[0] + w[1]))))
    })
}

/// A left out piece nearer the region than the distance by more than this (mm) is grown over.
const COVERED: f64 = 1e-7;

/// `s` moved `d` to its right: a line along its normal, an arc to the radius `d` further from its
/// centre when it turns left (counter-clockwise) and nearer when it turns right.
pub(crate) fn moved_right(s: &Seg2, d: f64) -> Option<Seg2> {
    match *s {
        Seg2::Line { a, b } => {
            let n = -(b - a).normalized()?.perp() * d;
            Some(Seg2::Line { a: a + n, b: b + n })
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let radius = radius + sweep.signum() * d;
            (radius > 1e-6).then_some(Seg2::Arc { center, radius, start, sweep })
        }
        _ => None,
    }
}

/// Whether no loop crosses another or itself: segments meet only at the joints of neighbours.
fn simple(loops: &[&Loop2]) -> bool {
    let segs: Vec<(usize, usize, &Seg2)> =
        loops.iter().enumerate().flat_map(|(l, lp)| lp.segs.iter().enumerate().map(move |(i, s)| (l, i, s))).collect();
    let boxes: Vec<_> = segs.iter().map(|(_, _, s)| s.bounds()).collect();
    for a in 0..segs.len() {
        for b in a + 1..segs.len() {
            let (ba, bb) = (&boxes[a], &boxes[b]);
            if ba.min.x > bb.max.x + JOINT || bb.min.x > ba.max.x + JOINT || ba.min.y > bb.max.y + JOINT || bb.min.y > ba.max.y + JOINT {
                continue;
            }
            let (la, ia, sa) = segs[a];
            let (lb, ib, sb) = segs[b];
            let hits = seg_meets_seg(sa, sb);
            if hits.is_empty() {
                continue;
            }
            let len = loops[la].segs.len();
            // Neighbours in one loop may touch at their shared joint, and nowhere else.
            let shared: Vec<Vec2> = if la != lb {
                Vec::new()
            } else if (ia + 1) % len == ib {
                vec![sa.end()]
            } else if (ib + 1) % len == ia {
                vec![sb.end()]
            } else {
                Vec::new()
            };
            if len == 2 && la == lb {
                // Two segments make a loop together: they share both joints.
                if hits.iter().all(|h| h.dist(sa.start()) <= 1e-6 || h.dist(sa.end()) <= 1e-6) {
                    continue;
                }
                return false;
            }
            if !hits.iter().all(|h| shared.iter().any(|p| h.dist(*p) <= 1e-6)) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(s: f64) -> Region2 {
        Region2 { outer: Loop2::polygon(&[Vec2::new(0.0, 0.0), Vec2::new(s, 0.0), Vec2::new(s, s), Vec2::new(0.0, s)]), holes: Vec::new() }
    }

    fn area(r: &[Region2]) -> f64 {
        r.iter().flat_map(|r| r.loops()).map(|l| l.signed_area()).sum()
    }

    #[test]
    fn a_square_grows_by_its_rounded_offset() {
        let g = grow_exactly(&[square(10.0)], 2.0).expect("a convex loop grows");
        let expect = 100.0 + 4.0 * 10.0 * 2.0 + std::f64::consts::PI * 4.0;
        assert!((area(&g) - expect).abs() < 1e-9, "{} vs {expect}", area(&g));
    }

    #[test]
    fn an_l_grows_with_its_inside_corner_cut() {
        let v = Vec2::new;
        let l = Region2 {
            outer: Loop2::polygon(&[v(0.0, 0.0), v(20.0, 0.0), v(20.0, 10.0), v(10.0, 10.0), v(10.0, 20.0), v(0.0, 20.0)]),
            holes: Vec::new(),
        };
        let g = grow_exactly(std::slice::from_ref(&l), 1.0).expect("an L grows");
        // 300 + perimeter 80 x 1 + five round corners (pi) - the inside corner's square overlap (1).
        let expect = 300.0 + 80.0 + std::f64::consts::PI * 1.25 - 1.0;
        assert!((area(&g) - expect).abs() < 1e-9, "{} vs {expect}", area(&g));
    }

    #[test]
    fn a_hole_shrinks_and_a_closing_hole_is_left_to_the_booleans() {
        let r = Region2 { outer: square(40.0).outer, holes: vec![Loop2::circle(Vec2::new(20.0, 20.0), 5.0).reversed()] };
        let g = grow_exactly(std::slice::from_ref(&r), 2.0).expect("the hole shrinks");
        let expect = (40.0f64 + 4.0).det_powi(2) - (16.0 - 4.0 * std::f64::consts::PI) - std::f64::consts::PI * 9.0;
        assert!((area(&g) - expect).abs() < 1e-9, "{} vs {expect}", area(&g));
        assert!(grow_exactly(std::slice::from_ref(&r), 6.0).is_none());
    }

    #[test]
    fn the_quick_growth_is_the_region_the_booleans_give() {
        // Against the booleans' offset (`offset_regions`): an L and a plate round an island, as
        // they are and once grown (rounded corners, an inside corner cut, a hole shrinking), at
        // the distances a front and its rounding use.
        use solidcraft_kernel::backend::Solidcore;
        use solidcraft_kernel_api::BoolOp;
        use solidcraft_kernel_api::regions::Regions;
        let k = Solidcore;
        let v = Vec2::new;
        let l = Region2 {
            outer: Loop2::polygon(&[v(0.0, 0.0), v(50.0, 0.0), v(50.0, 20.0), v(20.0, 20.0), v(20.0, 50.0), v(0.0, 50.0)]),
            holes: Vec::new(),
        };
        let plate = Region2 { outer: square(40.0).outer, holes: vec![Loop2::circle(v(20.0, 20.0), 8.0).reversed()] };
        let mut quick = 0;
        for base in [vec![l], vec![plate]] {
            let mut shapes = vec![base.clone()];
            shapes.push(crate::offset::offset_regions(&k, &base, 1.5).expect("grown by booleans"));
            let inner = crate::offset::offset_regions(&k, &base, -3.0).expect("shrunk by booleans");
            shapes.push(k.region_boolean(&inner, &[square(30.0)], BoolOp::Intersect, 1e-6).expect("cut"));
            for shape in &shapes {
                for d in [0.3, 1.0, 4.957] {
                    let Some(g) = grow_exactly(shape, d) else { continue };
                    quick += 1;
                    let b = crate::offset::offset_by_booleans(&k, shape, d, crate::Stop::NEVER).expect("grown by booleans");
                    assert!((area(&g) - area(&b)).abs() <= 1e-9 * area(&b), "{} vs {}", area(&g), area(&b));
                    let off = k.region_boolean(&g, &b, BoolOp::Cut, 1e-6).expect("difference");
                    assert!(area(&off) <= 1e-9 * area(&b));
                }
            }
        }
        assert!(quick >= 12, "{quick}");
    }

    /// A front of a plate after its two sides met behind a square island (taken from a run).
    fn seam_front() -> Region2 {
        let v = Vec2::new;
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        let arc = |cx: f64, cy: f64, radius: f64, start: f64, sweep: f64| Seg2::Arc { center: v(cx, cy), radius, start, sweep };
        let segs = vec![
            line(v(6.349999999999994, 6.35), v(56.98614629016006, 6.3499999999998495)),
            arc(13.538904614921508, 13.52238010952741, 44.035279556534356, -0.1636069499464111, 0.10907403425626021),
            arc(47.55953945910633, 11.665294441577002, 9.963996011891233, -0.0545329156901522, 0.04050136323443284),
            arc(48.649471443903394, 11.650000000000002, 8.873956722953984, -0.014031552455718632, 0.014031552455720235),
            line(v(57.52342816685738, 11.650000000000016), v(48.00000000000001, 11.65)),
            arc(48.0, 18.0, 6.35, -1.5707963267948954, -1.5707963267948974),
            line(v(41.65, 18.0), v(41.65, 42.0)),
            arc(48.0, 42.0, 6.35, std::f64::consts::PI, -0.07866966479426474),
            arc(35.720228934182266, 26.106578146365734, 17.43869845008787, 1.2226441822835206, 0.06990570470288628),
            arc(36.00834700773163, 27.115194609353605, 16.38973744332167, 1.292549886986408, 0.08523982430141092),
            arc(36.21086543299473, 28.151415304268077, 15.333912154204157, 1.3777897112878168, 0.0857809973129539),
            arc(36.32455475121041, 29.20763002049732, 14.27159638765658, 1.4635707086007708, 0.08629298923588344),
            arc(36.346918790276725, 30.275855734599574, 13.203136595941125, 1.5498636978366547, 0.08677791892479535),
            arc(36.27623346240853, 31.347810066901573, 12.128854274520513, 1.6366416167614477, 0.087237720598857),
            arc(36.11157834808383, 32.414988595879244, 11.049048125536252, 1.7238793373603065, 0.08767416172608568),
            arc(35.852860661375026, 33.46874532677569, 9.963996011891233, 1.8115534990863917, 0.0880888591277707),
            arc(35.50083126335056, 34.500375567876326, 8.873956722953984, 1.899642358214165, 0.07097906570081551),
            arc(23.179595401055302, 42.3227203284839, 8.873956722953984, 0.039644893889048086, 0.07097906570080889),
            arc(22.096219078371384, 42.202381661071044, 9.963996011891233, 0.1106239595898563, 0.0880888591277829),
            arc(21.03251917434384, 41.98818408055878, 11.049048125536252, 0.1987128187176386, 0.08767416172608655),
            arc(19.996692698531486, 41.68315157181524, 12.128854274520513, 0.2863869804437215, 0.08723772059883639),
            arc(18.99652460313092, 41.29104662787847, 13.203136595941125, 0.3736247010425616, 0.08677791892482568),
            arc(18.03931959488975, 40.81632049766161, 14.27159638765658, 0.4604026199673917, 0.0862929892358609),
            arc(17.13183950912186, 40.264057261704096, 15.333912154204157, 0.5466956092032512, 0.08578099731294198),
            arc(16.280246779650824, 39.63991235525036, 16.38973744332167, 0.6324766065161922, 0.08523982430142756),
            arc(15.490054469103383, 38.95004620441552, 17.43869845008787, 0.7177164308176288, 0.08466714688825641),
            arc(14.766083250659447, 38.201053680244264, 18.48039136376235, 0.8023835777058824, 0.08406041539108475),
            arc(14.112425656040381, 37.39989010679696, 19.514379430628708, 0.8864439930969652, 0.08341682962974738),
            arc(13.532417826161224, 36.553794582830065, 20.54018970470377, 0.9698608227267145, 0.013436399886889064),
            line(v(24.91745860075428, 53.65000000000005), v(6.349999999999994, 53.65)),
            line(v(6.349999999999994, 53.65), v(6.349999999999994, 6.35)),
        ];
        // Snap each joint (the run printed its ends to 1e-15) so the loop closes exactly.
        let mut segs = segs;
        for i in 0..segs.len() {
            let next = segs[(i + 1) % segs.len()].start();
            if let Seg2::Line { b, .. } = &mut segs[i] {
                *b = next;
            }
        }
        Region2 { outer: Loop2 { segs }, holes: Vec::new() }
    }

    #[test]
    fn the_seam_where_fronts_met_behind_an_island_grows_exactly() {
        // A front of a plate after its two sides met behind a square island (taken from a run):
        // the seam is a sharp right turn between short arcs, and grown by about a front's width
        // the moved arcs either side of it do not reach each other. The growth cuts across from
        // a moved arc a few before the turn to one a few after, and is the booleans' region.
        use solidcraft_kernel::backend::Solidcore;
        use solidcraft_kernel_api::BoolOp;
        let k = Solidcore;
        let front = seam_front();
        assert!(front.outer.signed_area() > 0.0);
        for d in [0.6, 1.0, 1.1257, 1.27] {
            let g = grow_exactly(std::slice::from_ref(&front), d).unwrap_or_else(|| panic!("grows across the seam at {d}"));
            let b = crate::offset::offset_by_booleans(&k, std::slice::from_ref(&front), d, crate::Stop::NEVER).expect("grown by booleans");
            assert!((area(&g) - area(&b)).abs() <= 1e-9 * area(&b), "{d}: {} vs {}", area(&g), area(&b));
            for (x, y) in [(&g, &b), (&b, &g)] {
                let off = solidcraft_kernel_api::regions::Regions::region_boolean(&k, x, y, BoolOp::Cut, 1e-6).expect("difference");
                assert!(area(&off) <= 1e-9 * area(&b), "{d}: {}", area(&off));
            }
        }
    }

    #[test]
    fn a_cut_across_the_mouth_of_a_ring_does_not_swallow_its_middle() {
        // A strip .5 wide bent round a square of 20, its ends .01 apart at (10, 0): grown by 1 its
        // ends join, and the floor inside, 19 less 1 each side, stays a hole 17 square.
        let p = [(10.005, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0), (0.0, 0.0), (9.995, 0.0)];
        let q = [(9.995, 0.5), (0.5, 0.5), (0.5, 19.5), (19.5, 19.5), (19.5, 0.5), (10.005, 0.5)];
        let all: Vec<Vec2> = p.iter().chain(&q).map(|&(x, y)| Vec2::new(x, y)).collect();
        let segs: Vec<Seg2> = (0..all.len()).map(|i| Seg2::Line { a: all[i], b: all[(i + 1) % all.len()] }).collect();
        let strip = Loop2 { segs };
        assert!(strip.is_ccw());
        let inner: Vec<Seg2> = strip.segs[6..11].to_vec();
        let moved: Vec<Seg2> = inner.iter().map(|s| moved_right(s, 1.0).expect("a line moves")).collect();
        let Region2 { outer: grown, .. } = &grow_exactly(&[square(20.0)], 1.0).expect("a square grows")[0];
        // Every piece left out lies inside the grown outside and crosses it nowhere, and the walls
        // they came from are farther than 1 from it, yet the middle is not grown over.
        assert!(notch_cut_holds(grown, &moved, &inner, 1.0));
        assert!(!all_covered(&strip, &moved, 1.0));
        // Grown by more than half the middle, it is.
        let moved: Vec<Seg2> = inner.iter().map(|s| moved_right(s, 9.6).expect("a line moves")).collect();
        assert!(all_covered(&strip, &moved, 9.6));
    }

    #[test]
    fn a_notch_cut_that_is_too_small_or_too_big_is_refused() {
        // The seam front's true growth passes the check; the same loop with a left-out piece
        // that sticks out of it (too small), or with a kept piece nearer than `d` to a segment
        // said to be swallowed (too big), does not.
        let front = seam_front();
        let d = 1.1257;
        let g = grow_exactly(std::slice::from_ref(&front), d).expect("grows across the seam");
        let grown = &g[0].outer;
        assert!(notch_cut_holds(grown, &[], &[], d));
        // Too small: a moved piece far outside the loop is said to be left out.
        let outside = Seg2::Line { a: Vec2::new(-10.0, -10.0), b: Vec2::new(-9.0, -10.0) };
        assert!(!notch_cut_holds(grown, &[outside], &[], d));
        // Too big: an original segment of the front's bottom wall, whose moved image is kept, is
        // nearer than `d` to... itself moved, which is exactly `d` away: fine; a segment a hair
        // outside the region by half `d` is not.
        let wall = front.outer.segs[0];
        assert!(notch_cut_holds(grown, &[], &[wall], d));
        let near = match wall {
            Seg2::Line { a, b } => Seg2::Line { a: a - Vec2::new(0.0, 0.5 * d), b: b - Vec2::new(0.0, 0.5 * d) },
            other => other,
        };
        assert!(!notch_cut_holds(grown, &[], &[near], d));
    }

    #[test]
    fn random_notched_fronts_grow_exactly_like_the_booleans() {
        // Seeded clusters of disks of mixed sizes, united by the kernel: their boundaries are short
        // arcs meeting at sharp right turns, as fronts meeting are. Wherever the quick growth
        // answers it must be the booleans' region, and it must cut across notches often.
        use solidcraft_kernel::backend::Solidcore;
        use solidcraft_kernel_api::BoolOp;
        use solidcraft_kernel_api::regions::Regions;
        let k = Solidcore;
        let mut seed: u64 = 0x5eed_2026_1209;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let before = NOTCH_CUTS.with(|c| c.get());
        let (mut shapes, mut checked) = (0, 0);
        while shapes < 200 {
            // Two chains of disks closing towards each other, with some jitter.
            let n = 3 + (next() * 4.0) as usize;
            let mut disks = Vec::new();
            for side in [-1.0, 1.0] {
                let (a, bend) = (side * (0.4 + next() * 0.6), (next() - 0.5) * 0.3);
                for i in 0..n {
                    let t = i as f64 * (0.5 + next() * 0.5);
                    let (x, y) = (t * (a + bend * t * 0.1).det_cos(), t * (a + bend * t * 0.1).det_sin());
                    disks.push(Region2 { outer: Loop2::circle(Vec2::new(x, y), 0.6 + next() * 1.2), holes: Vec::new() });
                }
            }
            let Ok(union) =
                disks.into_iter().try_fold(
                    Vec::new(),
                    |acc: Vec<Region2>, d| {
                        if acc.is_empty() { Ok(vec![d]) } else { k.region_boolean(&acc, &[d], BoolOp::Union, 1e-6) }
                    },
                )
            else {
                continue;
            };
            shapes += 1;
            let d = 0.2 + next() * 1.6;
            let Some(g) = grow_exactly(&union, d) else { continue };
            let Ok(b) = crate::offset::offset_by_booleans(&k, &union, d, crate::Stop::NEVER) else { continue };
            checked += 1;
            assert!((area(&g) - area(&b)).abs() <= 1e-9 * area(&b), "shape {shapes} d {d}: {} vs {}", area(&g), area(&b));
            for (x, y) in [(&g, &b), (&b, &g)] {
                let off = k.region_boolean(x, y, BoolOp::Cut, 1e-6).expect("difference");
                assert!(area(&off).abs() <= 1e-9 * area(&b), "shape {shapes} d {d}: {}", area(&off));
            }
        }
        let cuts = NOTCH_CUTS.with(|c| c.get()) - before;
        println!("200 shapes: {checked} grown quickly and checked, {cuts} notch cuts");
        assert!(checked >= 50 && cuts >= 20, "{checked} checked, {cuts} notch cuts");
    }

    #[test]
    fn a_front_closing_round_an_island_splits_into_an_outer_loop_and_a_hole() {
        // A C (a square ring with a 2 mm gap in its right side) grown by more than half the gap:
        // the two arms overlap across it, so the grown loop crosses itself. Split, it is the
        // booleans' region: the outer loop and the middle as a hole.
        use solidcraft_kernel::backend::Solidcore;
        use solidcraft_kernel_api::BoolOp;
        use solidcraft_kernel_api::regions::Regions;
        let k = Solidcore;
        let v = Vec2::new;
        let c = Region2 {
            outer: Loop2::polygon(&[
                v(0.0, 0.0),
                v(20.0, 0.0),
                v(20.0, 9.0),
                v(15.0, 9.0),
                v(15.0, 5.0),
                v(5.0, 5.0),
                v(5.0, 15.0),
                v(15.0, 15.0),
                v(15.0, 11.0),
                v(20.0, 11.0),
                v(20.0, 20.0),
                v(0.0, 20.0),
            ]),
            holes: Vec::new(),
        };
        for d in [0.8, 1.2, 1.5, 2.0, 3.0] {
            let g = grow_exactly(std::slice::from_ref(&c), d).unwrap_or_else(|| panic!("grows at {d}"));
            assert_eq!((g.len(), g[0].holes.len()), (1, usize::from(d > 1.0)), "{d}");
            let b = crate::offset::offset_by_booleans(&k, std::slice::from_ref(&c), d, crate::Stop::NEVER).expect("grown by booleans");
            assert!((area(&g) - area(&b)).abs() <= 1e-9 * area(&b), "{d}: {} vs {}", area(&g), area(&b));
            for (x, y) in [(&g, &b), (&b, &g)] {
                let off = k.region_boolean(x, y, BoolOp::Cut, 1e-6).expect("difference");
                assert!(area(&off).abs() <= 1e-9 * area(&b), "{d}: {}", area(&off));
            }
        }
    }

    #[test]
    fn winding_counts_arcs_and_overlaps() {
        let v = Vec2::new;
        let circle = Loop2::circle(v(0.0, 0.0), 2.0);
        assert_eq!((winding(&circle, v(0.0, 0.0)), winding(&circle, v(1.9, 0.0)), winding(&circle, v(2.1, 0.0))), (1, 1, 0));
        assert_eq!(winding(&circle.reversed(), v(0.5, 0.5)), -1);
        // A half disk: the arc's chord passes the centre.
        let half = Loop2 {
            segs: vec![
                Seg2::Arc { center: v(0.0, 0.0), radius: 2.0, start: 0.0, sweep: std::f64::consts::PI },
                Seg2::Line { a: v(-2.0, 0.0), b: v(2.0, 0.0) },
            ],
        };
        assert_eq!((winding(&half, v(0.0, 1.0)), winding(&half, v(0.0, -1.0)), winding(&half, v(1.9, 0.5))), (1, 0, 1));
        // A circle as two half circles, points on their shared chord: inside it, and outside it
        // past its ends.
        let halves = Loop2 {
            segs: vec![
                Seg2::Arc { center: v(0.0, 0.0), radius: 2.0, start: std::f64::consts::PI, sweep: -std::f64::consts::PI },
                Seg2::Arc { center: v(0.0, 0.0), radius: 2.0, start: 0.0, sweep: -std::f64::consts::PI },
            ],
        };
        for x in [-1.9, -0.5, 0.0, 1.0, 1.9] {
            assert_eq!(winding(&halves, v(x, 0.0)), -1, "{x}");
        }
        assert_eq!((winding(&halves, v(2.1, 0.0)), winding(&halves, v(-3.0, 0.0))), (0, 0));
    }

    #[test]
    fn tiny_pieces_at_a_right_turn_are_tidied_and_the_growth_stays_within_the_booleans() {
        // The case the big plate's fronts stop the quick growth on: at an inside (right) turn, a
        // step a few hundredths long between two long pieces. Their moved images never cross, so
        // `grow_exactly` gives up; tidied of the step, the region grows a hair less than `d`:
        // it holds the region, and lies inside the booleans' growth by `d`.
        use solidcraft_kernel::backend::Solidcore;
        use solidcraft_kernel_api::BoolOp;
        use solidcraft_kernel_api::regions::Regions;
        let k = Solidcore;
        let v = Vec2::new;
        let d = 0.62;
        // An L whose inside corner is a 0.026 step back and a 0.007 step down, then an arc
        // (the next front's shape) instead of a line.
        let stepped = Region2 {
            outer: Loop2::polygon(&[
                v(0.0, 0.0),
                v(50.0, 0.0),
                v(50.0, 20.0),
                v(20.0, 20.0),
                v(20.026, 20.007),
                v(20.026, 20.033),
                v(20.0, 50.0),
                v(0.0, 50.0),
            ]),
            holes: Vec::new(),
        };
        let mut with_arc = stepped.clone();
        with_arc.outer.segs[2] =
            Seg2::Arc { center: v(35.0, -20.0), radius: (15.0f64 * 15.0 + 40.0 * 40.0).sqrt(), start: (40.0f64).det_atan2(15.0), sweep: 0.0 };
        if let Seg2::Arc { center, start, sweep, .. } = &mut with_arc.outer.segs[2] {
            *sweep = wrapped((v(20.0, 20.0) - *center).angle() - *start);
        }
        let first = stepped.clone();
        for shape in [stepped, with_arc] {
            let one = std::slice::from_ref(&shape);
            // Where the quick growth cuts across the step as a narrow notch, it is exactly the
            // booleans' region; where the kernel cannot read the shape, every point of the grown
            // boundary is exactly `d` from the shape.
            if let Some(exact) = grow_exactly(one, d) {
                match crate::offset::offset_by_booleans(&solidcraft_kernel::backend::Solidcore, one, d, crate::Stop::NEVER) {
                    Ok(b) => assert!((area(&exact) - area(&b)).abs() <= 1e-9 * area(&b), "{} vs {}", area(&exact), area(&b)),
                    Err(_) => {
                        let from_shape = |p: Vec2| shape.outer.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                        for s in exact.iter().flat_map(|r| r.loops()).flat_map(|l| l.segs.iter()) {
                            for i in 0..=20 {
                                let p = s.point_at(i as f64 / 20.0);
                                assert!((from_shape(p) - d).abs() <= 1e-7, "{} at {p:?}", from_shape(p));
                            }
                        }
                    }
                }
            }
            let g = grow_tidied(one, d).expect("tidied, it grows");
            assert_eq!((g.len(), g[0].holes.len()), (1, 0));
            // Every point of the grown boundary is within `d` of the region's own boundary
            // (never wider), and no nearer than what the tidying may give up.
            let from_shape = |p: Vec2| shape.outer.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
            for s in &g[0].outer.segs {
                for i in 0..=20 {
                    let p = s.point_at(i as f64 / 20.0);
                    let far = from_shape(p);
                    assert!(far <= d + 1e-9 && far >= (1.0 - TIDY_MOST) * d - 1e-9, "{far} from the region at {p:?}");
                    assert!(!shape.outer.contains(p), "the grown boundary inside the region at {p:?}");
                }
            }
            // The region is inside its growth.
            assert!(shape.outer.segs.iter().all(|s| g[0].outer.contains(s.start()) && g[0].outer.contains(s.mid())));
        }
        // The straight one against the booleans' growth of the L without its step, which it
        // lies within a step of.
        let l = Region2 {
            outer: Loop2::polygon(&[v(0.0, 0.0), v(50.0, 0.0), v(50.0, 20.0), v(20.0, 20.0), v(20.0, 50.0), v(0.0, 50.0)]),
            holes: Vec::new(),
        };
        let whole = crate::offset::offset_by_booleans(&k, std::slice::from_ref(&l), d, crate::Stop::NEVER).expect("grown by booleans");
        let g = grow_tidied(std::slice::from_ref(&first), d).expect("tidied, it grows");
        let lost = k.region_boolean(std::slice::from_ref(&l), &g, BoolOp::Cut, 1e-6).expect("difference");
        assert!(area(&lost) <= 1e-9 * area(&whole));
        assert!((area(&whole) - area(&g)).abs() < 0.25 * d * 200.0, "{} vs {}", area(&g), area(&whole));
        // Nothing tiny: nothing to tidy. A step too long for it: left to the booleans.
        assert!(grow_tidied(&[square(10.0)], d).is_none());
        let long_step = Region2 {
            outer: Loop2::polygon(&[v(0.0, 0.0), v(50.0, 0.0), v(50.0, 20.0), v(20.0, 20.0), v(20.2, 20.2), v(20.0, 50.0), v(0.0, 50.0)]),
            holes: Vec::new(),
        };
        assert!(grow_tidied(std::slice::from_ref(&long_step), d).is_none());
    }

    #[test]
    fn a_tidied_corner_that_comes_up_against_another_piece_is_left_to_the_booleans() {
        // Verify Vera (#299): the stepped L of the test above, with a hole whose corner sits a
        // hair (0.005, under `tiny`) from the step, or a wall of a narrow channel running a hair
        // past the step. Run on to where they meet, the step's neighbours would come up against
        // it, so the tidied regions might not be regions: nothing is tidied.
        let v = Vec2::new;
        let d = 0.62;
        let step = [v(0.0, 0.0), v(50.0, 0.0), v(50.0, 20.0), v(20.0, 20.0), v(20.026, 20.007), v(20.026, 20.033), v(20.0, 50.0), v(0.0, 50.0)];
        let stepped = Region2 { outer: Loop2::polygon(&step), holes: Vec::new() };
        assert!(grow_tidied(std::slice::from_ref(&stepped), d).is_some(), "alone, the step is tidied");
        let near_hole = Region2 {
            outer: Loop2::polygon(&step),
            holes: vec![Loop2::polygon(&[v(15.0, 15.0), v(19.995, 15.0), v(19.995, 19.995), v(15.0, 19.995)]).reversed()],
        };
        assert!(grow_tidied(std::slice::from_ref(&near_hole), d).is_none());
        // The channel: the L's upper arm a hair wider than the step, its wall 0.03 to the
        // right of where the step's neighbour line ends.
        let channel = Region2 {
            outer: Loop2::polygon(&[
                v(0.0, 0.0),
                v(50.0, 0.0),
                v(50.0, 20.0),
                v(20.0, 20.0),
                v(20.026, 20.007),
                v(20.026, 20.033),
                v(20.0, 50.0),
                v(20.03, 50.0),
                v(20.03, 60.0),
                v(0.0, 60.0),
            ]),
            holes: Vec::new(),
        };
        assert!(grow_tidied(std::slice::from_ref(&channel), d).is_none());
        // The gap itself, exactly: a line and an arc that pass near without meeting.
        let line = Seg2::Line { a: v(-5.0, 0.0), b: v(5.0, 0.0) };
        let arc = Seg2::Arc { center: v(0.0, 3.0), radius: 2.5, start: -std::f64::consts::PI, sweep: std::f64::consts::PI };
        assert!((seg_gap(&line, &arc) - 0.5).abs() < 1e-12);
        assert!((seg_gap(&arc, &line) - 0.5).abs() < 1e-12);
        let far = Seg2::Arc { center: v(0.0, 3.0), radius: 2.5, start: 0.0, sweep: std::f64::consts::PI };
        // The upper half turns away from the line: nearest at its ends, 3 above it.
        assert!((seg_gap(&line, &far) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn an_island_in_another_regions_hole_is_left_to_the_booleans() {
        // Vera's probe: the hole r5 shrinks to r3 and the island r4 grows to r6 round it, with
        // no loops crossing; the regions would overlap.
        let c = Vec2::new(20.0, 20.0);
        let plate = Region2 { outer: square(40.0).outer, holes: vec![Loop2::circle(c, 5.0).reversed()] };
        let island = Region2 { outer: Loop2::circle(c, 4.0), holes: Vec::new() };
        assert!(grow_exactly(&[plate.clone(), island.clone()], 2.0).is_none());
        assert!(grow_exactly(&[island, plate], 0.3).is_none());
    }

    #[test]
    fn two_pieces_meeting_are_left_to_the_booleans() {
        let a = square(10.0);
        let mut b = square(10.0);
        for s in &mut b.outer.segs {
            if let Seg2::Line { a, b } = s {
                *a += Vec2::new(13.0, 0.0);
                *b += Vec2::new(13.0, 0.0);
            }
        }
        assert!(grow_exactly(&[a.clone(), b.clone()], 1.0).is_some());
        assert!(grow_exactly(&[a, b], 2.0).is_none());
    }
}
