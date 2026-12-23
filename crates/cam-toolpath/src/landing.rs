//! Coming down at the link feed onto floor this same toolpath has cut, proved from its moves.
//!
//! The levels of a 3D Adaptive are worked out side by side, so none knows what the one above it
//! really cut: a place left out (no room to enter, a fixture) still stands. Each comes down to the
//! level above at the plunge feed; here, with every move in its order, the way down goes fast
//! where the moves before it cut the whole column.

use solidcraft_cam_model::{Move, MoveKind};
use solidcraft_math::prelude::*;

use crate::Stop;
use crate::build::LANDING;
use crate::error::ToolpathError;

/// Squares across the tool the column is read in: each counts as cut only where one move's floor
/// covers all of it.
const ACROSS: f64 = 24.0;

/// Heights closer than this (mm) are one.
const LEVEL: f64 = 1e-6;

/// Longest piece (mm) of an arc read as a straight line, in tool radii.
const CHORD: f64 = 0.1;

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
    let mut cut: Vec<([f64; 2], [f64; 2], f64)> = Vec::new();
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
        match &m.kind {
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
        out.push(m);
    }
    *moves = out;
    Ok(())
}

/// Whether every square of `side` under the tool of `radius` over `at` lies within `reach` of one
/// of the moves `cut` no higher than `at`.
fn covered(cut: &[([f64; 2], [f64; 2], f64)], at: [f64; 3], radius: f64, side: f64, reach: f64) -> bool {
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
        let mut moves = vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0), mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0)];
        for (k, y) in [0.0, 4.0, 8.0].into_iter().enumerate() {
            let (a, b) = if k % 2 == 0 { (0.0, 40.0) } else { (40.0, 0.0) };
            moves.push(mv(MoveKind::Linear, [a, y, -5.0], 500.0));
            moves.push(mv(MoveKind::Linear, [b, y, -5.0], 500.0));
        }
        moves.push(mv(MoveKind::Rapid, [40.0, 8.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Rapid, [x, y, 10.0], 0.0));
        moves.push(mv(MoveKind::Linear, [x, y, -5.0], 100.0));
        let n = moves.len();
        land_fast(&mut moves, 5.0, corner, 100.0, 1500.0, Stop::NEVER).unwrap();
        moves.split_off(n - 1)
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
}
