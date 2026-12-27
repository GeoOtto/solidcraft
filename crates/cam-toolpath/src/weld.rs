//! Loops read from a body with corners that don't quite meet, closed exactly.
//!
//! A STEP file states how loose its corners are, often .0004 in, and a face's or a section's
//! sides then miss each other by up to that. The kernel's region booleans close a gap up to about
//! their own tolerance, but read a loop with one a few millionths of a millimetre wide back as
//! "an edge not read exactly in the plane", and the whole operation was lost (George's bar,
//! 2026-12-23: a 2D contour round flat, straight sides). A side drawn as a spline, as in a
//! surface model stitched into a solid, is no different. Here every such corner is
//! moved to where its two sides meet, before anything is made of the loop.

use crate::Geometry;
use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_math::prelude::*;

/// Ends nearer than this (mm) already meet: rounding, left as it is.
const MET: f64 = 1e-9;

/// The widest corner gap (mm) closed: .0004 in, what STEP files state for loose corners. A wider
/// one is no corner, and the loop is left for its reader to refuse.
pub const WIDEST_GAP: f64 = 0.0102;

/// A side shorter than this (mm) is a corner's own noise, not a side: it goes, and its
/// neighbours meet instead.
const NO_SIDE: f64 = 1e-5;

/// How far from the middle of the gap (as a share of it) the two sides may meet: past it (sides
/// nearly in line, whose crossing lies far along them) that middle is the corner.
const MEET_WITHIN: f64 = 1.5;

/// How far (as a share of the widest gap) a side may stand from where it ran once its corners are
/// closed: what is cut is never moved by more, or the outline is left as it was.
const MOST_MOVED: f64 = 2.0;

/// `regions` with every loop closed ([`weld`]), or `None` when they all close already.
pub(crate) fn welded(regions: &[Region2]) -> Option<Vec<Region2>> {
    without(regions, NO_SIDE)
}

/// [`welded`], taking out every side no longer than `no_side` (mm).
pub(crate) fn without(regions: &[Region2], no_side: f64) -> Option<Vec<Region2>> {
    let mut changed = false;
    let mut one = |lp: &Loop2| match weld(lp, no_side) {
        Some(w) => {
            changed = true;
            w
        }
        None => lp.clone(),
    };
    let out = regions.iter().map(|r| Region2 { outer: one(&r.outer), holes: r.holes.iter().map(&mut one).collect() }).collect();
    changed.then_some(out)
}

/// `g` with every outline in it closed: what is picked and what the tool is kept out of. `None`
/// when they all close as they are.
pub(crate) fn geometry(g: &Geometry) -> Option<Geometry> {
    let mut closed: Option<Geometry> = None;
    if let Some(w) = welded(&g.regions) {
        closed.get_or_insert_with(|| g.clone()).regions = w;
    }
    if let Some(w) = welded(&g.openings) {
        closed.get_or_insert_with(|| g.clone()).openings = w;
    }
    if let Some(w) = welded(&g.wall_loops) {
        closed.get_or_insert_with(|| g.clone()).wall_loops = w;
    }
    type Of = fn(&mut Geometry) -> &mut Vec<crate::probe::Obstacle>;
    let lists: [(&[_], Of); 3] =
        [(&g.obstacles, |g| &mut g.obstacles), (&g.other_parts, |g| &mut g.other_parts), (&g.real_part, |g| &mut g.real_part)];
    for (list, of) in lists {
        for (i, o) in list.iter().enumerate() {
            if let Some(w) = welded(&o.regions) {
                if let Some(o) = of(closed.get_or_insert_with(|| g.clone())).get_mut(i) {
                    o.regions = w;
                }
            }
        }
    }
    for (i, o) in g.own_part.iter().enumerate() {
        if let Some(w) = welded(&o.regions)
            && let Some(o) = closed.get_or_insert_with(|| g.clone()).own_part.get_mut(i)
        {
            o.regions = w;
        }
    }
    closed
}

