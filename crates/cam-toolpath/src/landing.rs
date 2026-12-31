//! Coming down at the link feed onto floor this same toolpath has cut, proved from its moves.
//!
//! The levels of a 3D Adaptive are worked out side by side, so none knows what the one above it
//! really cut: a place left out (no room to enter, a fixture) still stands. Each comes down to the
//! level above at the plunge feed; here, with every move in its order, the way down goes fast
//! where the moves before it cut the whole column.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_math::prelude::*;

use crate::build::LANDING;
use crate::error::ToolpathError;
use crate::{Region2, Stop, Vec2};

/// Squares across the tool the column is read in: each counts as cut only where one move's floor
/// covers all of it.
const ACROSS: f64 = 24.0;

/// Heights closer than this (mm) are one.
const LEVEL: f64 = 1e-6;

/// Longest piece (mm) of an arc read as a straight line, in tool radii.
pub(crate) const CHORD: f64 = 0.1;

/// Every feed straight down at `plunge` that ends on floor the moves before it cut goes at `fast`
/// to [`LANDING`] above its end, the rest at `plunge`. `radius` is the tool's, `corner` its corner
/// radius: only the flat of its end leaves a floor, so a ball's way down is left as it is, and so
/// is that of a corner taller than the landing. It must run last: a step that takes moves out
/// afterwards (a fixture's keep-out) takes out the cuts the way down is proved from.
pub(crate) fn land_fast(moves: &mut Vec<Move>, radius: f64, corner: f64, plunge: f64, fast: f64, stop: Stop) -> Result<(), ToolpathError> {
    let flat = radius - corner.max(0.0);
    // A square's half diagonal: a square whose middle is this far inside a floor is all on it.
    let side = 2.0 * radius / ACROSS;
    let reach = flat - side * std::f64::consts::FRAC_1_SQRT_2;
    if fast <= plunge || corner > LANDING || reach <= 0.0 || !radius.is_finite() {
        return Ok(());
    }
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    // What was fed along so far: from, to, and the higher end's height.
    let mut cut: Vec<Fed> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in std::mem::take(moves) {
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let to = m.to;
        let Some(p) = at.replace(to) else {
            out.push(m);
            continue;
        };
        let above = to[2] + LANDING;
        let down = matches!(m.kind, MoveKind::Linear) && p[0] == to[0] && p[1] == to[1] && p[2] > above + LEVEL && m.feed <= plunge;
        if down {
            stop.check()?;
            if covered(&cut, to, radius, side, reach) {
                out.push(Move { to: [to[0], to[1], above], feed: fast, ..m.clone() });
            }
        }
        feed_along(&m.kind, p, to, radius, &mut cut);
        out.push(m);
    }
    *moves = out;
    Ok(())
}

/// The feet of stock standing along the walls over the level at `z`, that nothing cuts any more: the
/// tool's rounded corner leaves one at every depth whose next is deeper than its flutes less that corner.
pub(crate) struct Feet<'a> {
    pub z: f64,
    /// The height of the highest one's top.
    pub top: f64,
    /// The tool's radius and its corner's: a foot is as wide as the corner.
    pub radius: f64,
    pub corner: f64,
    /// How far the levels' outlines may stand off each other, mm.
    pub slack: f64,
    /// Where the part lets the tool's center go at `z`: its edges are the walls.
    pub here: &'a [Region2],
    /// Where this level's cuts may put it.
    pub area: &'a [Region2],
    /// The stock at this level before it is cut; not known, all of it.
    pub stock: Option<&'a [Region2]>,
    pub cutting: f64,
    pub plunge: f64,
}

/// How far off a wall the tool goes before a lift, in shares of the least that clears its feet.
const OFF_WALL: [f64; 4] = [1.0, 1.5, 2.0, 3.0];

