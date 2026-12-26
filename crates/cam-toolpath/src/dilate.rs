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
use solidcraft_kernel_api::BoolOp;
use solidcraft_math::{Aabb2, prelude::*};

use crate::Stop;
use crate::geom2::seg_meets_seg;
use crate::place::Places;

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

/// Most pieces that may be a hair inside the growth before the booleans are asked instead.
const MAX_UNSURE: usize = 64;

/// `regions` (outer loops counter-clockwise, holes clockwise, none overlapping another) grown by
/// `d` (> 0): every point within `d` of them. `None` where the construction cannot be sure of
/// its answer; the regions' union by booleans is then the way.
pub(crate) fn grow_any(regions: &[Region2], d: f64, stop: Stop) -> Option<Vec<Region2>> {
    grow_within(regions, d, FINE, stop)
}

/// How near counts as one point while a region is grown ([`grow_any`], [`grow_loosely`]).
#[derive(Clone, Copy)]
struct Near {
    /// Ends this close (mm) are one joint.
    joint: f64,
    /// A cut piece shorter than this (mm) is not a piece.
    short: f64,
    /// A piece whose middle is nearer the regions than the distance by more than this (mm) is
    /// surely inside the growth.
    inside: f64,
}

/// A right turn under this (radians) is slight: its two moved curves are ended at their crossing
/// before anything is judged ([`curves_of`], growing loosely).
const SLIGHT_TURN: f64 = 0.05;

const FINE: Near = Near { joint: JOINT, short: SHORT, inside: SURELY_INSIDE };

/// What [`grow_loosely`] tries, finest first: each takes slivers a little longer for one joint.
const LOOSE: [Near; 3] = [
    Near { joint: 4e-6, short: 1e-6, inside: 1e-5 },
    Near { joint: 4e-5, short: 1e-5, inside: 1e-4 },
    Near { joint: 4e-4, short: 1e-4, inside: 1e-3 },
];

/// How much further (mm) [`grow_loosely`] grows when the distance itself won't close.
const NUDGES: [f64; 5] = [0.0, 2.5e-5, -2.5e-5, 2e-4, -2e-4];

/// [`grow_any`] for regions whose corners are noisy: a round that should run smoothly into a
/// line leaves it at a millionth of a radian, and the grown curves then make slivers too short to
/// be told from a joint. The slivers are left out and the loops closed over them
/// ([`crate::weld`]) until `clear` takes the answer: sides up to .004 mm go, so with the nudge and
/// the closing the boundary given lies within .0003 in of the exact one. The booleans refuse most
/// of these.
pub(crate) fn grow_loosely(regions: &[Region2], d: f64, clear: impl Fn(&[Region2]) -> bool, stop: Stop) -> Option<Vec<Region2>> {
    // The same again a few millionths of an inch nearer and further: another distance cuts the
    // slivers elsewhere.
    for nudge in NUDGES {
        for near in LOOSE {
            if stop.check().is_err() {
                return None;
            }
            if let Some(grown) = grow_near(regions, d + nudge, near, &clear, stop) {
                return Some(grown);
            }
        }
    }
    None
}

/// [`grow_any`] where only slivers under a few millionths of a millimetre stop it: a corner that
/// turns right by a hair, where the two moved curves run past each other, or sides that all but
/// lie on one line. The finest of what [`grow_loosely`] tries, at the distance asked.
pub(crate) fn grow_over_slivers(regions: &[Region2], d: f64, clear: impl Fn(&[Region2]) -> bool, stop: Stop) -> Option<Vec<Region2>> {
    let [finest, ..] = LOOSE;
    grow_near(regions, d, finest, &clear, stop)
}

/// `regions` grown by `d` telling points apart as `near` says, with what slivers are left taken
/// out, once `clear` takes it.
fn grow_near(regions: &[Region2], d: f64, near: Near, clear: &impl Fn(&[Region2]) -> bool, stop: Stop) -> Option<Vec<Region2>> {
    let grown = grow_within(regions, d, near, stop)?;
    // A sliver left in a corner stops it closing, or reads as a pinch: longer ones go too.
    let sliver = near.joint.max(4e-5);
    let shut = [sliver, 10.0 * sliver].into_iter().find_map(|side| crate::weld::without(&grown, side).filter(|g| clear(g)));
    shut.or_else(|| Some(grown).filter(|g| clear(g)))
}

fn grow_within(regions: &[Region2], d: f64, near_by: Near, stop: Stop) -> Option<Vec<Region2>> {
    let joint = near_by.joint;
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
    let (mut kept, mut unsure) = (Vec::new(), Vec::new());
    for (piece, sure) in boundary_pieces(&loops, d, near_by, stop, |around| around == 0)? {
        if sure { kept.push(piece) } else { unsure.push(piece) }
    }
    // Pieces a hair inside the growth (a short side beside a long one moves to within a
    // hundred-thousandth of the long one's curve): left out, the others must still close into
    // loops that hold the regions; failing that, with them in. Either way the boundary given is
    // within SURELY_INSIDE of the exact one, and is only given when it closes and holds.
    if unsure.is_empty() {
        return closed(kept, &sides, joint);
    }
    if unsure.len() > MAX_UNSURE {
        return None;
    }
    if let Some(grown) = closed(kept.clone(), &sides, joint) {
        return Some(grown);
    }
    kept.extend(unsure);
    closed(kept, &sides, joint)
}

