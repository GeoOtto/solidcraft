//! Where the moves of a toolpath have fed along: what they left cleared.

use solidcraft_cam_model::MoveKind;
use solidcraft_math::prelude::*;

/// An arc is read in chords this long at most, in tool radii.
pub(crate) const CHORD: f64 = 0.1;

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