/// The `moves` of one level with every fast lift that starts by a wall with [`Feet`] on it stepped off
/// that wall first, over floor this level has cut: straight up, the flutes went through seven feet
/// .075 wide at a fast move (Bill on George's casting, 2026-12-25). With no such floor near, it goes
/// up past the feet at the cutting feed. A way down by such a wall goes at the plunge feed.
pub(crate) fn lifts_off_the_walls(moves: Vec<Move>, f: &Feet<'_>) -> Vec<Move> {
    let near = f.corner + f.slack;
    let holds = |of: &[Region2], p: Vec2| of.iter().any(|g| g.outer.contains(p) && !g.holes.iter().any(|h| h.contains(p)));
    let edges_of =
        |of: &'_ [Region2]| -> Vec<solidcraft_math::Seg2> { of.iter().flat_map(|g| g.loops()).flat_map(|l| l.segs.iter().copied()).collect() };
    let mut edges = edges_of(f.here);
    // Stock left standing beside this level's area has the same feet on it.
    edges.extend(edges_of(f.area).into_iter().filter(|e| {
        [0.1, 0.5, 0.9].into_iter().any(|t| {
            let Some(along) = (e.point_at(t + 0.05) - e.point_at(t - 0.05)).normalized() else { return false };
            let across = along.perp() * (f.radius + f.slack);
            [across, across * -1.0].into_iter().any(|by| {
                let q = e.point_at(t) + by;
                !holds(f.area, e.point_at(t) + by * 0.01) && f.stock.is_none_or(|s| holds(s, q))
            })
        })
    }));
    let off = |p: Vec2| edges.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    let mut cut: Vec<Fed> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    // Where a lift moved off a wall would have gone up.
    let mut from: Option<[f64; 2]> = None;
    for mut m in moves {
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let to = m.to;
        let Some(mut p) = at.replace(to) else {
            out.push(m);
            continue;
        };
        // Down again in the same place: over it first, among the feet at the cutting feed.
        if let Some([x, y]) = from.take()
            && [to[0], to[1]] == [x, y]
        {
            p = [x, y, p[2]];
            out.push(if p[2] < f.top {
                Move { kind: MoveKind::Linear, to: p, feed: f.cutting, role: MoveRole::Link, ..m.clone() }
            } else {
                Move { kind: MoveKind::Rapid, to: p, ..m.clone() }
            });
        }
        let upright = p[0] == to[0] && p[1] == to[1];
        let here = Vec2::new(p[0], p[1]);
        let up = upright && (p[2] - f.z).abs() < LEVEL && to[2] > f.z + f.corner;
        if matches!(m.kind, MoveKind::Rapid) && up && off(here) < near {
            let by: Vec<&Fed> = cut.iter().filter(|(a, b, high)| *high <= f.z + LEVEL && apart([p[0], p[1]], *a, *b) <= 4.0 * f.radius).collect();
            // The whole end of the tool over floor cut here, or where no stock was.
            let open = |c: Vec2| {
                RIM.iter().all(|&(share, n)| {
                    (0..n).all(|k| {
                        let q = c + Vec2::from_angle(std::f64::consts::TAU * k as f64 / n as f64) * (share * f.radius);
                        by.iter().any(|(a, b, _)| apart([q.x, q.y], *a, *b) <= f.radius - f.corner + LEVEL) || f.stock.is_some_and(|s| !holds(s, q))
                    })
                })
            };
            let clear = OFF_WALL.iter().flat_map(|t| (0..WAYS_OFF).map(move |k| (*t, k))).find_map(|(t, k)| {
                let to = here + Vec2::from_angle(std::f64::consts::TAU * k as f64 / WAYS_OFF as f64) * (t * near);
                let mid = here.lerp(to, 0.5);
                (off(to) >= near && [mid, to].iter().all(|&q| holds(f.area, q) && holds(f.here, q)) && [mid, to].iter().all(|&q| open(q)))
                    .then_some(to)
            });
            let step = |to: [f64; 3], role| Move { kind: MoveKind::Linear, to, feed: f.cutting, role, ..m.clone() };
            match clear {
                Some(q) => {
                    out.push(step([q.x, q.y, p[2]], MoveRole::LeadOut));
                    m.to = [q.x, q.y, to[2]];
                    at = Some(m.to);
                    from = Some([p[0], p[1]]);
                }
                None if f.top < to[2] => out.push(step([p[0], p[1], f.top], MoveRole::Retract)),
                None => m = step(to, MoveRole::Retract),
            }
        } else if upright && matches!(m.kind, MoveKind::Linear) && to[2] < p[2] && m.feed > f.plunge && off(here) < near {
            m.feed = f.plunge;
        }
        feed_along(&m.kind, p, m.to, f.radius, &mut cut);
        out.push(m);
    }
    out
}