/// The pieces the boundary at `d` from `loops` (lines and arcs, material to the left) is made of,
/// on the side away from it: `away` tells by how often the loops wind round a point whether it is
/// off the material. Each with whether it is surely one, or a hair (under `near_by.inside`) too
/// near. `None` for a side of no length or a free-form one, and when stopped.
fn boundary_pieces(loops: &[&Loop2], d: f64, near_by: Near, stop: Stop, away: impl Fn(i64) -> bool) -> Option<Vec<(Seg2, bool)>> {
    let Near { joint, short, inside } = near_by;
    let sides: Vec<&Seg2> = loops.iter().flat_map(|l| &l.segs).collect();
    let alone: Vec<Region2> = loops.iter().map(|l| Region2 { outer: (*l).clone(), holes: Vec::new() }).collect();
    let held: Vec<Places<'_>> = alone.iter().map(Places::new).collect();
    // A round corner's chord stands inside the exact growth by d (1 - cos(sweep / 2)).
    let on = 2e-7 * d + 1e-9;
    let mut curves: Vec<Seg2> = Vec::with_capacity(2 * sides.len());
    let mut tangent: Vec<[usize; 2]> = Vec::with_capacity(2 * sides.len());
    for lp in loops {
        curves_of(lp, d, near_by, &mut curves, &mut tangent)?;
    }
    tangent.resize(curves.len(), [usize::MAX; 2]);
    let boxes = Boxes::new(curves.iter().map(|c| c.bounds()).collect());
    let side_boxes = Boxes::new(sides.iter().map(|s| s.bounds()).collect());

    let mut kept: Vec<(Seg2, bool)> = Vec::new();
    for (k, c) in curves.iter().enumerate() {
        // Stopped: no answer, and what asks next hears the stop itself.
        if stop.check().is_err() {
            return None;
        }
        let len = c.length();
        if !(len.is_finite() && len > short) {
            continue;
        }
        let mut cuts = vec![0.0, 1.0];
        let own = c.bounds();
        for j in boxes.near(own.min, own.max, joint) {
            // A round corner and the moved side it joins only touch, at the joint: no cut there
            // (the crossing a touch is found as lies a hair along one of them).
            if tangent.get(k).is_some_and(|t| t.contains(&j)) {
                continue;
            }
            let Some(other) = curves.get(j).filter(|_| j != k) else { continue };
            for p in seg_meets_seg(c, other) {
                let t = c.closest_param(p);
                if t.is_finite() && t * len > short && (1.0 - t) * len > short {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        for w in cuts.windows(2) {
            if (w[1] - w[0]) * len <= short {
                continue;
            }
            let piece = if w[0] == 0.0 && w[1] == 1.0 { *c } else { c.part(w[0], w[1]) };
            let m = piece.mid();
            let mut near = f64::INFINITY;
            for s in side_boxes.near(m, m, d).into_iter().filter_map(|i| sides.get(i)) {
                near = near.min(s.distance_to(m));
                if near < d - inside {
                    break;
                }
            }
            if near < d - inside {
                continue;
            }
            // The full distance from every side: on the boundary unless it is inside a region.
            // One nearer by a hair (under SURELY_INSIDE) is neither surely on the boundary nor
            // surely inside the growth.
            let around: i64 = held.iter().map(|l| l.around(m)).sum();
            if away(around) {
                kept.push((piece, near >= d - on));
            }
        }
    }
    Some(kept)
}

/// How far (mm) an offset's side may stand from the distance asked before the offset is wrong,
/// and how wide a piece it may leave out.
const OFF: f64 = 0.01;

/// Whether `offset` is `regions` (lines and arcs) offset by `distance`, whatever made it: every
/// side of it stands the distance from theirs, and every piece of the boundary the offset should
/// have ([`boundary_pieces`]) has it on the one side and not on the other, so no piece of it is
/// lost and no hole filled in. The kernel's booleans have answered an offset with bands left out,
/// or with the outline unmoved, and no error (10 of 161 outlines of one 3D Adaptive, 2026-12-23):
/// that would run the tool its radius into a wall.
pub(crate) fn is_offset(offset: &[Region2], regions: &[Region2], distance: f64) -> bool {
    let d = distance.abs();
    let grown = distance > 0.0;
    // The regions' own loops, the material on the left whichever way they are drawn; shrunk, what
    // lies outside them grows.
    let turned = wound(regions, grown);
    let loops: Vec<&Loop2> = turned.iter().collect();
    let sides: Vec<&Seg2> = loops.iter().flat_map(|l| &l.segs).collect();
    let boxes = Boxes::new(sides.iter().map(|s| s.bounds()).collect());
    let reach = d + 4.0 * OFF;
    let far = |p: Vec2| boxes.near(p, p, reach).into_iter().filter_map(|i| sides.get(i)).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    if !offset.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).all(|s| (far(s.mid()) - d).abs() <= OFF) {
        return false;
    }
    let offset = wound(offset, true);
    let held: Vec<(&Loop2, _)> = offset.iter().map(|l| (l, bounds_of(l))).collect();
    let holds = |p: Vec2| {
        let round = held.iter().filter(|(_, b)| b.is_some_and(|(lo, hi)| p.x >= lo.x && p.x <= hi.x && p.y >= lo.y && p.y <= hi.y));
        round.map(|(l, _)| crate::grow::winding(l, p)).sum::<i64>() > 0
    };
    if sides.len() > MAX_SIDES {
        return true;
    }
    // A hole that runs out over the outline takes nothing away out there.
    let pieces = boundary_pieces(&loops, d, FINE, Stop::NEVER, |around| if grown { around <= 0 } else { around < 0 }).unwrap_or_default();
    pieces.iter().all(|(c, _)| {
        let Some(along) = c.derivative(0.5).normalized() else { return true };
        // Nearer the sides than the distance on the left, further on the right. A gap or a neck
        // narrower than that is not looked at.
        let aside = along.perp() * (2.0 * OFF);
        let (nearer, further) = (c.mid() + aside, c.mid() - aside);
        (far(nearer) >= d - OFF || holds(nearer) == grown) && (far(further) <= d + OFF || holds(further) != grown)
    })
}

/// The boxes round many sides, laid out in squares: which of them come near a place without asking
/// each. A rough outline has thousands of sides, and each was asked about every other.
struct Boxes {
    boxes: Vec<Aabb2>,
    low: Vec2,
    /// How wide a square is, and how many there are across and up.
    size: f64,
    across: usize,
    squares: Vec<Vec<u32>>,
    /// Those over many squares: always asked.
    long: Vec<u32>,
}

impl Boxes {
    /// Fewer than this are asked one by one.
    const FEW: usize = 24;

    fn new(boxes: Vec<Aabb2>) -> Boxes {
        let low = boxes.iter().fold(Vec2::new(f64::INFINITY, f64::INFINITY), |l, b| Vec2::new(l.x.min(b.min.x), l.y.min(b.min.y)));
        let high = boxes.iter().fold(Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY), |h, b| Vec2::new(h.x.max(b.max.x), h.y.max(b.max.y)));
        let wide = high - low;
        // About a square to a box: most stand along a line, so a few to a square that has any.
        let size = (wide.x * wide.y / boxes.len().max(1) as f64).sqrt().max(wide.x.max(wide.y) / 512.0);
        let mut made = Boxes { boxes, low, size, across: 0, squares: Vec::new(), long: Vec::new() };
        if made.boxes.len() < Self::FEW || !(size.is_finite() && size > 0.0) || u32::try_from(made.boxes.len()).is_err() {
            return made;
        }
        made.across = (wide.x / size) as usize + 1;
        made.squares.resize(made.across * ((wide.y / size) as usize + 1), Vec::new());
        for i in 0..made.boxes.len() {
            let held = made.boxes.get(i).map(|b| made.under(b.min, b.max)).unwrap_or_default();
            if held.len() > 64 {
                made.long.push(i as u32);
                continue;
            }
            for k in held {
                if let Some(q) = made.squares.get_mut(k) {
                    q.push(i as u32);
                }
            }
        }
        made
    }

    /// The squares under the box from `lo` to `hi`.
    fn under(&self, lo: Vec2, hi: Vec2) -> Vec<usize> {
        let up = self.squares.len() / self.across.max(1);
        let at = |v: f64, n: usize| (v / self.size).max(0.0).min((n - 1) as f64) as usize;
        if up == 0 {
            return Vec::new();
        }
        let (x, y) = (at(lo.x - self.low.x, self.across)..=at(hi.x - self.low.x, self.across), at(lo.y - self.low.y, up)..=at(hi.y - self.low.y, up));
        y.flat_map(|j| x.clone().map(move |i| (i, j))).map(|(i, j)| j * self.across + i).collect()
    }

    /// The boxes within `by` of the box from `lo` to `hi`, in the order given.
    fn near(&self, lo: Vec2, hi: Vec2, by: f64) -> Vec<usize> {
        let near = |b: &Aabb2| !(lo.x > b.max.x + by || b.min.x > hi.x + by || lo.y > b.max.y + by || b.min.y > hi.y + by);
        if self.squares.is_empty() {
            return self.boxes.iter().enumerate().filter(|(_, b)| near(b)).map(|(i, _)| i).collect();
        }
        let more = Vec2::new(by, by);
        let held = self.under(lo - more, hi + more).into_iter().filter_map(|k| self.squares.get(k)).flatten().chain(&self.long);
        let mut out: Vec<usize> = held.map(|i| *i as usize).filter(|i| self.boxes.get(*i).is_some_and(near)).collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The boundary pieces `kept` as regions, when they close into loops that hold every one of
/// `sides` (the regions grown).
fn closed(kept: Vec<Seg2>, sides: &[&Seg2], joint: f64) -> Option<Vec<Region2>> {
    // Growing loosely, a piece no longer than a joint is one: the loops close over it. Only where
    // they don't is it kept as a piece.
    let sides_only: Vec<Seg2> = if joint > JOINT { kept.iter().filter(|s| s.length() > 0.9 * joint).copied().collect() } else { Vec::new() };
    let shut = if sides_only.is_empty() || sides_only.len() == kept.len() { None } else { join(sides_only, joint) };
    let shut = match shut {
        Some(loops) => loops,
        None => join(kept, joint)?,
    };
    let grown = regions_of(shut)?;
    // Whatever went wrong above, a growth that does not hold the regions it grew is never given:
    // the middle of every side must be inside it (a loop lost or nested wrongly leaves one out).
    let held: Vec<Places<'_>> = grown.iter().map(Places::new).collect();
    let holds = |p: Vec2| held.iter().map(|r| r.around(p)).sum::<i64>() != 0;
    sides.iter().all(|s| holds(s.mid())).then_some(grown)
}

/// The loops of `regions`, the region's inside on the left of each (`left`) or on its right.
fn wound(regions: &[Region2], left: bool) -> Vec<Loop2> {
    let turn = |l: &Loop2, ccw: bool| if (l.signed_area() > 0.0) == ccw { l.clone() } else { l.reversed() };
    regions.iter().flat_map(|r| std::iter::once(turn(&r.outer, left)).chain(r.holes.iter().map(move |h| turn(h, !left)))).collect()
}

/// The box round a loop's sides.
fn bounds_of(lp: &Loop2) -> Option<(Vec2, Vec2)> {
    lp.segs
        .iter()
        .map(|s| s.bounds())
        .map(|b| (b.min, b.max))
        .reduce(|(lo, hi), (a, b)| (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y))))
}

/// The curves the grown boundary of `lp` is made of: each side moved `d` to its right, and a
/// round corner at each joint that turns left or doubles back.
fn curves_of(lp: &Loop2, d: f64, near: Near, out: &mut Vec<Seg2>, tangent: &mut Vec<[usize; 2]>) -> Option<()> {
    let n = lp.segs.len();
    // Where each side's moved curve and each joint's round corner are in `out`, if made.
    let mut moved_at = vec![usize::MAX; n];
    let mut corner_at = vec![usize::MAX; n];
    for (i, s) in lp.segs.iter().enumerate() {
        match *s {
            Seg2::Line { a, b } => {
                let right = -(b - a).normalized()?.perp() * d;
                moved_at[i] = out.len();
                out.push(Seg2::Line { a: a + right, b: b + right });
            }
            Seg2::Arc { center, radius, start, sweep } => {
                let moved = radius + sweep.signum() * d;
                // An arc turning right with a radius under the distance closes up: nothing of it
                // is left on the boundary.
                if moved > near.joint {
                    moved_at[i] = out.len();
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
        let mut turn = t0.cross(t1).atan2(t0.dot(t1));
        if !turn.is_finite() {
            return None;
        }
        // The side after runs back along this one: the point of a sickle, where an arc touches
        // the line it ends on. Which way it turned is lost in the rounding, and needn't be known:
        // the half circle about the point is the round end of a point of material, and round a
        // slot's end it lies inside the region or nearer the sides, where none of it is kept.
        if turn < -(std::f64::consts::PI - 1e-6) {
            turn += std::f64::consts::TAU;
        }
        if turn <= 1e-12 {
            continue;
        }
        let corner = s.end();
        let from = (-t0.perp()).angle();
        if turn < MIN_SWEEP {
            let (a, b) = (corner + Vec2::from_angle(from) * d, corner + Vec2::from_angle(from + turn) * d);
            if a.dist(b) > near.short {
                out.push(Seg2::Line { a, b });
            }
        } else {
            corner_at[i] = out.len();
            out.push(Seg2::Arc { center: corner, radius: d, start: from, sweep: turn });
        }
    }
    // Where two sides turn right by a hair, their moved curves run past each other by a sliver
    // that lies too little inside the growth to be told from its boundary: both are ended at
    // their crossing here.
    if near.joint > JOINT {
        for i in 0..n {
            // The next side left: a round turning right that closed up lies between by a hair.
            let gone = (1..n).take_while(|k| moved_at.get((i + k) % n) == Some(&usize::MAX)).count();
            let (Some(&a), Some(&b)) = (moved_at.get(i), moved_at.get((i + 1 + gone) % n)) else { continue };
            let (Some(one), Some(two)) = (out.get(a).copied(), out.get(b).copied()) else { continue };
            let (t0, t1) = (one.end_tangent(), two.start_tangent());
            let turn = t0.cross(t1).atan2(t0.dot(t1));
            if a == b || !(turn < 0.0 && turn > -SLIGHT_TURN) || (0..=gone).any(|k| corner_at.get((i + k) % n) != Some(&usize::MAX)) {
                continue;
            }
            let end = one.end();
            let between: f64 = (1..=gone).filter_map(|k| lp.segs.get((i + k) % n)).map(|s| s.length()).sum();
            let reach = 2.0 * d * turn.abs() + near.joint + 2.0 * between;
            let x = crate::grow::curves_meet(&one, &two).into_iter().min_by(|p, q| p.dist(end).total_cmp(&q.dist(end)));
            if let Some(x) = x.filter(|x| x.dist(end) <= reach && x.dist(two.start()) <= reach)
                && let (Some(one), Some(two)) = (crate::grow::ending_at(&one, x), crate::grow::starting_at(&two, x))
            {
                (out[a], out[b]) = (one, two);
            }
        }
    }
    // A round corner leaves the moved side before it, and meets the one after it, going the same
    // way: the two touch there and nowhere else (a line or circle touching a circle has one
    // point in common with it).
    tangent.resize(out.len(), [usize::MAX; 2]);
    for i in 0..n {
        let c = corner_at[i];
        if c == usize::MAX {
            continue;
        }
        for (slot, side) in [moved_at[i], moved_at[(i + 1) % n]].into_iter().enumerate() {
            if side != usize::MAX
                && let (Some(a), Some(b)) = (tangent.get_mut(c), Some(side))
            {
                a[slot] = b;
            }
        }
        for side in [moved_at[i], moved_at[(i + 1) % n]] {
            if let Some(t) = tangent.get_mut(side)
                && let Some(free) = t.iter_mut().find(|v| **v == usize::MAX)
            {
                *free = c;
            }
        }
    }
    Some(())
}

/// A piece of one boundary whose middle is this near (mm) the other regions' boundary is not
/// surely inside or outside them: [`combine`] gives no answer there.
const SURELY_APART: f64 = 1e-5;

/// Most pairs of sides [`combine`] takes on.
const MAX_PAIRS: usize = 25_000_000;

/// `a` and `b` (each: outer loops counter-clockwise, holes clockwise, lines and arcs, none
/// overlapping another of its own) combined without the kernel: what both hold
/// ([`BoolOp::Intersect`]), what either holds ([`BoolOp::Union`]) or `a` less `b`
/// ([`BoolOp::Cut`]). The kernel's planar boolean takes from a few hundredths to a few tenths of
/// a second on outlines of a hundred sides, and a rest roughing level asks for a dozen.
///
/// Every side is cut where it meets a side of the other set; a piece is on the answer's boundary
/// by where its middle lies (shared: inside the other; either: outside the other; less: `a`'s
/// outside `b`, and `b`'s inside `a` turned round), and the pieces kept are joined end to start
/// and nested, as [`grow_any`] does. A stretch both boundaries run along ([`Along`]) is taken
/// once, from `a`: where both have their area on the same side of it, it bounds what is shared
/// and what is either; where they have it on opposite sides, it bounds `a` less `b`. No piece is
/// refitted.
///
/// `None`, and the caller asks the kernel, wherever that is not sure: a piece's middle within a
/// hair of the other boundary without running along it, pieces that do not close into
/// loops that nest, or areas that do not add up: what both hold and what either holds must
/// together be the two areas, and `a` less `b` with what both hold must be `a`'s. That last
/// check is made on every answer, so a crossing missed or a piece misplaced is never given;
/// and `a` less `b` is also shown to hold no piece of `b`'s boundary, so it shares no area with
/// `b` at all.
pub(crate) fn combine(a: &[Region2], b: &[Region2], op: BoolOp) -> Option<Vec<Region2>> {
    let mut sides = [0usize; 2];
    let mut along = 0.0;
    for (n, rs) in sides.iter_mut().zip([a, b]) {
        for r in rs {
            if r.outer.signed_area() <= 0.0 || r.holes.iter().any(|h| h.signed_area() >= 0.0) {
                return None;
            }
            for s in r.loops().flat_map(|l| &l.segs) {
                if !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. }) {
                    return None;
                }
                *n += 1;
                along += s.length();
            }
        }
    }
    if !along.is_finite() || sides[0].saturating_mul(sides[1]) > MAX_PAIRS {
        return None;
    }
    if a.is_empty() || b.is_empty() {
        return Some(match op {
            BoolOp::Union if a.is_empty() => b.to_vec(),
            BoolOp::Union | BoolOp::Cut => a.to_vec(),
            BoolOp::Intersect => Vec::new(),
        });
    }
    let shared = combined(a, b, BoolOp::Intersect)?;
    // Joints are within JOINT of each other, so an area is right to about that along the boundary.
    let slack = 1e-5 * (1.0 + along);
    let (area_a, area_b) = (area_of(a), area_of(b));
    match op {
        BoolOp::Cut => {
            let less = combined(a, b, BoolOp::Cut)?;
            if (area_of(&less) + area_of(&shared) - area_a).abs() > slack {
                return None;
            }
            // What is left may be where a tool goes without cutting (the air beside the stock,
            // less what it must stay out of), so that it holds nothing of `b` is not left to
            // the areas: no piece of `b`'s boundary may lie inside it. Its own boundary is made
            // of pieces of `a` outside `b` and pieces of `b`, so with that it shares no area
            // with `b`, however small.
            let mut of_b = Vec::new();
            pieces_by_side(b, a, true, false, None, &mut of_b)?;
            pieces_by_side(b, a, false, false, None, &mut of_b)?;
            let sides: Vec<&Seg2> = less.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).collect();
            let boxes = Boxes::new(sides.iter().map(|s| s.bounds()).collect());
            let within = |m: Vec2| {
                let near = boxes.near(m, m, SURELY_APART).into_iter().any(|i| sides.get(i).is_some_and(|s| s.distance_to(m) < SURELY_APART));
                !near && less.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, m)).sum::<i64>() != 0
            };
            (!of_b.iter().any(|piece| within(piece.seg.mid()))).then_some(less)
        }
        BoolOp::Union | BoolOp::Intersect => {
            let either = combined(a, b, BoolOp::Union)?;
            if (area_of(&shared) + area_of(&either) - area_a - area_b).abs() > slack {
                return None;
            }
            Some(if op == BoolOp::Union { either } else { shared })
        }
    }
}

