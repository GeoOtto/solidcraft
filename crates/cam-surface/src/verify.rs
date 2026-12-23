//! The last check on a finished 3D toolpath (George, 2026-12-06: an avoided surface is a hard rule,
//! never a suggestion). Every move, rapids included, is proved clear of every face, each face
//! with its own group's offset (an avoided face with its clearance; a smoothed arc by its chords
//! with the tool grown by their sag), and every cutting move lies
//! inside the boundary. A move that fails stops the toolpath with [`SurfaceError::Unsafe`]: it is
//! never handed on. The strategies prove each move as they make it, so this check finding
//! anything is a fault in a strategy.

use solidcraft_cam_model::{Move, MoveKind};

use crate::search::MoveCheck;
use crate::smooth::Proved;
use crate::{search::Surface, Stack, Stop, SurfaceError};

/// Checks `moves` from `start` (the tool's place before the first move, if known). `region`: the
/// loops the tool's centre must stay inside on cutting moves, `None` for no boundary.
pub fn verify(
    part: &dyn Surface,
    stack: &Stack,
    region: Option<&[Vec<[f64; 2]>]>,
    moves: &[Move],
    start: Option<[f64; 3]>,
    tolerance: f64,
    stop: Stop,
) -> Result<(), SurfaceError> {
    verify_rest(part, stack, region, moves, start, tolerance, &Proved::at(tolerance), stop)
}

/// [`verify`], but the moves in `proved`, which the smoothing had proved with this part, tool,
/// boundary and tolerance, are not worked out a second time; every other move is.
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_rest(
    part: &dyn Surface,
    stack: &Stack,
    region: Option<&[Vec<[f64; 2]>]>,
    moves: &[Move],
    start: Option<[f64; 3]>,
    tolerance: f64,
    proved: &Proved,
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
            if proved.holds(p, q, Some(&arc), tolerance) {
                return Ok(());
            }
            if !crate::smooth::arc_clear(part, stack, region, p, &arc, tolerance, stop)? {
                return Err(unsafe_at("an arc not proved clear of the surfaces or inside the boundary"));
            }
            return Ok(());
        }
        if !matches!(m.kind, MoveKind::Rapid | MoveKind::Linear) {
            return Err(unsafe_at("a move kind a 3D strategy does not make"));
        }
        if m.kind == MoveKind::Linear && proved.holds(p, q, None, tolerance) {
            return Ok(());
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
        if part.check_move(stack, from, to, 0.25 * tolerance, stop)? != MoveCheck::Clear {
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

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::MoveRole;
    use solidcraft_cam_smooth::{Arc, Guard};

    use super::*;
    use crate::facets::Facets;
    use crate::smooth::SharedGuard;
    use crate::stack::{Part, Piece};

    const TOL: f64 = 0.01;

    fn cut(kind: MoveKind, to: [f64; 3]) -> Move {
        Move { role: MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0 }
    }

    /// Only the very move that was proved is passed over: one through the part is still found
    /// when it was refused, never asked, a hair elsewhere, a rapid, an arc instead of a line, or
    /// proved at another tolerance.
    #[test]
    fn the_last_check_passes_over_only_the_very_moves_already_proved() {
        // A 20 mm square plate at Z0 under a 6 mm ball.
        let (a, b, c, d) = ([0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]);
        let plate = Facets::new(vec![([a, b, c], 0), ([a, c, d], 0)], 0.001).unwrap();
        let ball = vec![Piece { lift: 0.0, flat: 0.0, corner: 3.0, slope: 0.0, radius: 3.0, part: Part::Flutes }];
        let stack = Stack { pieces: ball.clone(), groups: vec![ball] };
        let from = [5.0, 10.0, 0.5];
        let through = [15.0, 10.0, -1.0];
        let arc = Arc { to: [15.0, 10.0, 0.5], center: [10.0, 10.0, 0.5], normal: [0.0, 0.0, 1.0], ccw: true };
        let proved = Proved::at(TOL);
        let guard = SharedGuard { part: &plate, stack: &stack, region: None, proved: &proved, flag: None };
        let rest =
            |m: &Move, proved: &Proved, tol: f64| verify_rest(&plate, &stack, None, std::slice::from_ref(m), Some(from), tol, proved, Stop::NEVER);
        // The fitter's own proofs: a clear line and arc are noted, a line through the plate isn't.
        assert!(guard.line(from, [15.0, 10.0, 0.5]) && guard.arc(from, &arc) && !guard.line(from, through));
        assert!(proved.holds(from, [15.0, 10.0, 0.5], None, TOL) && proved.holds(from, arc.to, Some(&arc), TOL));
        assert!(rest(&cut(MoveKind::Linear, through), &proved, TOL).is_err());
        // The move through the plate noted as if proved, to see what is passed over and what not.
        let wrong = Proved::at(TOL);
        wrong.keep(from, through, None);
        assert!(rest(&cut(MoveKind::Linear, through), &wrong, TOL).is_ok());
        assert!(rest(&cut(MoveKind::Linear, through), &wrong, 2.0 * TOL).is_err(), "another tolerance");
        assert!(rest(&cut(MoveKind::Rapid, through), &wrong, TOL).is_err(), "a rapid");
        let hair = [15.0, 10.0, -1.0 + f64::EPSILON];
        assert!(rest(&cut(MoveKind::Linear, hair), &wrong, TOL).is_err(), "a hair elsewhere");
        let low = Arc { to: [15.0, 10.0, -1.0], center: [10.0, 10.0, -1.0], normal: [0.0, 0.0, 1.0], ccw: true };
        let curved = MoveKind::Arc { center: low.center, normal: low.normal, ccw: low.ccw };
        assert!(rest(&cut(curved, low.to), &wrong, TOL).is_err(), "an arc between the same ends");
        assert!(verify(&plate, &stack, None, &[cut(MoveKind::Linear, through)], Some(from), TOL, Stop::NEVER).is_err(), "the whole check");
    }
}
