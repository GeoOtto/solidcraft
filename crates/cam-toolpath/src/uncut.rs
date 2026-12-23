//! Whether a picked floor was cut: the floor against the cutting moves at its depth.
//!
//! A 2D Adaptive entered from outside the stock left a picked floor whole and said nothing, and
//! the drills after it came down through .86 in of stock at rapid (George's SurfCAM bar,
//! 2026-12-22). This check does not ask why a floor was left: it reads the toolpath as made.

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Move, MoveKind};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

/// Points across the floor's longer way.
const ACROSS: usize = 24;
/// How far over the operation's depth (mm) a cut still counts as at it.
const AT_DEPTH: f64 = 1e-3;
/// The share of the floor a tool can reach that may stay uncut before it is said: the few points
/// that fall on a thin sliver between two passes are not a floor left.
const LEFT_SHARE: f64 = 0.02;

/// A floor the moves left: where (the point of it farthest from the floor's sides), and whether
/// it is most of the floor or a part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Uncut {
    pub at: Vec2,
    pub most: bool,
}

/// What `moves` leave of `floor` with a cutter of `radius` at the depth `z`: None when it is cut.
/// Read at points in a grid over the floor. Most of it is left when under half the points were
/// passed over (a floor too tight for the tool to fill its corners is cut); a part is, when points
/// the tool can stand on without touching a side were not.
pub fn uncut<K: Regions>(kernel: &K, floor: &Region2, moves: &[Move], radius: f64, z: f64) -> Option<Uncut> {
    let ends: Vec<Vec2> = floor.outer.segs.iter().flat_map(|s| [s.start(), s.point_at(0.5), s.end()]).collect();
    let (mut lo, mut hi) = (*ends.first()?, *ends.first()?);
    for p in &ends {
        lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
    }
    let step = (hi.x - lo.x).max(hi.y - lo.y) / ACROSS as f64;
    if !(step.is_finite() && step > 0.0 && radius > 0.0) {
        return None;
    }
    // Along the shorter way at least as many points as show a narrow floor.
    let count = |span: f64| ((span / step).ceil() as usize).clamp(6, ACROSS);
    let (nx, ny) = (count(hi.x - lo.x), count(hi.y - lo.y));
    let sides = |p: Vec2| floor.loops().flat_map(|lp| lp.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    let mut left: Vec<(Vec2, f64)> = Vec::new();
    for i in 0..nx {
        for j in 0..ny {
            let at = |k: usize, n: usize, a: f64, b: f64| a + (b - a) * (k as f64 + 0.5) / n as f64;
            let p = Vec2::new(at(i, nx, lo.x, hi.x), at(j, ny, lo.y, hi.y));
            if matches!(kernel.region_place(floor, p), Ok(RegionPlace::Inside)) {
                left.push((p, sides(p)));
            }
        }
    }
    let all = left.len();
    let mut from = moves.first()?.to;
    for m in moves {
        let (at, low) = (from, from[2].max(m.to[2]) <= z + AT_DEPTH);
        from = m.to;
        if !low {
            continue;
        }
        let Some(cut) = from_above(at, m) else { continue };
        left.retain(|(p, _)| cut.distance_to(*p) > radius);
        if left.is_empty() {
            return None;
        }
    }
    let deepest = |points: &[(Vec2, f64)]| points.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(p, _)| *p);
    if 2 * left.len() > all {
        return deepest(&left).map(|at| Uncut { at, most: true });
    }
    left.retain(|(_, d)| *d >= radius);
    (left.len() as f64 > LEFT_SHARE * all as f64).then(|| deepest(&left)).flatten().map(|at| Uncut { at, most: false })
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
            let round = (to.y.atan2(to.x) - from.y.atan2(from.x)).rem_euclid(turn);
            let round = if round < 1e-9 { turn } else { round };
            let sweep = if *ccw == (normal[2] >= 0.0) {
                round
            } else if turn - round < 1e-9 {
                -turn
            } else {
                round - turn
            };
            Some(Seg2::Arc { center: c, radius: from.length(), start: from.y.atan2(from.x), sweep })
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