/// How far apart (mm) two sides that run along each other may stand and still be one side seen
/// from both regions.
const SAME_SIDE: f64 = 1e-5;

/// `a` and `b` as one region, where they share no area but lie side by side: a floor and the band
/// cut next to it. The stretches of boundary they share go, and the rest is joined up as it
/// stands, so only the sides about `b` are looked at however large `a` is.
///
/// `None`, and the caller asks the kernel, wherever that is not sure: sides that cross, a place
/// where the two only touch at a point, one lying inside the other, or ends that do not join.
pub(crate) fn beside(a: &[Region2], b: &[Region2]) -> Option<Vec<Region2>> {
    if a.is_empty() || b.is_empty() {
        return Some(if a.is_empty() { b.to_vec() } else { a.to_vec() });
    }
    let mut along = 0.0_f64;
    for r in a.iter().chain(b) {
        if r.outer.signed_area() <= 0.0 || r.holes.iter().any(|h| h.signed_area() >= 0.0) {
            return None;
        }
        for s in r.loops().flat_map(|l| &l.segs) {
            if !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. }) {
                return None;
            }
            along += s.length();
        }
    }
    if !along.is_finite() {
        return None;
    }
    let sides = |rs: &[Region2]| -> Vec<Seg2> { rs.iter().flat_map(|r| r.loops()).flat_map(|l| l.segs.iter().copied()).collect() };
    let of_b = sides(b);
    let mut reach = of_b.first()?.bounds();
    for s in &of_b {
        let q = s.bounds();
        reach.min = Vec2::new(reach.min.x.min(q.min.x), reach.min.y.min(q.min.y));
        reach.max = Vec2::new(reach.max.x.max(q.max.x), reach.max.y.max(q.max.y));
    }
    // The sides of `a` nowhere near `b` stay as they are.
    let (near, mut kept): (Vec<Seg2>, Vec<Seg2>) = sides(a).into_iter().partition(|s| boxes_meet(&s.bounds(), &reach));
    if near.len().saturating_mul(of_b.len()) > MAX_PAIRS {
        return None;
    }
    let mut from_a = cut_at_ends(&near, &of_b)?;
    let mut from_b = cut_at_ends(&of_b, &near)?;
    // A stretch both have, each going its own way along it, is inside the two together.
    let mut gone = vec![false; from_b.len()];
    from_a.retain(|p| {
        let (start, end, mid) = (p.start(), p.end(), p.mid());
        let twin = from_b
            .iter()
            .zip(&gone)
            .position(|(q, gone)| !gone && q.start().dist(end) <= SAME_SIDE && q.end().dist(start) <= SAME_SIDE && q.distance_to(mid) <= SAME_SIDE);
        if let Some(j) = twin {
            gone[j] = true;
        }
        twin.is_none()
    });
    let mut left = gone.iter();
    from_b.retain(|_| !left.next().copied().unwrap_or(false));
    // What is left may meet at ends only.
    for p in &from_a {
        let q = p.bounds();
        for o in from_b.iter().filter(|o| boxes_meet(&o.bounds(), &q)) {
            for m in seg_meets_seg(p, o) {
                let at_end = |s: &Seg2| s.start().dist(m) <= SAME_SIDE || s.end().dist(m) <= SAME_SIDE;
                if !(at_end(p) && at_end(o)) {
                    return None;
                }
            }
        }
    }
    // With nothing crossing, neither may hold the other: on each loop one place off the other's
    // boundary tells for all of it.
    let held = |loops_of: &[Region2], by: &[Region2]| {
        loops_of.iter().flat_map(|r| r.loops()).any(|l| {
            let off = l
                .segs
                .iter()
                .map(|s| s.mid())
                .find(|m| by.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).all(|s| s.distance_to(*m) > SAME_SIDE));
            off.is_some_and(|m| by.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, m)).sum::<i64>() != 0)
        })
    };
    if held(b, a) || held(a, b) {
        return None;
    }
    kept.append(&mut from_a);
    kept.append(&mut from_b);
    // Whole sides again where the cut stretches run on in one line or arc, as the kernel gives.
    let whole = |l: Loop2| Loop2 { segs: crate::adaptive::merge_runs(&l.segs, true) };
    let one = regions_of(join(kept, JOINT)?.into_iter().map(whole).collect())?;
    // Tells that no stretch was lost or joined wrongly; an overlap it cannot tell (the crossings,
    // `held` and the one way to join do).
    let slack = 1e-5 * (1.0 + along);
    ((area_of(&one) - area_of(a) - area_of(b)).abs() <= slack).then_some(one)
}