/// The ways off a wall tried for a lift, and the rings of points (shares of the tool's radius, how many)
/// that must lie over cut floor there.
const WAYS_OFF: usize = 24;
const RIM: [(f64, usize); 4] = [(0.0, 1), (0.5, 12), (0.8, 24), (0.97, 36)];

/// A straight stretch fed along: from, to, and the higher end's height.
pub(crate) type Fed = ([f64; 2], [f64; 2], f64);

/// Adds the feed move of `kind` from `p` to `to` to `cut`, an arc in chords.
pub(crate) fn feed_along(kind: &MoveKind, p: [f64; 3], to: [f64; 3], radius: f64, cut: &mut Vec<Fed>) {
    match kind {
        MoveKind::Linear => cut.push(([p[0], p[1]], [to[0], to[1]], p[2].max(to[2]))),
        MoveKind::Arc { center, normal, ccw } if normal[0] == 0.0 && normal[1] == 0.0 => {
            let c = [center[0], center[1]];
            let r = (p[0] - c[0]).det_hypot(p[1] - c[1]);
            let from = (p[1] - c[1]).det_atan2(p[0] - c[0]);
            let way = if *ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
            let turn = std::f64::consts::TAU;
            let mut sweep = (way * ((to[1] - c[1]).det_atan2(to[0] - c[0]) - from)).rem_euclid(turn);
            if sweep < 1e-9 {
                sweep = turn;
            }
            let n = (sweep * r / (CHORD * radius)).ceil().clamp(1.0, 1e4) as usize;
            let on = |k: usize| {
                let a = from + way * sweep * k as f64 / n as f64;
                [c[0] + r * a.det_cos(), c[1] + r * a.det_sin()]
            };
            let high = p[2].max(to[2]);
            cut.extend((0..n).map(|k| (on(k), on(k + 1), high)));
        }
        _ => {}
    }
}

/// The rings of points looked at under the tool, as shares of its radius, and the points on each. The
/// outer one stands in from the edge: stock the tool only grazes on its way down is no hit.
const RINGS: [(f64, usize); 3] = [(0.0, 1), (0.45, 6), (0.8, 12)];

/// With this many of the points of [`RINGS`] on stock, the tool is on stock.
const HITS: usize = 5;

/// Stock no higher than this over the tip (mm) is a floor's skin, not a bite; a reader of the stock
/// that shows more than this over a cut floor says so ([`crate::Remaining::floor_skin`]).
const SKIN: f64 = 0.25;

/// Most halvings that find how high the stock stands under the tool.
const HALVINGS: usize = 8;

/// The worst place the tool comes straight down into stock ([`into_stock`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IntoStock {
    /// The bottom of the way down.
    pub at: [f64; 3],
    /// How high stock stood there over it (mm), under as much of the tool as [`HITS`] asks for.
    pub depth: f64,
}

