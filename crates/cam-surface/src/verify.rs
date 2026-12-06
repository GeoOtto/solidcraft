//! The last check on a finished 3D toolpath (George, 2026-12-06: an avoided surface is a hard rule,
//! never a suggestion). Every move, rapids included, is proved clear of every face, each face
//! with its own group's offset (an avoided face with its clearance; a smoothed arc by its chords
//! with the tool grown by their sag), and every cutting move lies
//! inside the boundary. A move that fails stops the toolpath with [`SurfaceError::Unsafe`]: it is
//! never handed on. The strategies prove each move as they make it, so this check finding
//! anything is a fault in a strategy.

use solidcraft_cam_model::{Move, MoveKind};

use crate::search::{self, MoveCheck};
use crate::{Part3d, Stack, Stop, SurfaceError};

/// Checks `moves` from `start` (the tool's place before the first move, if known). `region`: the
/// loops the tool's centre must stay inside on cutting moves, `None` for no boundary.
pub fn verify(
    part: &Part3d,
    stack: &Stack,
    region: Option<&[Vec<[f64; 2]>]>,
    moves: &[Move],
    start: Option<[f64; 3]>,
    tolerance: f64,
    stop: Stop,
) -> Result<(), SurfaceError> {
    // Each move with where it starts: the moves are proved one by one, so on every core at once
    // (`solidcraft_cam_par`: the first failing move's error, as going through them in order).
    let mut at = start;
    let mut steps: Vec<([f64; 3], &Move)> = Vec::with_capacity(moves.len());
    for m in moves {
        // A section name marks where the next moves start; the tool does not move.
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = at {
            steps.push((p, m));
        }
        at = Some(m.to);
    }
    stop.check()?;
    let flag = stop.flag();
    solidcraft_cam_par::try_map(steps.len(), |i| {
        let stop = Stop::quiet(flag);
        stop.check()?;
        let Some(&(p, m)) = steps.get(i) else { return Ok(()) };
        let q = m.to;
        let unsafe_at = |why| SurfaceError::Unsafe { x: q[0], y: q[1], z: q[2], why };
        if let MoveKind::Arc { center, normal, ccw } = m.kind {
            let arc = solidcraft_cam_smooth::Arc { to: q, center, normal, ccw };
            if !crate::smooth::arc_clear(part, stack, region, p, &arc, tolerance, stop)? {
                return Err(unsafe_at("an arc not proved clear of the surfaces or inside the boundary"));
            }
            return Ok(());
        }
        if !matches!(m.kind, MoveKind::Rapid | MoveKind::Linear) {
            return Err(unsafe_at("a move kind a 3D strategy does not make"));
        }
        // A move straight along the tool axis is clear when its lower end is: every piece of the
        // tool is open upward, so the tool anywhere above a placement lies inside it there.
        let along_axis = p[0] == q[0] && p[1] == q[1];
        let (from, to) = if along_axis {
            let low = if p[2] <= q[2] { p } else { q };
            (low, low)
        } else {
            (p, q)
        };
        if search::check_move(part, stack, from, to, 0.25 * tolerance, stop)? != MoveCheck::Clear {
            return Err(unsafe_at("a move not proved clear of the surfaces"));
        }
        if m.kind == MoveKind::Linear
            && let Some(r) = region
            && !crate::region::holds(r, [p[0], p[1]], [q[0], q[1]], 1e-9 * (1.0 + q[0].abs().max(q[1].abs())))
        {
            return Err(unsafe_at("a cutting move outside the boundary"));
        }
        Ok(())
    })?;
    Ok(())
}