fn boxes_meet(a: &solidcraft_math::Aabb2, b: &solidcraft_math::Aabb2) -> bool {
    !(a.min.x > b.max.x + SURELY_APART || b.min.x > a.max.x + SURELY_APART || a.min.y > b.max.y + SURELY_APART || b.min.y > a.max.y + SURELY_APART)
}

/// `of` cut where an end of one of `others` lies on it.
fn cut_at_ends(of: &[Seg2], others: &[Seg2]) -> Option<Vec<Seg2>> {
    let ends: Vec<Vec2> = others.iter().flat_map(|s| [s.start(), s.end()]).collect();
    let mut out = Vec::with_capacity(of.len());
    for s in of {
        let len = s.length();
        if len <= SHORT {
            return None;
        }
        let b = s.bounds();
        let mut cuts = vec![0.0, 1.0];
        for p in &ends {
            let by = b.min.x - p.x > JOINT || p.x - b.max.x > JOINT || b.min.y - p.y > JOINT || p.y - b.max.y > JOINT;
            if by || p.dist(s.start()) <= SAME_SIDE || p.dist(s.end()) <= SAME_SIDE || s.distance_to(*p) > JOINT {
                continue;
            }
            cuts.push(s.closest_param(*p));
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|b, a| (*b - *a) * len <= SAME_SIDE);
        if cuts.len() == 2 {
            out.push(*s);
        } else {
            out.extend(cuts.windows(2).map(|w| s.part(w[0], w[1])));
        }
    }
    Some(out)
}

fn area_of(regions: &[Region2]) -> f64 {
    regions.iter().map(|r| r.outer.signed_area() + r.holes.iter().map(|h| h.signed_area()).sum::<f64>()).sum()
}

/// [`combine`] before its areas are checked.
fn combined(a: &[Region2], b: &[Region2], op: BoolOp) -> Option<Vec<Region2>> {
    let mut kept = Vec::new();
    match op {
        BoolOp::Intersect => {
            pieces_by_side(a, b, true, false, Some(Along::Same), &mut kept)?;
            pieces_by_side(b, a, true, false, None, &mut kept)?;
        }
        BoolOp::Union => {
            pieces_by_side(a, b, false, false, Some(Along::Same), &mut kept)?;
            pieces_by_side(b, a, false, false, None, &mut kept)?;
        }
        BoolOp::Cut => {
            pieces_by_side(a, b, false, false, Some(Along::Opposite), &mut kept)?;
            pieces_by_side(b, a, true, true, None, &mut kept)?;
        }
    }
    if kept.is_empty() {
        return Some(Vec::new());
    }
    let pieces: Vec<Seg2> = kept.iter().map(|k| k.seg).collect();
    let loops = join_order(&pieces, JOINT, true)?;
    regions_of(loops.into_iter().map(|of| tidied(of.into_iter().filter_map(|i| kept.get(i).copied()).collect())).collect::<Option<Vec<_>>>()?)
}

/// A piece of a side, and that side: its place in memory, only to tell one side from another.
#[derive(Clone, Copy)]
struct Piece {
    seg: Seg2,
    side: *const Seg2,
}

/// The shortest side (mm) [`combine`] hands back: the kernel refuses an outline with one as short
/// as its own tolerance.
const SHORTEST: f64 = 1e-5;

/// `pieces`, end to start round a loop, as that loop: neighbors cut from one side are that side
/// again, as in the kernel's answer, and corners the regions had stay (where two sides on one line
/// meet is where a front's new stretch starts beside its old one). A side shorter than
/// [`SHORTEST`] goes, a neighbor running on to where it ended.
fn tidied(pieces: Vec<Piece>) -> Option<Loop2> {
    let whole = |a: &Piece, b: &Piece| if std::ptr::eq(a.side, b.side) { crate::adaptive::join(&a.seg, &b.seg) } else { None };
    let mut segs: Vec<Piece> = Vec::with_capacity(pieces.len());
    for p in pieces {
        match segs.last_mut() {
            Some(last) if let Some(seg) = whole(last, &p) => last.seg = seg,
            _ => segs.push(p),
        }
    }
    if segs.len() > 1
        && let (Some(last), Some(first)) = (segs.last().copied(), segs.first_mut())
        && let Some(seg) = whole(&last, first)
    {
        first.seg = seg;
        segs.pop();
    }
    let mut segs: Vec<Seg2> = segs.into_iter().map(|p| p.seg).collect();
    while let Some(i) = segs.iter().position(|s| s.length() < SHORTEST) {
        let n = segs.len();
        if n < 2 {
            return None;
        }
        let (before, after) = ((i + n - 1) % n, (i + 1) % n);
        let (from, to) = (segs[i].start(), segs[i].end());
        if n > 2 && matches!(segs[after], Seg2::Line { .. }) && !matches!(segs[before], Seg2::Line { .. }) {
            segs[after] = between(&segs[after], from, segs[after].end())?;
        } else {
            segs[before] = between(&segs[before], segs[before].start(), to)?;
        }
        segs.remove(i);
    }
    Some(Loop2 { segs })
}

/// `s` from `from` to `to`, both a hair from its own ends: an arc keeps its sweep, and one whose
/// ends come together is the whole circle.
fn between(s: &Seg2, from: Vec2, to: Vec2) -> Option<Seg2> {
    match *s {
        Seg2::Line { .. } => Some(Seg2::Line { a: from, b: to }),
        Seg2::Arc { center, radius, start, sweep } if from.dist(to) < SHORTEST => {
            (sweep.abs() > std::f64::consts::PI).then_some(Seg2::Arc { center, radius, start, sweep: std::f64::consts::TAU.copysign(sweep) })
        }
        Seg2::Arc { sweep, .. } => {
            let (chord, half) = (to - from, sweep / 2.0);
            let center = from.lerp(to, 0.5) + chord.perp() * (0.5 * half.det_cos() / half.det_sin());
            let arm = from - center;
            Some(Seg2::Arc { center, radius: arm.length(), start: arm.angle(), sweep })
        }
        _ => None,
    }
}

/// Which way a piece of one boundary runs along a side of the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Along {
    /// The same way: both have their area on the same side of it.
    Same,
    /// Against it: their areas lie on opposite sides of it.
    Opposite,
}

/// How `piece` runs along `side`: every place on it within [`JOINT`] of `side`. `None` when it
/// does not.
fn runs_along(piece: &Seg2, side: &Seg2) -> Option<Along> {
    let at = |t: f64| piece.point_at(t);
    if [0.0, 0.25, 0.5, 0.75, 1.0].iter().any(|&t| side.distance_to(at(t)) > JOINT) {
        return None;
    }
    let on = side.closest_param(at(0.55)) - side.closest_param(at(0.45));
    if on == 0.0 || !on.is_finite() {
        return None;
    }
    // Over half of the side away is a step across a circle's own start.
    Some(if (on > 0.0) == (on.abs() < 0.5) { Along::Same } else { Along::Opposite })
}

/// The sides of `of` cut where they meet `other`'s, and the pieces whose middle is inside
/// `other` (`inside`) or outside it kept, turned round when `turned`. A piece that runs along a
/// side of `other` ([`runs_along`]) is kept when it runs `shared` way. `None` where a middle is
/// within [`SURELY_APART`] of `other`'s boundary and the piece does not run along just one side.
fn pieces_by_side(of: &[Region2], other: &[Region2], inside: bool, turned: bool, shared: Option<Along>, kept: &mut Vec<Piece>) -> Option<()> {
    let places: Vec<Places<'_>> = other.iter().map(Places::new).collect();
    let sides: Vec<&Seg2> = other.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).collect();
    let boxes = Boxes::new(sides.iter().map(|s| s.bounds()).collect());
    for c in of.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs) {
        let len = c.length();
        if !(len.is_finite() && len > SHORT) {
            return None;
        }
        let a = c.bounds();
        let near: Vec<&Seg2> = boxes.near(a.min, a.max, SURELY_APART).into_iter().filter_map(|i| sides.get(i)).copied().collect();
        let mut cuts = vec![0.0, 1.0];
        for other in &near {
            for p in seg_meets_seg(c, other) {
                let t = c.closest_param(p);
                if t.is_finite() && t * len > SHORT && (1.0 - t) * len > SHORT {
                    cuts.push(t);
                }
            }
        }
        // Where a side of the other runs along this one and ends, too: neither crosses there.
        for end in near.iter().flat_map(|s| [s.start(), s.end()]) {
            if c.distance_to(end) <= JOINT {
                let t = c.closest_param(end);
                if t.is_finite() && cuts.iter().all(|had| (had - t).abs() * len > JOINT) {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        // Two cuts within a joint of each other are one place: a crossing right at a corner.
        // The side's own two ends stay as they are.
        cuts.retain(|t| *t == 0.0 || *t == 1.0 || (t * len > JOINT && (1.0 - t) * len > JOINT));
        cuts.dedup_by(|b, a| (*b - *a) * len <= JOINT);
        if cuts.last() != Some(&1.0) {
            cuts.push(1.0);
        }
        for w in cuts.windows(2) {
            if (w[1] - w[0]) * len <= SHORT {
                continue;
            }
            let piece = if w[0] == 0.0 && w[1] == 1.0 { *c } else { c.part(w[0], w[1]) };
            let m = piece.mid();
            let close: Vec<&Seg2> = near.iter().filter(|s| s.distance_to(m) < SURELY_APART).copied().collect();
            // A short piece at a corner is near both its sides, and runs along one.
            let mut ways = close.iter().filter_map(|side| runs_along(&piece, side));
            match (ways.next(), ways.next()) {
                (Some(way), None) => {
                    if shared == Some(way) {
                        kept.push(Piece { seg: piece, side: c });
                    }
                    continue;
                }
                // Where an arc leaves a side at a tangent: the piece starts or ends on the side, and
                // its middle is far enough off it to tell, below, which way it leaves.
                (None, _)
                    if close.iter().all(|s| {
                        s.distance_to(m) > 0.1 * JOINT && [piece.start(), piece.end()].iter().any(|p| s.distance_to(*p) <= 0.01 * JOINT)
                    }) => {}
                _ => return None,
            }
            let around: i64 = places.iter().map(|r| r.around(m)).sum();
            match around {
                0 | 1 if (around == 1) == inside => kept.push(Piece { seg: if turned { piece.reversed() } else { piece }, side: c }),
                0 | 1 => {}
                _ => return None,
            }
        }
    }
    Some(())
}

/// The pieces joined end to start into closed loops: each piece's end must be the start of
/// exactly one other (or its own), else `None`.
fn join(pieces: Vec<Seg2>, joint: f64) -> Option<Vec<Loop2>> {
    let order = join_order(&pieces, joint, false)?;
    Some(order.into_iter().map(|of| Loop2 { segs: of.into_iter().filter_map(|i| pieces.get(i).copied()).collect() }).collect())
}

/// [`join`] as the order the pieces run in round each loop. Where several pieces start at one
/// place, the area touching itself there, `turning` goes on along the same part of the area.
fn join_order(pieces: &[Seg2], joint: f64, turning: bool) -> Option<Vec<Vec<usize>>> {
    let cell = 4.0 * joint;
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
        let mut found: Option<(usize, f64)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &j in starts.get(&(kx.saturating_add(dx), ky.saturating_add(dy))).map_or(&[][..], Vec::as_slice) {
                    if pieces[j].start().dist(end) <= joint {
                        // Beside a short piece both its ends are near: the piece starting right
                        // at this end is the next one. Two as near as each other are a doubt.
                        let off = pieces[j].start().dist(end);
                        match found {
                            None => found = Some((j, off)),
                            Some((_, had)) if joint > JOINT && off < 0.1 * had => found = Some((j, off)),
                            Some((_, had)) if joint > JOINT && had < 0.1 * off => {}
                            Some((had, had_off)) if turning => match sooner(s, &pieces[j], &pieces[had])? {
                                true => found = Some((j, off)),
                                false => found = Some((had, had_off)),
                            },
                            Some(_) => return None,
                        }
                    }
                }
            }
        }
        let (j, _) = found?;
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
            segs.push(i);
            i = next[i];
        }
        if i != first {
            return None;
        }
        loops.push(segs);
    }
    Some(loops)
}