/// The worst way straight down in `moves` that ends in stock neither they nor an operation before
/// had cut. It is read from the moves alone, knowing nothing of why the tool came down there, so
/// it names a start let into stock by any fault. `stock(low, high)` is the stock standing anywhere from
/// `low` up to `high` before `moves` (`None`, not known: all of it stands), `top` its highest point, and
/// `skin` how far above a cut floor it may still show stock (mm). Over each point the stock is asked for
/// only up to where the moves so far left it: a scrap standing higher up, which they have cut, is no
/// stock to come down in.
pub(crate) fn into_stock(
    moves: &[Move],
    radius: f64,
    top: f64,
    skin: f64,
    stock: &dyn Fn(f64, f64) -> Option<Vec<solidcraft_math::Region2>>,
    stop: Stop,
) -> Result<Option<IntoStock>, ToolpathError> {
    let mut worst: Option<IntoStock> = None;
    if !(radius > 0.0 && radius.is_finite() && top.is_finite()) {
        return Ok(worst);
    }
    let skin = skin.max(SKIN);
    let mut cut: Vec<Fed> = Vec::new();
    // What stands from the lowest height the tool gets to holds what stands from any above it: a way
    // down clear of that (beside the block, most of them) is clear at its own, asked only once.
    let lowest = moves.iter().filter(|m| !m.kind.is_marker()).map(|m| m.to[2]).fold(top, f64::min);
    let mut all: Option<Option<Vec<solidcraft_math::Region2>>> = None;
    // The stock over the height last asked for, up to each height asked for: starts come level by level.
    let mut held: (f64, Vec<(f64, Option<Vec<solidcraft_math::Region2>>)>) = (f64::NAN, Vec::new());
    let mut at: Option<[f64; 3]> = None;
    let mut coming = moves.iter().filter(|m| !m.kind.is_marker()).peekable();
    while let Some(m) = coming.next() {
        let to = m.to;
        let Some(p) = at.replace(to) else { continue };
        let straight = |a: [f64; 3], b: [f64; 3]| a[0] == b[0] && a[1] == b[1] && b[2] < a[2];
        // A way down in several moves is looked at where it ends.
        let ends = !coming.peek().is_some_and(|n| straight(to, n.to));
        let least = to[2] + worst.map_or(skin, |w| w.depth.max(skin));
        if straight(p, to) && ends && least < top {
            stop.check()?;
            let near: Vec<&Fed> = cut.iter().filter(|(a, b, high)| *high < top && apart([to[0], to[1]], *a, *b) <= 2.0 * radius).collect();
            // The points of the tool's end, and how high the moves so far may have left stock over each.
            let mut over: Vec<(solidcraft_math::Vec2, f64)> = Vec::new();
            for (share, n) in RINGS {
                for k in 0..n {
                    let turn = std::f64::consts::TAU * k as f64 / n as f64;
                    let q = [to[0] + share * radius * turn.det_cos(), to[1] + share * radius * turn.det_sin()];
                    let stands = near.iter().filter(|(a, b, _)| apart(q, *a, *b) <= radius).fold(top, |least, (_, _, high)| least.min(*high));
                    over.push((solidcraft_math::Vec2::new(q[0], q[1]), stands));
                }
            }
            let inside = |standing: &Option<Vec<solidcraft_math::Region2>>, q| {
                standing.as_ref().is_none_or(|g| g.iter().any(|g| g.outer.contains(q) && !g.holes.iter().any(|h| h.contains(q))))
            };
            // Whether enough of the tool's end has stock over it from `z` up to where the moves left it.
            let mut on = |z: f64| {
                if held.0 != z {
                    held = (z, Vec::new());
                }
                let mut hits = 0;
                for (q, stands) in over.iter().filter(|(_, stands)| *stands > z) {
                    let k = held.1.iter().position(|(high, _)| high == stands).unwrap_or_else(|| {
                        held.1.push((*stands, stock(z, *stands)));
                        held.1.len() - 1
                    });
                    hits += usize::from(held.1.get(k).is_some_and(|(_, standing)| inside(standing, *q)));
                }
                hits >= HITS
            };
            // Only a place that may stand higher than the worst so far is worth asking the stock about.
            let may = |standing: &Option<Vec<solidcraft_math::Region2>>| {
                over.iter().filter(|(q, stands)| *stands > least && inside(standing, *q)).count() >= HITS
            };
            if may(&None) && may(all.get_or_insert_with(|| stock((lowest + skin).min(top), top))) && on(to[2] + skin) {
                // As high as the moves so far may have left it, or, where the stock was lower there
                // to begin with, as high as that is, by halving.
                let mut heights: Vec<f64> = over.iter().map(|(_, stands)| *stands).collect();
                heights.sort_by(|a, b| b.total_cmp(a));
                let (mut low, mut high) = (to[2] + skin, heights[HITS - 1]);
                if on((high - SKIN).max(low)) {
                    low = high;
                }
                for _ in 0..HALVINGS {
                    if high - low <= SKIN {
                        break;
                    }
                    stop.check()?;
                    let mid = 0.5 * (low + high);
                    if on(mid) { low = mid } else { high = mid }
                }
                let depth = low - to[2];
                if worst.is_none_or(|w| depth > w.depth) {
                    worst = Some(IntoStock { at: to, depth });
                }
            }
        }
        feed_along(&m.kind, p, to, radius, &mut cut);
    }
    Ok(worst)
}