/// `lp` with its corners closed, sides no longer than `no_side` left out: both sides at a gap end
/// where they cross, or in the middle of the gap where they run into each other. `None` when there
/// is nothing to close, a gap is wider than [`WIDEST_GAP`], or closing would carry a side more than
/// [`MOST_MOVED`] times the widest gap from where it ran.
fn weld(lp: &Loop2, no_side: f64) -> Option<Loop2> {
    let line_or_arc = |s: &Seg2| matches!(s, Seg2::Line { .. } | Seg2::Arc { .. });
    if lp.segs.len() < 2 {
        return None;
    }
    let gaps = |segs: &[Seg2]| -> f64 { (0..segs.len()).map(|i| segs[i].end().dist(segs[(i + 1) % segs.len()].start())).fold(0.0, f64::max) };
    let widest = gaps(&lp.segs);
    let short = lp.segs.iter().any(|s| s.length() <= no_side);
    if !(widest <= WIDEST_GAP && (widest > MET || short)) {
        return None;
    }
    let sides: Vec<Seg2> = lp.segs.iter().filter(|s| s.length() > no_side).copied().collect();
    let n = sides.len();
    let widest = gaps(&sides);
    if n < 2 || widest > WIDEST_GAP {
        return None;
    }
    // Where each side meets the next, `None` where they already do.
    let corners: Vec<Option<Vec2>> = (0..n)
        .map(|i| {
            let (a, b) = (sides[i], sides[(i + 1) % n]);
            let (p, q) = (a.end(), b.start());
            let gap = p.dist(q);
            let mid = p.lerp(q, 0.5);
            let crossing = || {
                // A free-form side meets its neighbour in the middle.
                if !(line_or_arc(&a) && line_or_arc(&b)) {
                    return None;
                }
                crate::grow::curves_meet(&a, &b)
                    .into_iter()
                    .min_by(|x, y| x.dist(mid).total_cmp(&y.dist(mid)))
                    .filter(|x| x.dist(mid) <= MEET_WITHIN * gap)
            };
            (gap > MET).then(|| crossing().unwrap_or(mid))
        })
        .collect();
    let segs: Vec<Seg2> = (0..n)
        .map(|i| match (corners[(i + n - 1) % n], corners[i]) {
            (None, None) => Some(vec![sides[i]]),
            (a, b) => between(&sides[i], a.unwrap_or(sides[i].start()), b.unwrap_or(sides[i].end()), MOST_MOVED * widest),
        })
        .collect::<Option<Vec<_>>>()?
        .concat();
    (gaps(&segs) <= MET).then_some(Loop2 { segs })
}

/// `s` from `a` to `b`, each a hair from its own end. An arc goes through its
/// old middle, its radius free by a hair (or as two halves): one keeping its radius would swing a half round's center
/// many times the gap (.007 in for a .0004 in gap on a .500 slot's end: Verify Vera, 2026-12-23).
/// An arc so flat that the gap hides its bend is its chord. `None` for a side that would vanish,
/// turn round or stand more than `most` (mm) from where it ran.
fn between(s: &Seg2, a: Vec2, b: Vec2, most: f64) -> Option<Vec<Seg2>> {
    let near = |moved: &Vec<Seg2>| {
        let off = |p: Vec2, to: &[Seg2]| to.iter().map(|t| t.distance_to(p)).fold(f64::INFINITY, f64::min) <= most;
        let steps = || (0..=8).map(|k| f64::from(k) / 8.0);
        moved.iter().all(|m| steps().all(|t| off(m.point_at(t), std::slice::from_ref(s)))) && steps().all(|t| off(s.point_at(t), moved))
    };
    let along = s.end() - s.start();
    let straight = || Some(vec![Seg2::Line { a, b }]).filter(|line| (b - a).dot(along) > 0.0 && near(line));
    match *s {
        Seg2::Line { .. } => straight(),
        Seg2::Arc { sweep, .. } => {
            let whole = through(a, s.mid(), b, sweep).map(|arc| vec![arc]).filter(near);
            // Round most of a circle the ends lie close together, and one arc to both would swing:
            // each half then has its own radius.
            let halves = || {
                let (one, two) = (through(a, s.point_at(0.25), s.mid(), sweep / 2.0)?, through(s.mid(), s.point_at(0.75), b, sweep / 2.0)?);
                Some(vec![one, two]).filter(near)
            };
            whole.or_else(halves).or_else(straight)
        }
        _ => slid(s, a - s.start(), b - s.end()).map(|m| vec![m]).filter(near),
    }
}

/// The free-form side `s` with its start moved by `da` and its end by `db`, everything between
/// them by its share of both, so nothing on it moves further than an end does. `None` for a line
/// or an arc.
fn slid(s: &Seg2, da: Vec2, db: Vec2) -> Option<Seg2> {
    let by = |i: usize, n: usize| da.lerp(db, i as f64 / n as f64);
    match *s {
        Seg2::Line { .. } | Seg2::Arc { .. } => None,
        Seg2::Cubic { p0, p1, p2, p3 } => Some(Seg2::Cubic { p0: p0 + da, p1: p1 + by(1, 3), p2: p2 + by(2, 3), p3: p3 + db }),
        Seg2::Conic { a, apex, b, w } => Some(Seg2::Conic { a: a + da, apex: apex + by(1, 2), b: b + db, w }),
        Seg2::Bezier { n, mut p } => {
            let last = usize::from(n).max(1);
            for (i, q) in p.iter_mut().enumerate().take(last + 1) {
                *q = *q + by(i, last);
            }
            Some(Seg2::Bezier { n, p })
        }
    }
}