/// Whether `a` is the next side round the area on `from`'s left, before `b`, both starting where
/// `from` ends: that area lies clockwise from the way back along `from` to the next side out.
/// `None` where they leave too near one way, or back along `from`.
fn sooner(from: &Seg2, a: &Seg2, b: &Seg2) -> Option<bool> {
    const ALIKE: f64 = 1e-4;
    let back = (from.end_tangent() * -1.0).angle();
    let turn = |s: &Seg2| (back - s.start_tangent().angle()).rem_euclid(std::f64::consts::TAU);
    let (ta, tb) = (turn(a), turn(b));
    let clear = |t: f64| t > ALIKE && t < std::f64::consts::TAU - ALIKE;
    (clear(ta) && clear(tb) && (ta - tb).abs() > ALIKE).then_some(ta < tb)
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

    /// How many of `n` points spread over the growth's box `got` places wrongly: in it when
    /// further than `d` from `regions`, or out of it when nearer (points within a millionth of
    /// the boundary are not counted).
    fn sampled_wrong(regions: &[Region2], got: &[Region2], d: f64, n: usize) -> usize {
        let sides: Vec<&Seg2> = regions.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).collect();
        let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for b in sides.iter().map(|s| s.bounds()) {
            lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
            hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
        }
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut wrong = 0;
        for k in 0..n {
            // Half the points anywhere in the box, half within two distances of a side.
            let p = if k % 2 == 0 {
                Vec2::new(lo.x - 2.0 * d + (hi.x - lo.x + 4.0 * d) * rnd(), lo.y - 2.0 * d + (hi.y - lo.y + 4.0 * d) * rnd())
            } else {
                let s = sides[(rnd() * sides.len() as f64) as usize % sides.len()];
                s.mid() + Vec2::from_angle(std::f64::consts::TAU * rnd()) * (2.0 * d * rnd())
            };
            let near = sides.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
            let inside: i64 = regions.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, p)).sum();
            if inside == 0 && (near - d).abs() < 1e-6 {
                continue;
            }
            let have: i64 = got.iter().flat_map(|r| r.loops()).map(|l| crate::grow::winding(l, p)).sum();
            if (have != 0) != (inside != 0 || near < d) {
                wrong += 1;
            }
        }
        wrong
    }

    /// The same region as the booleans' offset: neither holds area the other lacks.
    fn same_as_booleans(regions: &[Region2], d: f64) -> Vec<Region2> {
        let k = Solidcore;
        let quick = grow_any(regions, d, Stop::NEVER).expect("grown without booleans");
        let slow = offset_by_booleans(&k, regions, d, crate::Stop::NEVER).expect("grown by booleans");
        for (a, b, what) in [(&quick, &slow, "more"), (&slow, &quick, "less")] {
            let extra = k.region_boolean(a, b, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
            assert!(area(&extra) < 1e-6, "{what} than the booleans by {} mm2 at d {d}", area(&extra));
        }
        assert!((area(&quick) - area(&slow)).abs() < 1e-6, "{} against {}", area(&quick), area(&slow));
        quick
    }

    /// Shared, joined and less, against the kernel's booleans: the same regions on plates,
    /// discs, rings and stair-stepped outlines that cross each other.
    #[test]
    fn regions_combined_without_the_kernel_are_the_regions_its_booleans_give() {
        let k = Solidcore;
        let v = Vec2::new;
        let plate = |x0: f64, y0: f64, x1: f64, y1: f64, holes: Vec<Loop2>| Region2 { outer: rect(x0, y0, x1, y1), holes };
        let stairs = |x: f64, y: f64, n: usize, step: f64| {
            let mut pts = vec![v(x, y)];
            for i in 0..n {
                pts.push(v(x + step * (i + 1) as f64, y + step * i as f64));
                pts.push(v(x + step * (i + 1) as f64, y + step * (i + 1) as f64));
            }
            pts.push(v(x, y + step * n as f64));
            Region2 { outer: Loop2::polygon(&pts), holes: vec![] }
        };
        let disc = |x: f64, y: f64, r: f64| Region2 { outer: Loop2::circle(v(x, y), r), holes: vec![] };
        let sets: Vec<Vec<Region2>> = vec![
            vec![plate(0.0, 0.0, 60.0, 40.0, vec![Loop2::circle(v(20.0, 20.0), 6.0).reversed(), rect(35.0, 10.0, 50.0, 25.0).reversed()])],
            vec![plate(-7.3, 13.1, 28.4, 55.2, vec![])],
            vec![disc(31.7, 22.9, 17.3)],
            vec![disc(3.4, 2.7, 6.4), disc(55.2, 38.3, 9.9), plate(22.2, -5.5, 41.1, 4.4, vec![])],
            vec![stairs(-3.3, -4.1, 23, 2.13)],
            vec![plate(10.7, 5.3, 52.9, 33.3, vec![rect(15.1, 9.9, 44.4, 28.8).reversed()])],
            vec![disc(80.0, 80.0, 3.0)],
        ];
        let mut answered = 0;
        for (i, a) in sets.iter().enumerate() {
            for (j, b) in sets.iter().enumerate() {
                if i == j {
                    continue;
                }
                for op in [BoolOp::Intersect, BoolOp::Union, BoolOp::Cut] {
                    let quick = combine(a, b, op).unwrap_or_else(|| panic!("sets {i} and {j} {op:?}"));
                    let slow = k.region_boolean(a, b, op, BOOLEAN_TOLERANCE).expect("boolean");
                    assert!((area(&quick) - area(&slow)).abs() < 1e-6, "sets {i} and {j} {op:?}: {} against {}", area(&quick), area(&slow));
                    if !quick.is_empty() && !slow.is_empty() {
                        for (x, y) in [(&quick, &slow), (&slow, &quick)] {
                            let extra = k.region_boolean(x, y, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
                            assert!(area(&extra) < 1e-6, "sets {i} and {j} {op:?}: {} mm2 apart", area(&extra));
                        }
                    }
                    answered += 1;
                }
            }
        }
        assert_eq!(answered, 7 * 6 * 3);
    }

    /// A floor and the band next to it joined without the kernel: the kernel's own union, for
    /// bands along a side, round a boss, filling a hole, closing a ring and touching two places.
    #[test]
    fn a_band_beside_a_floor_joins_as_the_kernel_joins_them() {
        let k = Solidcore;
        let v = Vec2::new;
        let plate = |x0: f64, y0: f64, x1: f64, y1: f64, holes: Vec<Loop2>| Region2 { outer: rect(x0, y0, x1, y1), holes };
        let circle = |x: f64, y: f64, r: f64| Loop2::circle(v(x, y), r);
        let ring = |x: f64, y: f64, r: f64, w: f64| Region2 { outer: circle(x, y, r + w), holes: vec![circle(x, y, r).reversed()] };
        let u = plate(0.0, 0.0, 30.0, 10.0, vec![]);
        let legs = vec![plate(0.0, 10.0, 8.0, 30.0, vec![]), plate(20.0, 10.0, 30.0, 30.0, vec![])];
        let floor = k.region_boolean(std::slice::from_ref(&u), &legs, BoolOp::Union, BOOLEAN_TOLERANCE).expect("floor");
        let cases: Vec<(&str, Vec<Region2>, Vec<Region2>, usize)> = vec![
            ("along part of a side", vec![plate(0.0, 0.0, 10.0, 10.0, vec![])], vec![plate(10.0, 2.0, 12.0, 8.0, vec![])], 0),
            ("along a whole side", vec![plate(0.0, 0.0, 10.0, 10.0, vec![])], vec![plate(10.0, 0.0, 12.0, 10.0, vec![])], 0),
            ("round a disc", vec![Region2 { outer: circle(5.0, 5.0, 4.0), holes: vec![] }], vec![ring(5.0, 5.0, 4.0, 1.5)], 0),
            ("round a boss", vec![plate(0.0, 0.0, 40.0, 40.0, vec![circle(20.0, 20.0, 9.0).reversed()])], vec![ring(20.0, 20.0, 7.0, 2.0)], 1),
            (
                "filling a hole",
                vec![plate(0.0, 0.0, 40.0, 40.0, vec![circle(20.0, 20.0, 9.0).reversed()])],
                vec![Region2 { outer: circle(20.0, 20.0, 9.0), holes: vec![] }],
                0,
            ),
            ("closing a ring", floor.clone(), vec![plate(8.0, 20.0, 20.0, 30.0, vec![])], 1),
            ("in the bay of a U", floor, vec![plate(8.0, 10.0, 20.0, 14.0, vec![])], 0),
        ];
        for (what, a, b, holes) in cases {
            let quick = beside(&a, &b).unwrap_or_else(|| panic!("{what}: not joined"));
            assert_eq!((quick.len(), quick[0].holes.len()), (1, holes), "{what}");
            let slow = k.region_boolean(&a, &b, BoolOp::Union, BOOLEAN_TOLERANCE).expect("union");
            let sides = |r: &[Region2]| r.iter().flat_map(|r| r.loops()).map(|l| l.segs.len()).sum::<usize>();
            assert!(sides(&quick) <= sides(&slow), "{what}: {} sides for {}", sides(&quick), sides(&slow));
            for (x, y) in [(&quick, &slow), (&slow, &quick)] {
                let extra = k.region_boolean(x, y, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
                assert!(area(&extra) < 1e-6, "{what}: {} mm2 apart", area(&extra));
            }
        }
    }

    /// Regions that overlap, cross, lie one in the other, or only touch at a corner are left to
    /// the kernel; two standing apart are both kept.
    #[test]
    fn a_band_that_is_not_beside_the_floor_is_left_to_the_kernel() {
        let plate = |x0: f64, y0: f64, x1: f64, y1: f64| vec![Region2 { outer: rect(x0, y0, x1, y1), holes: vec![] }];
        let a = plate(0.0, 0.0, 10.0, 10.0);
        // A plate whose loop starts with its right-hand side.
        let first_side = |right: f64, y0: f64, left: f64, y1: f64| {
            let v = Vec2::new;
            vec![Region2 { outer: Loop2::polygon(&[v(right, y0), v(right, y1), v(left, y1), v(left, y0)]), holes: vec![] }]
        };
        for (what, b) in [
            ("crossing", plate(5.0, 5.0, 20.0, 8.0)),
            ("inside", plate(2.0, 2.0, 4.0, 4.0)),
            ("inside along a side", plate(6.0, 2.0, 10.0, 4.0)),
            ("inside along a side, that side first", first_side(10.0, 2.0, 6.0, 4.0)),
            ("inside with two sides along, one of them first", first_side(10.0, 0.0, 6.0, 4.0)),
            ("the same", a.clone()),
            ("round it", plate(-5.0, -5.0, 20.0, 20.0)),
            ("a hair over the side", plate(9.999, 2.0, 12.0, 8.0)),
            ("corner to corner", plate(10.0, 10.0, 12.0, 12.0)),
        ] {
            assert!(beside(&a, &b).is_none(), "{what}");
            assert!(beside(&b, &a).is_none(), "{what}, the other way");
        }
        let apart = beside(&a, &plate(12.0, 0.0, 14.0, 10.0)).expect("apart");
        assert_eq!(apart.len(), 2);
    }

    /// Regions with sides along each other, all or part of the way, are combined as the kernel
    /// combines them: side by side, one in the other's corner, a hole filled, the same twice,
    /// half a ring.
    #[test]
    fn regions_with_sides_along_each_other_are_combined_as_the_kernel_combines_them() {
        let k = Solidcore;
        let v = Vec2::new;
        let plate = |x0: f64, y0: f64, x1: f64, y1: f64, holes: Vec<Loop2>| vec![Region2 { outer: rect(x0, y0, x1, y1), holes }];
        let circle = |r: f64| Loop2::circle(v(20.0, 20.0), r);
        let ring = |r0: f64, r1: f64| vec![Region2 { outer: circle(r1), holes: vec![circle(r0).reversed()] }];
        let whole = plate(0.0, 0.0, 40.0, 40.0, vec![]);
        let pocketed = plate(0.0, 0.0, 40.0, 40.0, vec![circle(9.0).reversed()]);
        let half = k.region_boolean(&ring(5.0, 12.0), &plate(20.0, 0.0, 40.0, 40.0, vec![]), BoolOp::Intersect, BOOLEAN_TOLERANCE).expect("half");
        let turned = vec![Region2 { outer: Loop2::circle_from(v(20.0, 20.0), 9.0, 2.0), holes: vec![] }];
        let cases: Vec<(&str, Vec<Region2>, Vec<Region2>)> = vec![
            ("side by side", whole.clone(), plate(40.0, 5.0, 60.0, 15.0, vec![])),
            ("a whole side", whole.clone(), plate(40.0, 0.0, 60.0, 40.0, vec![])),
            ("overlapping, two sides along", whole.clone(), plate(25.0, 0.0, 60.0, 40.0, vec![])),
            ("in a corner", whole.clone(), plate(25.0, 25.0, 40.0, 40.0, vec![])),
            ("over a corner", whole, plate(25.0, -10.0, 40.0, 17.0, vec![])),
            ("the same", pocketed.clone(), pocketed.clone()),
            ("a hole filled", pocketed.clone(), vec![Region2 { outer: circle(9.0), holes: vec![] }]),
            ("a hole filled, its circle starting elsewhere", pocketed.clone(), turned),
            ("a ring in a hole", pocketed.clone(), ring(6.0, 9.0)),
            ("a ring round a hole", pocketed.clone(), ring(9.0, 12.0)),
            ("half a ring", ring(5.0, 12.0), half.clone()),
            ("half a ring over a hole", pocketed, half),
        ];
        for (what, a, b) in cases {
            for (a, b) in [(&a, &b), (&b, &a)] {
                for op in [BoolOp::Intersect, BoolOp::Union, BoolOp::Cut] {
                    let quick = combine(a, b, op).unwrap_or_else(|| panic!("{what} {op:?}: not combined"));
                    let slow = k.region_boolean(a, b, op, BOOLEAN_TOLERANCE).expect("boolean");
                    assert!((area(&quick) - area(&slow)).abs() < 1e-6, "{what} {op:?}: {} against {}", area(&quick), area(&slow));
                    if !quick.is_empty() && !slow.is_empty() {
                        for (x, y) in [(&quick, &slow), (&slow, &quick)] {
                            let extra = k.region_boolean(x, y, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
                            assert!(area(&extra) < 1e-6, "{what} {op:?}: {} mm2 apart", area(&extra));
                        }
                    }
                }
            }
        }
    }

    /// Sides a few millionths of a millimetre long came of corners that miss each other by a hair:
    /// the kernel refuses an outline with one, and 3D Adaptive then cut the level in passes half as
    /// wide (2026-12-23).
    #[test]
    fn a_combined_outline_has_no_side_too_short_for_the_kernel() {
        let a = [Region2 { outer: rect(0.0, 0.0, 100.0, 50.0), holes: vec![] }];
        for off in [2e-6, 5e-6, 9e-6] {
            // Its corner a hair past `a`'s side, and a hair short of it.
            for x in [100.0 + off, 100.0 - off] {
                let step = Loop2::polygon(&[
                    Vec2::new(60.0, -10.0),
                    Vec2::new(130.0, -10.0),
                    Vec2::new(130.0, 20.0),
                    Vec2::new(x, 20.0),
                    Vec2::new(x, 70.0),
                    Vec2::new(60.0, 70.0),
                ]);
                let b = [Region2 { outer: step, holes: vec![] }];
                for op in [BoolOp::Union, BoolOp::Intersect, BoolOp::Cut] {
                    let Some(got) = combine(&a, &b, op) else { continue };
                    let want = Solidcore.region_boolean(&a, &b, op, BOOLEAN_TOLERANCE).expect("kernel");
                    assert!((area(&got) - area(&want)).abs() < 1e-2, "{op:?} {x}: {} for {}", area(&got), area(&want));
                    let short = got.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).map(|s| s.length()).fold(f64::INFINITY, f64::min);
                    assert!(short >= SHORTEST, "{op:?} {x}: a side {short} long");
                    Solidcore.region_boolean(&got, &a, BoolOp::Union, BOOLEAN_TOLERANCE).expect("an outline the kernel takes");
                }
            }
        }
    }

    /// Sides a hair apart, a shared corner, regions that touch at one place and a loop the wrong
    /// way round are left to the kernel.
    #[test]
    fn what_cannot_be_combined_surely_is_none() {
        let plate = |x0: f64, y0: f64, x1: f64, y1: f64| vec![Region2 { outer: rect(x0, y0, x1, y1), holes: vec![] }];
        let a = plate(0.0, 0.0, 10.0, 10.0);
        for op in [BoolOp::Intersect, BoolOp::Union, BoolOp::Cut] {
            assert!(combine(&a, &plate(10.000_005, 2.0, 20.0, 8.0), op).is_none(), "sides a hair apart {op:?}");
            // A shared corner, and a disc touching a side from inside: the parts meet at one place,
            // each going on along itself, and the kernel takes the outline.
            let touching = vec![Region2 { outer: Loop2::circle(Vec2::new(3.0, 5.0), 3.0), holes: vec![] }];
            for (b, name) in [(plate(10.0, 10.0, 20.0, 20.0), "a shared corner"), (touching, "a disc touching a side")] {
                let got = combine(&a, &b, op);
                let want = Solidcore.region_boolean(&a, &b, op, BOOLEAN_TOLERANCE).expect("kernel");
                println!("{name} {op:?}: {:?} for {}", got.as_ref().map(|r| (area(r), r.len())), area(&want));
                if let Some(got) = got {
                    assert!((area(&got) - area(&want)).abs() < 1e-6, "{name} {op:?}");
                    let far = plate(-50.0, -50.0, 50.0, 4.0);
                    let cut = |of: &[Region2]| {
                        area(&Solidcore.region_boolean(of, &far, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("an outline the kernel takes"))
                    };
                    assert!((cut(&got) - cut(&want)).abs() < 1e-6, "{name} {op:?} cut again");
                }
            }
            let wrong = vec![Region2 { outer: rect(2.0, 2.0, 20.0, 8.0).reversed(), holes: vec![] }];
            assert!(combine(&a, &wrong, op).is_none(), "a loop the wrong way round {op:?}");
            assert_eq!(combine(&a, &[], op).map(|r| area(&r)), Some(if op == BoolOp::Intersect { 0.0 } else { 100.0 }));
        }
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
        let mut against_booleans = 0;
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
                let Some(got) = grow_any(&regions, d, Stop::NEVER) else { continue };
                grown_ones += 1;
                // One shape in four is also held against the booleans' growth, area for area.
                if shape % 4 == 0 && d < 4.0 {
                    let k = Solidcore;
                    if let Ok(slow) = offset_by_booleans(&k, &regions, d, crate::Stop::NEVER) {
                        for (a, b, what) in [(&got, &slow, "more"), (&slow, &got, "less")] {
                            let extra = k.region_boolean(a, b, BoolOp::Cut, BOOLEAN_TOLERANCE).expect("difference");
                            assert!(area(&extra) < 1e-6, "shape {shape} d {d}: {what} than the booleans by {} mm2", area(&extra));
                        }
                        against_booleans += 1;
                    }
                }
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
        assert!(against_booleans >= 20, "only {against_booleans} held against the booleans");
    }

    /// A thin strip of material left along a wall (from a rest roughing level of a plate): where
    /// a short side joins two long ones, each round corner touches the moved side it joins, and
    /// that touch is no crossing. The booleans refuse this one, so it is held to the distance.
    #[test]
    fn a_round_corner_touching_its_side_is_not_cut_there() {
        // (arc?, then a line's two ends, or an arc's centre, radius, start and sweep).
        let rows: [(bool, f64, f64, f64, f64, f64); 35] = [
            (true, 145.77672821505564, 79.29792672314458, 124.13145348028547, std::f64::consts::PI, 0.0013528140503984432),
            (false, 21.645388321602738, 79.13000000000066, 153.03216103688553, 79.13, 0.0),
            (false, 153.03216103688553, 79.13, 153.89199524226262, 78.87204973838686, 0.0),
            (true, 153.04834657338392, 76.05988750879112, 2.9359835629760753, 1.279339532317037, -0.18696078375370503),
            (false, 154.40000000000003, 78.66623217064661, 154.40000000000003, 103.6, 0.0),
            (false, 154.40000000000003, 103.6, 4.417953995975296, 103.6, 0.0),
            (true, 150.51541595458988, 99.71553484398646, 146.14909325855265, 3.115010739419601, 0.03958263771577242),
            (true, 6.86934173369184, 97.84792672314465, 2.4908787382239552, -3.1285919300442133, 0.16599420496328587),
            (true, 6.256647762713543, 97.73707116589452, 1.8682369016546545, -2.9625977250809274, 0.069697624795793),
            (true, 5.653110882324835, 97.58380316001008, 1.245542877580931, -2.8929001002851344, 0.2849404658218839),
            (true, 5.116948708785738, 97.26703443302739, 0.6227971006154007, -2.6079596344632505, 0.015533129243785472),
            (true, 2.3771610368855134, 99.22292672314458, 3.175, -0.8015255563237853, 0.03488842451612706),
            (true, 3.3771610368855134, 99.92292672314458, 3.175, -1.1535035930037125, 0.21508231911450612),
            (true, 3.8771610368855134, 100.22292672314458, 3.175, -1.1223323791594286, 0.1398526465560543),
            (true, 5.177161036885513, 100.72292672314458, 3.175, -1.4247652533499815, 0.2921808919922862),
            (false, 6.524380395416261, 97.84792672314458, 145.82994167835528, 97.84792672314435, 0.0),
            (true, 147.17716103688554, 100.72292672314458, 3.175, -2.0090082922319263, 0.29218089199210645),
            (true, 148.47716103688552, 100.22292672314458, 3.175, -2.159112920986412, 0.13985264655604793),
            (true, 148.97716103688552, 99.92292672314458, 3.175, -2.2031713797005894, 0.22289439852795143),
            (true, 149.77716103688553, 99.42292672314458, 3.175, -2.2785143031042696, 0.03390664018934206),
            (true, 150.27716103688553, 98.92292672314458, 3.175, -2.467781317469768, 0.033906640189354006),
            (true, 150.77716103688553, 98.12292672314459, 3.175, -2.732111999212046, 0.22289439852792217),
            (true, 151.0771610368855, 97.62292672314459, 3.175, -2.69312870595435, 0.13985264655608443),
            (true, 151.5771610368855, 96.32292672314459, 3.175, -2.995561580144869, 0.292180891992278),
            (false, 148.7021610368855, 94.97570736461384, 148.7021610368855, 82.17014608167534, 0.0),
            (true, 151.5771610368855, 80.82292672314459, 3.175, 2.703380688152591, 0.2921808919922926),
            (true, 151.0771610368855, 79.52292672314458, 3.175, 2.553276059398274, 0.13985264655607169),
            (true, 150.77716103688553, 79.02292672314458, 3.175, 2.5092176006841203, 0.10118333878162389),
            (true, 150.5771610368855, 78.72292672314458, 3.175, 2.49677916061863, 0.15314486897552493),
            (true, 149.27716103688553, 77.42292672314458, 3.175, 2.062464950790549, 0.1531448689754698),
            (true, 148.97716103688552, 77.22292672314458, 3.175, 2.1019880409188896, 0.10118333878169963),
            (true, 148.47716103688552, 76.92292672314458, 3.175, 2.0192602744303643, 0.016950158903197638),
            (true, 147.97716103688552, 76.72292672314458, 3.175, 1.8663949744809696, 0.1981325930088534),
            (true, 147.17716103688554, 76.42292672314458, 3.175, 1.7946064266411261, 0.21440186559096852),
            (false, 145.8299416783548, 79.29792672314458, 21.64527473477017, 79.2979267231446, 0.0),
        ];
        let segs = rows
            .iter()
            .map(|&(arc, a, b, c, d, e)| {
                if arc {
                    Seg2::Arc { center: Vec2::new(a, b), radius: c, start: d, sweep: e }
                } else {
                    Seg2::Line { a: Vec2::new(a, b), b: Vec2::new(c, d) }
                }
            })
            .collect();
        let strip = [Region2 { outer: Loop2 { segs }, holes: Vec::new() }];
        assert!(crate::geom2::check_regions(&strip).is_ok());
        for d in [0.6228480003062771, 0.3, 1.0] {
            let got = grow_any(&strip, d, Stop::NEVER).expect("grown without booleans");
            assert_eq!(sampled_wrong(&strip, &got, d, 20_000), 0, "at d {d}");
        }
    }

    /// What is not regions of lines and arcs the right way round, or no distance, is left alone.
    #[test]
    fn what_it_cannot_grow_is_none() {
        let sq = Region2 { outer: rect(0.0, 0.0, 10.0, 10.0), holes: Vec::new() };
        assert!(grow_any(std::slice::from_ref(&sq), 0.0, Stop::NEVER).is_none());
        assert!(grow_any(std::slice::from_ref(&sq), f64::NAN, Stop::NEVER).is_none());
        assert!(grow_any(&[], 1.0, Stop::NEVER).is_none());
        let inside_out = Region2 { outer: rect(0.0, 0.0, 10.0, 10.0).reversed(), holes: Vec::new() };
        assert!(grow_any(&[inside_out], 1.0, Stop::NEVER).is_none());
    }

    /// Two adaptive fronts from the sample plate's rest roughing (2026-12-10) that the booleans
    /// took 0.8 s each over: a side a few thousandths of a mm long beside long arcs, whose moved
    /// curve ends a hair (under a hundred-thousandth of a mm) inside its neighbor's growth. Such a
    /// piece is tried left out and then kept; the growth is given when it closes and holds.
    #[test]
    fn a_piece_a_hair_inside_its_neighbors_growth_does_not_stop_the_quick_way() {
        #[rustfmt::skip]
        let cases: Vec<(f64, Vec<Region2>)> = vec![
            (0.6106524041430959, vec![Region2 { outer: Loop2 { segs: vec![Seg2::Arc { center: Vec2 { x: 76.2, y: 101.1101903944102 }, radius: 71.36249903598564, start: 3.106695963442017, sweep: 0.07489012497542591 }, Seg2::Arc { center: Vec2 { x: 6.723838011482229, y: 98.33011766098473 }, radius: 1.830737307564732, start: -3.1015992187621544, sweep: 0.16950077933558694 }, Seg2::Arc { center: Vec2 { x: 6.127136639275168, y: 98.20325075189055 }, radius: 1.2206981774944552, start: -2.932098439426577, sweep: 0.03749445162561704 }, Seg2::Arc { center: Vec2 { x: 5.535408885399487, y: 98.05405446612559 }, radius: 0.6104512877909372, start: -2.894603987800953, sweep: 0.236541114816454 }, Seg2::Arc { center: Vec2 { x: 3.3771610368855134, y: 99.92292672314458 }, radius: 2.692809062159915, start: -0.9263230100898739, sweep: 0.004427776033730831 }, Seg2::Arc { center: Vec2 { x: 3.8771610368855134, y: 100.22292672314458 }, radius: 2.692809062159915, start: -1.1388584189924973, sweep: 0.19683122663390645 }, Seg2::Arc { center: Vec2 { x: 5.177161036885513, y: 100.72292672314458 }, radius: 2.692809062159915, start: -1.4652177935947677, sweep: 0.3709509826449401 }, Seg2::Line { a: Vec2 { x: 6.4123474346797735, y: 98.33011766098467 }, b: Vec2 { x: 145.94197463909092, y: 98.33011766098485 } }, Seg2::Arc { center: Vec2 { x: 147.17716103688554, y: 100.72292672314458 }, radius: 2.692809062159915, start: -2.047325842640116, sweep: 0.37095098264507825 }, Seg2::Arc { center: Vec2 { x: 148.47716103688552, y: 100.22292672314458 }, radius: 2.692809062159915, start: -2.1995654612312023, sweep: 0.19683122663390928 }, Seg2::Arc { center: Vec2 { x: 148.97716103688552, y: 99.92292672314458 }, radius: 2.692809062159915, start: -2.219697419533649, sweep: 0.020087131129760127 }, Seg2::Arc { center: Vec2 { x: 146.8634952955511, y: 98.04844837251923 }, radius: 0.6104512877909372, start: -0.519895033514399, sweep: 0.2869722606923251 }, Seg2::Arc { center: Vec2 { x: 145.67616198851778, y: 98.33011766098485 }, radius: 1.830737307564732, start: -0.2329227728220964, sweep: 0.19292933799444723 }, Seg2::Arc { center: Vec2 { x: 76.2, y: 101.1101903944102 }, radius: 71.36249903598564, start: 6.243191872351939, sweep: 0.07489012497542369 }, Seg2::Line { a: Vec2 { x: 147.51905156961192, y: 103.6 }, b: Vec2 { x: 4.880948430388116, y: 103.6 } }] }, holes: vec![] }]),
            (0.4188987188201896, vec![Region2 { outer: Loop2 { segs: vec![Seg2::Arc { center: Vec2 { x: 76.2, y: 101.1101903944102 }, radius: 77.30278580337692, start: 3.109378545590254, sweep: 0.07220754282718884 }, Seg2::Arc { center: Vec2 { x: 6.723838011482229, y: 98.33011766098473 }, radius: 7.771024074956014, start: -3.1015992187621544, sweep: 0.16950077933558727 }, Seg2::Arc { center: Vec2 { x: 4.933127531240262, y: 97.94938801246631 }, radius: 5.9402867673912825, start: -2.9320984394265728, sweep: 0.025488240934832262 }, Seg2::Arc { center: Vec2 { x: 4.351361974110069, y: 97.7555127800566 }, radius: 5.329634363248187, start: 3.36661232174753, sweep: 0.021968997631106525 }, Seg2::Arc { center: Vec2 { x: 5.535408885399487, y: 98.05405446612559 }, radius: 6.55073805518222, start: -2.89460398780095, sweep: 0.2365411148164495 }, Seg2::Arc { center: Vec2 { x: 4.994940086508198, y: 97.77025127341871 }, radius: 5.9402867673912825, start: -2.6580628729845044, sweep: 0.04731340552977993 }, Seg2::Arc { center: Vec2 { x: 4.468325357752653, y: 97.46110197915546 }, radius: 5.329634363248187, start: -2.6107494674547245, sweep: 0.25686821589707076 }, Seg2::Arc { center: Vec2 { x: 4.037389283694724, y: 97.02816756293963 }, radius: 4.718784047157084, start: -2.3538812515576537, sweep: 0.25070764262285783 }, Seg2::Arc { center: Vec2 { x: 3.727233150941287, y: 96.50168937173355 }, radius: 4.107738948575812, start: -2.103173608934796, sweep: 0.14178313002998677 }, Seg2::Arc { center: Vec2 { x: 3.4945121354479354, y: 95.93648906716362 }, radius: 3.496502124310294, start: -1.961390478904809, sweep: 0.05262815096235185 }, Seg2::Arc { center: Vec2 { x: 3.291782469535943, y: 95.35965121961216 }, radius: 2.88507656072255, start: -1.9087623279424595, sweep: 0.3022946621971174 }, Seg2::Arc { center: Vec2 { x: 3.2699700990454286, y: 94.74842891423413 }, radius: 2.2734651758562707, start: -1.6064676657453423, sweep: 0.035671338950444165 }, Seg2::Line { a: Vec2 { x: 3.269970099045425, y: 92.47496373837785 }, b: Vec2 { x: 3.2699700990454277, y: 95.3045340558183 } }, Seg2::Arc { center: Vec2 { x: 0.7771610368855131, y: 96.32292672314459 }, radius: 2.692809062159915, start: -0.3878399780921552, sweep: 0.1883872382764315 }, Seg2::Arc { center: Vec2 { x: 1.0771610368855131, y: 97.12292672314459 }, radius: 2.692809062159915, start: -0.5180886007254264, sweep: 0.23774118519376233 }, Seg2::Arc { center: Vec2 { x: 1.277161036885513, y: 97.62292672314459 }, radius: 2.692809062159915, start: -0.4806653386930696, sweep: 0.04872743089066639 }, Seg2::Arc { center: Vec2 { x: 1.5771610368855131, y: 98.12292672314459 }, radius: 2.692809062159915, start: -0.64890109273876, sweep: 0.26638009696458 }, Seg2::Arc { center: Vec2 { x: 2.077161036885513, y: 98.92292672314458 }, radius: 2.692809062159915, start: -0.7346776349129546, sweep: 0.028138408205746045 }, Seg2::Arc { center: Vec2 { x: 2.3771610368855134, y: 99.22292672314458 }, radius: 2.692809062159915, start: -0.8642571000876943, sweep: 0.1314012611405558 }, Seg2::Line { a: Vec2 { x: 4.378636864400901, y: 97.42145089562922 }, b: Vec2 { x: 4.382280153477394, y: 97.42473613659757 } }, Seg2::Arc { center: Vec2 { x: 3.3771610368855134, y: 99.92292672314458 }, radius: 2.692809062159915, start: -1.188275331020724, sweep: 0.2663800969645808 }, Seg2::Arc { center: Vec2 { x: 3.8771610368855134, y: 100.22292672314458 }, radius: 2.692809062159915, start: -1.1388584189924973, sweep: 0.19683122663390645 }, Seg2::Arc { center: Vec2 { x: 5.177161036885513, y: 100.72292672314458 }, radius: 2.692809062159915, start: -1.4652177935947677, sweep: 0.3709509826449401 }, Seg2::Line { a: Vec2 { x: 6.4123474346797735, y: 98.33011766098467 }, b: Vec2 { x: 145.94197463909092, y: 98.33011766098485 } }, Seg2::Arc { center: Vec2 { x: 147.17716103688554, y: 100.72292672314458 }, radius: 2.692809062159915, start: -2.047325842640116, sweep: 0.37095098264507825 }, Seg2::Arc { center: Vec2 { x: 148.47716103688552, y: 100.22292672314458 }, radius: 2.692809062159915, start: -2.1995654612312023, sweep: 0.19683122663390928 }, Seg2::Arc { center: Vec2 { x: 148.97716103688552, y: 99.92292672314458 }, radius: 2.692809062159915, start: -2.219697419533649, sweep: 0.26638009696458986 }, Seg2::Arc { center: Vec2 { x: 149.77716103688553, y: 99.42292672314458 }, radius: 2.692809062159915, start: -2.3054739617078406, sweep: 0.08095503075453733 }, Seg2::Arc { center: Vec2 { x: 150.27716103688553, y: 98.92292672314458 }, radius: 2.692809062159915, start: -2.487870049431394, sweep: 0.08095503075454863 }, Seg2::Arc { center: Vec2 { x: 150.77716103688553, y: 98.12292672314459 }, radius: 2.692809062159915, start: -2.7590716578156207, sweep: 0.2663800969645653 }, Seg2::Arc { center: Vec2 { x: 151.0771610368855, y: 97.62292672314459 }, radius: 2.692809062159915, start: -2.709654745787413, sweep: 0.19683122663393016 }, Seg2::Arc { center: Vec2 { x: 151.5771610368855, y: 96.32292672314459 }, radius: 2.692809062159915, start: -3.036014120389657, sweep: 0.3709509826449466 }, Seg2::Line { a: Vec2 { x: 149.18435197472562, y: 95.0877403253503 }, b: Vec2 { x: 149.18435197472562, y: 92.4513283945626 } }, Seg2::Arc { center: Vec2 { x: 149.18435197472562, y: 94.72479357041887 }, radius: 2.2734651758562707, start: 4.71238898038469, sweep: 0.1790300738823416 }, Seg2::Arc { center: Vec2 { x: 149.07543913445002, y: 95.32662949433929 }, radius: 2.88507656072255, start: -1.3917662529125552, sweep: 0.08618748507330037 }, Seg2::Arc { center: Vec2 { x: 148.91517273868078, y: 95.91667686717958 }, radius: 3.496502124310294, start: -1.3055787678392432, sweep: 0.19108123517155268 }, Seg2::Arc { center: Vec2 { x: 148.64584431316644, y: 96.46537774611834 }, radius: 4.107738948575812, start: -1.1144975326676905, sweep: 0.0794727734852509 }, Seg2::Arc { center: Vec2 { x: 148.33390295324804, y: 96.99080014806981 }, radius: 4.718784047157084, start: -1.0350247591824395, sweep: 0.19832826846833762 }, Seg2::Arc { center: Vec2 { x: 147.9246826502396, y: 97.44431624731467 }, radius: 5.329634363248187, start: -0.8366964907141019, sweep: 0.3191577696522276 }, Seg2::Arc { center: Vec2 { x: 146.8634952955511, y: 98.04844837251923 }, radius: 6.55073805518222, start: -0.5175387210618743, sweep: 0.2846159482398005 }, Seg2::Arc { center: Vec2 { x: 145.67616198851778, y: 98.33011766098485 }, radius: 7.771024074956014, start: -0.2329227728220961, sweep: 0.19292933799444575 }, Seg2::Arc { center: Vec2 { x: 76.2, y: 101.1101903944102 }, radius: 77.30278580337692, start: -0.0399934348276478, sweep: 0.07220754282718725 }, Seg2::Line { a: Vec2 { x: 153.4626788371377, y: 103.6 }, b: Vec2 { x: -1.0626788371376676, y: 103.6 } }] }, holes: vec![] }]),
        ];
        for (k, (ae, prev)) in cases.iter().enumerate() {
            let Some(got) = grow_any(prev, *ae, Stop::NEVER) else { panic!("front {k} was not grown") };
            assert_eq!(sampled_wrong(prev, &got, *ae, 20_000), 0, "front {k}");
        }
    }
}