/// Whether every square of `side` under the tool of `radius` over `at` lies within `reach` of one
/// of the moves `cut` no higher than `at`.
fn covered(cut: &[Fed], at: [f64; 3], radius: f64, side: f64, reach: f64) -> bool {
    let near: Vec<([f64; 2], [f64; 2])> = cut
        .iter()
        .filter(|(a, b, high)| *high <= at[2] + LEVEL && apart([at[0], at[1]], *a, *b) <= radius + reach)
        .map(|&(a, b, _)| (a, b))
        .collect();
    let n = ACROSS as usize;
    !near.is_empty()
        && (0..n * n).all(|k| {
            let middle = |i: usize| (i as f64 + 0.5) * side - radius;
            let (x, y) = (middle(k % n), middle(k / n));
            // Outside the tool, all of it.
            let nearest = |v: f64| (v.abs() - 0.5 * side).max(0.0);
            nearest(x).det_hypot(nearest(y)) >= radius || near.iter().any(|&(a, b)| apart([at[0] + x, at[1] + y], a, b) <= reach)
        })
}

/// How far `p` is from the straight way from `a` to `b`.
fn apart(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).det_hypot(p[1] - a[1] - t * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
        Move { kind, to, axis: [0.0, 0.0, 1.0], feed, role: Default::default() }
    }

    /// Three passes 4 mm apart at Z -5 with a 10 mm tool, then up, over and down at `x`, `y` to -5.
    fn landed(x: f64, y: f64, corner: f64) -> Vec<Move> {
        let mut moves = landed_all(x, y);
        let n = moves.len();
        land_fast(&mut moves, 5.0, corner, 100.0, 1500.0, Stop::NEVER).unwrap();
        moves.split_off(n - 1)
    }

    /// [`landed`], all of it, before the way down is made fast.
    fn landed_all(x: f64, y: f64) -> Vec<Move> {
        let mut moves = vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0), mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0)];
        for (k, y) in [0.0, 4.0, 8.0].into_iter().enumerate() {
            let (a, b) = if k % 2 == 0 { (0.0, 40.0) } else { (40.0, 0.0) };
            moves.push(mv(MoveKind::Linear, [a, y, -5.0], 500.0));
            moves.push(mv(MoveKind::Linear, [b, y, -5.0], 500.0));
        }
        moves.push(mv(MoveKind::Rapid, [40.0, 8.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Rapid, [x, y, 10.0], 0.0));
        moves.push(mv(MoveKind::Linear, [x, y, -5.0], 100.0));
        moves
    }

    /// Down at the link feed to the landing over a column cut to its rim, and only there.
    #[test]
    fn a_way_down_goes_fast_only_over_floor_these_moves_cut() {
        let fast = landed(20.0, 4.0, 0.0);
        assert_eq!(fast.len(), 2, "{fast:?}");
        assert!(fast[0].feed == 1500.0 && fast[0].to[2] == -5.0 + LANDING && fast[1].feed == 100.0 && fast[1].to[2] == -5.0, "{fast:?}");
        // Half a millimetre of the tool over what the last pass left, and off the end of the passes.
        for (x, y) in [(20.0, 8.5), (45.5, 4.0), (20.0, 30.0)] {
            assert_eq!(landed(x, y, 0.0).len(), 1, "{x} {y}");
        }
        // A ball leaves ridges between its passes, not a floor.
        assert_eq!(landed(20.0, 4.0, 5.0).len(), 1);
    }

    /// Stepped off the wall for a lift and down again where it was: back over that place at the
    /// cutting feed while the tool is still among the feet, fast only over them (asked by Vera).
    #[test]
    fn back_to_a_wall_among_its_feet_is_fed() {
        use solidcraft_math::{Loop2, Seg2};
        let c = [[0.0, -50.0], [60.0, -50.0], [60.0, 50.0], [0.0, 50.0]].map(|p| Vec2::new(p[0], p[1]));
        let room = [Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: Vec::new() }];
        let feet =
            Feet { z: -5.0, top: -2.0, radius: 5.0, corner: 1.0, slack: 0.1, here: &room, area: &room, stock: None, cutting: 500.0, plunge: 100.0 };
        for (up, fed) in [(-3.5, true), (10.0, false)] {
            let mut moves = vec![mv(MoveKind::Rapid, [8.0, -20.0, 10.0], 0.0), mv(MoveKind::Linear, [8.0, -20.0, -5.0], 100.0)];
            for (x, y) in [(8.0, 20.0), (4.0, 20.0), (4.0, -20.0), (0.0, -20.0), (0.0, 20.0), (0.0, 0.0)] {
                moves.push(mv(MoveKind::Linear, [x, y, -5.0], 500.0));
            }
            moves.push(mv(MoveKind::Rapid, [0.0, 0.0, up], 0.0));
            moves.push(mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0));
            let made = lifts_off_the_walls(moves, &feet);
            let [.., off, lift, back, down] = made.as_slice() else { panic!("{made:?}") };
            assert!(off.role == MoveRole::LeadOut && off.to[0] >= 1.1 && lift.to == [off.to[0], off.to[1], up], "{made:?}");
            assert!(back.to == [0.0, 0.0, up] && down.to == [0.0, 0.0, -5.0], "{made:?}");
            assert_eq!(matches!(back.kind, MoveKind::Linear) && back.feed == 500.0, fed, "{back:?}");
        }
    }

    /// Floor cut higher than the way down ends is stock below: fed all the way.
    #[test]
    fn a_way_down_past_the_floor_cut_is_fed() {
        let mut moves = vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0),
            mv(MoveKind::Linear, [0.0, 0.0, -2.0], 100.0),
            mv(MoveKind::Linear, [0.1, 0.0, -2.0], 500.0),
            mv(MoveKind::Rapid, [0.1, 0.0, 10.0], 0.0),
            mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0),
            mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0),
        ];
        let before = moves.clone();
        land_fast(&mut moves, 5.0, 0.0, 100.0, 1500.0, Stop::NEVER).unwrap();
        assert_eq!(moves, before);
    }

    /// A block's stock from -9 to 100 mm in X and Y, standing up to `high`.
    fn block(high: f64) -> impl Fn(f64, f64) -> Option<Vec<solidcraft_math::Region2>> {
        move |z: f64, _: f64| {
            let c = [[-9.0, -9.0], [100.0, -9.0], [100.0, 100.0], [-9.0, 100.0]].map(|p| solidcraft_math::Vec2::new(p[0], p[1]));
            let segs = (0..4).map(|k| solidcraft_math::Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect();
            let g = solidcraft_math::Region2 { outer: solidcraft_math::Loop2 { segs }, holes: Vec::new() };
            Some(if z < high { vec![g] } else { Vec::new() })
        }
    }

    /// A straight way down onto a pass is no hit; one onto what the passes left is, as deep as the stock over
    /// it, unless the stock is known to be gone from there.
    #[test]
    fn a_way_down_into_stock_is_found() {
        let (z, r) = (-5.0, 5.0);
        // The first way down, into the block's corner, is a hit of its own: left out here.
        let after = |x: f64, y: f64| landed_all(x, y).split_off(1);
        let found = |x: f64, y: f64, high: f64| into_stock(&after(x, y), r, 0.0, 0.0, &block(high), Stop::NEVER).unwrap();
        assert_eq!(found(20.0, 4.0, 0.0), None);
        let hit = found(20.0, 30.0, 0.0).unwrap();
        assert!(hit.at == [20.0, 30.0, z] && hit.depth == 5.0, "{hit:?}");
        assert_eq!(found(20.0, 30.0, z), None);
        assert!(into_stock(&after(20.0, 30.0), r, 0.0, 0.0, &|_, _| None, Stop::NEVER).unwrap().is_some());
    }

    /// Ways down beside the block ask for its stock once, however many heights they end at.
    #[test]
    fn ways_down_beside_the_stock_ask_for_it_once() {
        let mut moves = vec![mv(MoveKind::Rapid, [-30.0, 0.0, 10.0], 0.0)];
        for k in 1..20 {
            moves.push(mv(MoveKind::Linear, [-30.0, 0.0, -f64::from(k)], 100.0));
            moves.push(mv(MoveKind::Rapid, [-30.0, 0.0, 10.0], 0.0));
            moves.push(mv(MoveKind::Rapid, [-30.0, 20.0 * f64::from(k), 10.0], 0.0));
            moves.push(mv(MoveKind::Rapid, [-30.0, 0.0, 10.0], 0.0));
        }
        let asked = std::cell::Cell::new(0);
        let stock = |low: f64, high: f64| {
            asked.set(asked.get() + 1);
            block(0.0)(low, high)
        };
        assert_eq!(into_stock(&moves, 5.0, 0.0, 0.0, &stock, Stop::NEVER).unwrap(), None);
        assert_eq!(asked.get(), 1);
    }

    /// A scrap of stock that stood higher up, over a floor an operation before cut, is gone once a pass
    /// went through it: coming down from that pass to the next depth is no hit. Coming down where no
    /// pass took it is one, and so is coming down where stock stands under the pass.
    #[test]
    fn a_scrap_the_passes_took_higher_up_is_not_a_hit() {
        let mut moves = landed_all(20.0, 4.0);
        moves.push(mv(MoveKind::Linear, [20.0, 4.0, -8.0], 100.0));
        let mut way = moves.split_off(1);
        let scrap = |from: f64| move |low: f64, high: f64| Some(if low < -4.0 && high > from { block(0.0)(low, high).unwrap() } else { Vec::new() });
        let found = |moves: &[Move], from: f64| into_stock(moves, 5.0, 0.0, 0.0, &scrap(from), Stop::NEVER).unwrap();
        assert_eq!(found(&way, -5.0), None);
        assert!(found(&way, -7.0).is_some_and(|hit| hit.at == [20.0, 4.0, -8.0] && (hit.depth - 3.0).abs() <= SKIN), "{:?}", found(&way, -7.0));
        way.push(mv(MoveKind::Rapid, [20.0, 4.0, 10.0], 0.0));
        way.push(mv(MoveKind::Rapid, [60.0, 60.0, 10.0], 0.0));
        way.push(mv(MoveKind::Linear, [60.0, 60.0, -8.0], 100.0));
        assert!(found(&way, -5.0).is_some_and(|hit| hit.at == [60.0, 60.0, -8.0]));
        // Taken for a hit, the scrap would stand 7 deep: it must not hide a real one less deep.
        let n = way.len();
        way[n - 1].to[2] = -5.0;
        assert!(found(&way, -5.0).is_some_and(|hit| hit.at == [60.0, 60.0, -5.0] && hit.depth < 5.5), "{:?}", found(&way, -5.0));
        // Stock .4 high left on the floor under the pass is one too.
        let low = |low: f64, high: f64| Some(if low < -7.6 && high > -8.0 { block(0.0)(low, high).unwrap() } else { Vec::new() });
        assert!(into_stock(&way[..n - 3], 5.0, 0.0, 0.0, &low, Stop::NEVER).unwrap().is_some_and(|hit| hit.at == [20.0, 4.0, -8.0]));
    }

    /// Stock read a little high over a floor an operation before cut is that floor, not a hit.
    #[test]
    fn a_way_down_onto_a_floor_cut_before_is_not_a_hit() {
        let moves = landed_all(20.0, 30.0).split_off(1);
        let found = |skin: f64| into_stock(&moves, 5.0, 0.0, skin, &block(-4.5), Stop::NEVER).unwrap();
        assert_eq!(found(0.5), None);
        assert!(found(0.0).is_some());
    }

    /// The depth named is the stock standing there, not up to the stock's highest point; and the
    /// place with the most over it is the one named.
    #[test]
    fn the_stock_a_way_down_goes_into_is_measured_there() {
        let mut moves = landed_all(20.0, 30.0).split_off(1);
        let there = |high: f64| into_stock(&moves, 5.0, 40.0, 0.0, &block(high), Stop::NEVER).unwrap().unwrap();
        let hit = there(-2.0);
        assert!(hit.at == [20.0, 30.0, -5.0] && (hit.depth - 3.0).abs() <= SKIN, "{hit:?}");
        moves.push(mv(MoveKind::Rapid, [20.0, 30.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Rapid, [60.0, 60.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Linear, [60.0, 60.0, -8.0], 100.0));
        let hit = into_stock(&moves, 5.0, 40.0, 0.0, &block(-2.0), Stop::NEVER).unwrap().unwrap();
        assert!(hit.at == [60.0, 60.0, -8.0] && (hit.depth - 6.0).abs() <= SKIN, "{hit:?}");
    }
}
