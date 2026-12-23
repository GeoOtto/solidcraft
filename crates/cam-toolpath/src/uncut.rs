//! Whether a picked floor was cut: the floor against the cutting moves at its depth.
//!
//! A 2D Adaptive entered from outside the stock left a picked floor whole and said nothing, and
//! the drills after it came down through .86 in of stock at rapid (George's SurfCAM bar,
//! 2026-12-22). This check does not ask why a floor was left: it reads the toolpath as made.

use cad_geom::det::DetMath;
use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Move, MoveKind};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

/// Points across the floor's longer way: at least, and at most on a floor many tools wide.
const ACROSS: (usize, usize) = (24, 160);
/// How far over the operation's depth (mm) a cut still counts as at it.
const AT_DEPTH: f64 = 1e-3;
/// How many tool radii from every cut a point the tool can stand on is a patch left, however
/// small beside the floor (Verify Vera, 2026-12-23: a drill can still come down on it), and not a
/// thin sliver between two passes.
const PATCH: f64 = 1.1;

/// A floor the moves left: where (the point of it farthest from the floor's sides), and whether
/// it is most of the floor or a part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Uncut {
    pub at: Vec2,
    pub most: bool,
}

/// What `moves` leave of `floor` with a cutter of `radius` at the depth `z`: None when it is cut.
/// Read at points in a grid over the floor, no coarser than the tool's radius up to a cap. Most of
/// it is left when under half the points were passed over (a floor too tight for the tool to fill
/// its corners is cut); a part is, when a point the tool can stand on without touching a side is
/// more than [`PATCH`] radii from every cut.
pub fn uncut<K: Regions>(kernel: &K, floor: &Region2, moves: &[Move], radius: f64, z: f64) -> Option<Uncut> {
    let ends: Vec<Vec2> = floor.outer.segs.iter().flat_map(|s| [s.start(), s.point_at(0.5), s.end()]).collect();
    let (mut lo, mut hi) = (*ends.first()?, *ends.first()?);
    for p in &ends {
        lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
    }
    let long = (hi.x - lo.x).max(hi.y - lo.y);
    if !(long.is_finite() && long > 0.0 && radius > 0.0) {
        return None;
    }
    let across = ((long / radius).ceil() as usize).clamp(ACROSS.0, ACROSS.1);
    // Along the shorter way at least as many points as show a narrow floor.
    let count = |span: f64| ((span * across as f64 / long).ceil() as usize).clamp(6, across);
    let (nx, ny) = (count(hi.x - lo.x), count(hi.y - lo.y));
    let (dx, dy) = ((hi.x - lo.x) / nx as f64, (hi.y - lo.y) / ny as f64);
    let point = |i: usize, j: usize| Vec2::new(lo.x + dx * (i as f64 + 0.5), lo.y + dy * (j as f64 + 0.5));
    // For each point on the floor, how far its nearest cut is (no farther than it matters).
    let mut off: Vec<Option<f64>> = Vec::with_capacity(nx * ny);
    for i in 0..nx {
        for j in 0..ny {
            off.push(matches!(kernel.region_place(floor, point(i, j)), Ok(RegionPlace::Inside)).then_some(f64::INFINITY));
        }
    }
    let reach = PATCH * radius;
    let mut from = moves.first()?.to;
    for m in moves {
        let (at, low) = (from, from[2].max(m.to[2]) <= z + AT_DEPTH);
        from = m.to;
        if !low {
            continue;
        }
        let Some(cut) = from_above(at, m) else { continue };
        // Only the points near the cut are measured: inside the box round it.
        let (a, b) = (cut.start(), cut.end());
        let (mut near, mut far) = match cut {
            Seg2::Arc { center, radius, .. } => (center - Vec2::new(radius, radius), center + Vec2::new(radius, radius)),
            _ => (a, b),
        };
        (near, far) = (Vec2::new(near.x.min(far.x), near.y.min(far.y)), Vec2::new(near.x.max(far.x), near.y.max(far.y)));
        let cells = |lo: f64, d: f64, n: usize, a: f64, b: f64| {
            let cell = |x: f64| (x - lo) / d - 0.5;
            (cell(a - reach).ceil().max(0.0) as usize)..((cell(b + reach).floor() + 1.0).clamp(0.0, n as f64) as usize)
        };
        for i in cells(lo.x, dx, nx, near.x, far.x) {
            for j in cells(lo.y, dy, ny, near.y, far.y) {
                if let Some(Some(d)) = off.get_mut(i * ny + j).filter(|d| d.is_some_and(|d| d > radius)) {
                    let p = point(i, j);
                    *d = d.min(if a.dist(b) > 0.0 || matches!(cut, Seg2::Arc { .. }) { cut.distance_to(p) } else { p.dist(b) });
                }
            }
        }
    }
    let left = |over: f64| off.iter().enumerate().filter(move |(_, d)| d.is_some_and(|d| d > over)).map(|(k, _)| point(k / ny, k % ny));
    let sides = |p: Vec2| floor.loops().flat_map(|lp| lp.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    let deepest = |points: Vec<Vec2>| points.into_iter().map(|p| (p, sides(p))).max_by(|a, b| a.1.total_cmp(&b.1));
    let most = 2 * left(radius).count() > off.iter().flatten().count();
    let (at, room) = deepest(left(if most { radius } else { reach }).collect())?;
    (most || room >= radius).then_some(Uncut { at, most })
}

/// A move at the feed from `from` seen from above: a line (of no length for a plunge) or an arc;
/// None for a rapid.
pub(crate) fn from_above(from: [f64; 3], m: &Move) -> Option<Seg2> {
    let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1]));
    match &m.kind {
        MoveKind::Linear => Some(Seg2::Line { a, b }),
        // An upright arc (a facing pass's way down and up) runs straight, seen from above.
        MoveKind::Arc { normal, .. } if normal[2].abs() < 1e-9 => Some(Seg2::Line { a, b }),
        MoveKind::Arc { center, normal, ccw } => {
            let c = Vec2::new(center[0], center[1]);
            let (from, to) = (a - c, b - c);
            let turn = std::f64::consts::TAU;
            let round = (to.y.det_atan2(to.x) - from.y.det_atan2(from.x)).rem_euclid(turn);
            let round = if round < 1e-9 { turn } else { round };
            let sweep = if *ccw == (normal[2] >= 0.0) {
                round
            } else if turn - round < 1e-9 {
                -turn
            } else {
                round - turn
            };
            Some(Seg2::Arc { center: c, radius: from.length(), start: from.y.det_atan2(from.x), sweep })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_cam_model::MoveRole;

    #[test]
    fn an_upright_arc_is_a_straight_line_from_above() {
        // A quarter turn up off a face, in the XZ plane, and one lying flat.
        let up = Move {
            kind: MoveKind::Arc { center: [10.0, 5.0, 3.0], normal: [0.0, 1.0, 0.0], ccw: false },
            ..Move::linear([13.0, 5.0, 3.0], 100.0, MoveRole::Auto)
        };
        assert_eq!(from_above([10.0, 5.0, 0.0], &up), Some(Seg2::Line { a: Vec2::new(10.0, 5.0), b: Vec2::new(13.0, 5.0) }));
        let flat = Move {
            kind: MoveKind::Arc { center: [0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], ccw: true },
            ..Move::linear([0.0, 3.0, 0.0], 100.0, MoveRole::Auto)
        };
        assert!(matches!(from_above([3.0, 0.0, 0.0], &flat), Some(Seg2::Arc { sweep, .. }) if (sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-9));
    }
}