/// The arc from `a` through `m` to `b`, when it turns nearly `sweep` as the arc it stands for did.
fn through(a: Vec2, m: Vec2, b: Vec2, sweep: f64) -> Option<Seg2> {
    let (u, v) = (a - m, b - m);
    let twice = 2.0 * u.cross(v);
    if !(twice.is_finite() && twice.abs() > 0.0) {
        return None;
    }
    let (uu, vv) = (u.dot(u), v.dot(v));
    let center = m + Vec2::new(v.y * uu - u.y * vv, u.x * vv - v.x * uu) * (1.0 / twice);
    let radius = center.dist(m);
    let start = (a - center).angle();
    let tau = std::f64::consts::TAU;
    let turned = (b - center).angle() - start;
    let turned = if sweep > 0.0 { turned.rem_euclid(tau) } else { -((-turned).rem_euclid(tau)) };
    // The middle is on the way round only when the turn is this one, not the rest of the circle.
    let arc = Seg2::Arc { center, radius, start, sweep: turned };
    ((turned - sweep).abs() < 0.5 && (turned - sweep).abs() < 0.5 * sweep.abs()).then_some(arc)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sides` with both ends of every side moved along and across it by up to `gap` / 2, a way of
    /// their own each.
    fn loosened(sides: &[Seg2], gap: f64, seed: u32) -> Vec<Seg2> {
        sides
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let by = |k: u32| {
                    let turn = f64::from((seed * 7 + u32::try_from(i).unwrap() * 13 + k * 5) % 16) / 16.0 * std::f64::consts::TAU;
                    Vec2::from_angle(turn) * (gap / 2.0)
                };
                match *s {
                    Seg2::Line { a, b } => Seg2::Line { a: a + by(0), b: b + by(1) },
                    Seg2::Arc { center, radius, start, sweep } => Seg2::Arc { center: center + by(2), radius, start, sweep },
                    other => slid(&other, by(0), by(1)).unwrap(),
                }
            })
            .collect()
    }

    /// Every outline closes, and nothing on it stands further than twice the widest gap from
    /// where it ran, nor the other way.
    fn closes_in_place(name: &str, sides: &[Seg2]) {
        for gap in [1e-7, 1e-6, 5e-6, 1e-4, 1e-3, 5e-3, 9e-3] {
            for seed in 0..16 {
                let loose = loosened(sides, gap, seed);
                let n = loose.len();
                let widest = (0..n).map(|i| loose[i].end().dist(loose[(i + 1) % n].start())).fold(0.0, f64::max);
                let region = Region2 { outer: Loop2 { segs: loose.clone() }, holes: Vec::new() };
                let what = format!("{name}, {gap} loose, way {seed}");
                let Some(closed) = welded(&[region]) else { panic!("{what}: left open") };
                let segs = &closed[0].outer.segs;
                for (from, to) in [(segs, &loose), (&loose, segs)] {
                    for s in from {
                        for k in 0..=64 {
                            let p = s.point_at(f64::from(k) / 64.0);
                            let off = to.iter().map(|t| t.distance_to(p)).fold(f64::INFINITY, f64::min);
                            assert!(off <= 2.0 * widest + 1e-12, "{what}: {off} off, widest gap {widest}");
                        }
                    }
                }
                for i in 0..segs.len() {
                    assert!(segs[i].end().dist(segs[(i + 1) % segs.len()].start()) <= MET, "{what}: open");
                }
            }
        }
    }

    /// Closing a corner keeps every side where it ran: a half round's end, moved a hair with its
    /// radius kept, swung .007 in (Verify Vera, 2026-12-23).
    #[test]
    fn closing_corners_moves_no_side_further_than_twice_the_gap() {
        use std::f64::consts::{FRAC_PI_2, PI};
        let v = Vec2::new;
        // A .500 in wide slot, and one turned the other way round (an island's or a hole's loop).
        let slot = [
            Seg2::Line { a: v(0.0, -6.35), b: v(40.0, -6.35) },
            Seg2::Arc { center: v(40.0, 0.0), radius: 6.35, start: -FRAC_PI_2, sweep: PI },
            Seg2::Line { a: v(40.0, 6.35), b: v(0.0, 6.35) },
            Seg2::Arc { center: v(0.0, 0.0), radius: 6.35, start: FRAC_PI_2, sweep: PI },
        ];
        closes_in_place("slot", &slot);
        let back: Vec<Seg2> = slot.iter().rev().map(|s| s.reversed()).collect();
        closes_in_place("slot turned round", &back);
        // Nearly a full round with a small flat, and a long flat bend beside a small corner round.
        for (radius, degrees) in [(12.7, 350.0_f64), (12.7, 358.0), (3.0, 300.0)] {
            let round = Seg2::Arc { center: v(0.0, 0.0), radius, start: 0.3, sweep: degrees.to_radians() };
            closes_in_place("round with a flat", &[round, Seg2::Line { a: round.end(), b: round.start() }]);
        }
        let bend = Seg2::Arc { center: v(0.0, 0.0), radius: 500.0, start: 0.0, sweep: 0.05 };
        // A slot whose ends are splines, as a surface model stitched into a solid draws them.
        let bow = |a: Vec2, b: Vec2, out: f64| Seg2::Cubic { p0: a, p1: a + v(out, 0.0), p2: b + v(out, 0.0), p3: b };
        closes_in_place(
            "slot with spline ends",
            &[slot[0], bow(v(40.0, -6.35), v(40.0, 6.35), 8.4), slot[2], bow(v(0.0, 6.35), v(0.0, -6.35), -8.4)],
        );
        closes_in_place("flat bend", &[bend, Seg2::Line { a: bend.end(), b: v(400.0, 0.0) }, Seg2::Line { a: v(400.0, 0.0), b: bend.start() }]);
    }
}
