//! Loops read from a body with corners that don't quite meet, closed exactly.
//!
//! A STEP file states how loose its corners are, often .0004 in, and a face's or a section's
//! sides then miss each other by up to that. The kernel's region booleans close a gap up to about
//! their own tolerance, but read a loop with one a few millionths of a millimetre wide back as
//! "an edge not read exactly in the plane", and the whole operation was lost (George's bar,
//! 2026-12-23: a 2D contour round flat, straight sides). Here every such corner is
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

/// How far from the gap (as a share of it) the two sides may meet: past it (sides nearly in line,
/// whose crossing lies far along them) the middle of the gap is the corner.
const MEET_WITHIN: f64 = 4.0;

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
    for (list, of) in [(&g.obstacles, false), (&g.other_parts, true)] {
        for (i, o) in list.iter().enumerate() {
            if let Some(w) = welded(&o.regions) {
                let g = closed.get_or_insert_with(|| g.clone());
                let list = if of { &mut g.other_parts } else { &mut g.obstacles };
                if let Some(o) = list.get_mut(i) {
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

/// `lp` with its corners closed, sides no longer than `no_side` left out: both sides at a gap are
/// carried to where they cross, an arc keeping its radius, so no side moves further than a few
/// times the gap. `None` when there is nothing to close, a gap is wider than [`WIDEST_GAP`], or a
/// side can't be carried there.
fn weld(lp: &Loop2, no_side: f64) -> Option<Loop2> {
    let line_or_arc = |s: &Seg2| matches!(s, Seg2::Line { .. } | Seg2::Arc { .. });
    if lp.segs.len() < 2 || !lp.segs.iter().all(line_or_arc) {
        return None;
    }
    let gaps = |segs: &[Seg2]| -> f64 { (0..segs.len()).map(|i| segs[i].end().dist(segs[(i + 1) % segs.len()].start())).fold(0.0, f64::max) };
    let widest = gaps(&lp.segs);
    let short = lp.segs.iter().any(|s| s.length() <= no_side);
    if !(widest <= WIDEST_GAP && (widest > MET || short)) {
        return None;
    }
    let mut segs: Vec<Seg2> = lp.segs.iter().filter(|s| s.length() > no_side).copied().collect();
    let n = segs.len();
    if n < 2 || gaps(&segs) > WIDEST_GAP {
        return None;
    }
    for i in 0..n {
        let j = (i + 1) % n;
        let (a, b) = (segs[i], segs[j]);
        let (p, q) = (a.end(), b.start());
        let gap = p.dist(q);
        if gap <= MET {
            continue;
        }
        let mid = p.lerp(q, 0.5);
        let at = crate::grow::curves_meet(&a, &b)
            .into_iter()
            .min_by(|x, y| x.dist(mid).total_cmp(&y.dist(mid)))
            .filter(|x| x.dist(mid) <= MEET_WITHIN * gap)
            .unwrap_or(mid);
        segs[i] = between(&a, a.start(), at)?;
        // The first side's start is moved last, by when its end may have moved.
        let b = segs[j];
        segs[j] = between(&b, at, b.end())?;
    }
    (gaps(&segs) <= MET).then_some(Loop2 { segs })
}

/// `s`, a line or an arc of the same radius turning the same way, from `a` to `b`, each a hair
/// from its own end. `None` for a side that would vanish or turn round.
fn between(s: &Seg2, a: Vec2, b: Vec2) -> Option<Seg2> {
    let chord = b - a;
    let len = chord.len();
    match *s {
        Seg2::Line { a: a0, b: b0 } => (chord.dot(b0 - a0) > 0.0).then_some(Seg2::Line { a, b }),
        Seg2::Arc { radius, sweep, .. } => {
            if len <= 0.0 || sweep.abs() >= std::f64::consts::TAU - 1e-9 {
                return None;
            }
            // A half turn whose ends came a hair further apart needs a hair more radius.
            let radius = radius.max(len / 2.0);
            let height = (radius * radius - len * len / 4.0).max(0.0).sqrt();
            // The centre lies left of the chord for a left turn under half a round.
            let left = sweep > 0.0;
            let side = if left == (sweep.abs() <= std::f64::consts::PI) { height } else { -height };
            let center = a.lerp(b, 0.5) + chord.perp() * (side / len);
            let start = (a - center).angle();
            let turned = (b - center).angle() - start;
            let tau = std::f64::consts::TAU;
            let turned = if left { turned.rem_euclid(tau) } else { -((-turned).rem_euclid(tau)) };
            ((turned - sweep).abs() < 0.5).then_some(Seg2::Arc { center, radius, start, sweep: turned })
        }
        _ => None,
    }
}
