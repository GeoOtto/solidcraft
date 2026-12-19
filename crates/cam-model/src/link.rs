//! The move from one toolpath to the next when the post does not send the tool home between them
//! (same setup, same tool, same work plane, same coolant: Finn's UMC-750 3+2 run, 2026-12-19,
//! PR #538). The post writes it and the simulation checks it from these two functions, so they
//! can never disagree (Verify Vera, #538, as with the #208 rule for a first cycle).
//!
//! The link goes straight up to [`move_on_height`], across at that height, then down to the next
//! toolpath's start. The height is the higher of the two operations' clearance heights, and never
//! lower than either toolpath's highest rapid: each operation's own clearance is where it is safe
//! to cross its own work, and the higher of two is safe over both.

use crate::{Move, MoveKind, OperationKind, Setup, Strategy, Toolpath};

/// The height (along the toolpaths' Z) of the link between `prev` and `next`, or `None` when the
/// post starts `next` afresh (tool home, table turned and clamped again, `G43`): another setup,
/// tool, work plane or coolant, a simultaneous multi-axis operation, or an operation whose
/// clearance height can't be read (drilling, chamfer, probing and the rest store none).
#[must_use]
pub fn move_on_height(prev_setup: &Setup, prev: &Toolpath, next_setup: &Setup, next: &Toolpath) -> Option<f64> {
    if prev_setup.id != next_setup.id || prev.tool != next.tool || prev.coolant != next.coolant || prev.work_plane != next.work_plane {
        return None;
    }
    let a = clearance(prev_setup, prev)?;
    let b = clearance(next_setup, next)?;
    let h = [a, b, top_rapid(prev)?, top_rapid(next)?].into_iter().fold(f64::NEG_INFINITY, f64::max);
    h.is_finite().then_some(h)
}

/// The points the tool rapids through from `from` (where `prev` ended) to `to` (where the next
/// toolpath starts) at link height `h`: up, across, down. Points the tool is already at are left
/// out, so a link from a start that is already high enough begins across.
#[must_use]
pub fn move_on_points(from: [f64; 3], to: [f64; 3], h: f64) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::with_capacity(3);
    let mut at = from;
    for p in [[from[0], from[1], h.max(from[2])], [to[0], to[1], h.max(from[2])], to] {
        let same = (p[0] - at[0]).abs() < 1e-9 && (p[1] - at[1]).abs() < 1e-9 && (p[2] - at[2]).abs() < 1e-9;
        if !same {
            out.push(p);
            at = p;
        }
    }
    out
}

/// The link before `next` as a toolpath of its own, for a check to run: a rapid to where `prev`
/// ended, then [`move_on_points`] (up, across, down to `next`'s start), with `next`'s operation,
/// tool, coolant and work plane. `None` when the post starts `next` afresh. A checker reports
/// what it finds on any of these moves on `next`'s first move: the link is how it is reached.
#[must_use]
pub fn move_on_toolpath(prev_setup: &Setup, prev: &Toolpath, next_setup: &Setup, next: &Toolpath) -> Option<Toolpath> {
    let h = move_on_height(prev_setup, prev, next_setup, next)?;
    let from = toolpath_end(prev)?;
    let to = toolpath_start(next)?;
    let first = next.moves.iter().find(|m| !matches!(m.kind, MoveKind::Section { .. }))?;
    let moves = std::iter::once(from).chain(move_on_points(from, to, h)).map(|p| Move { axis: first.axis, ..Move::rapid(p) }).collect();
    Some(Toolpath {
        operation: next.operation.clone(),
        tool: next.tool.clone(),
        spindle_rpm: next.spindle_rpm,
        coolant: next.coolant,
        work_plane: next.work_plane,
        moves,
        findings: Vec::new(),
    })
}

/// Where a toolpath starts: its first rapid's end, or a first cycle's first hole at its R plane.
#[must_use]
pub fn toolpath_start(tp: &Toolpath) -> Option<[f64; 3]> {
    let first = tp.moves.iter().find(|m| !matches!(m.kind, MoveKind::Section { .. }))?;
    match &first.kind {
        MoveKind::Rapid => Some(first.to),
        MoveKind::Cycle { retract, .. } => Some([first.to[0], first.to[1], *retract]),
        _ => None,
    }
}

/// Where a toolpath leaves the tool: its last move's end, or after a last cycle its last hole at
/// the R plane (the tool is there or straight above it, so the link's rise covers both).
#[must_use]
pub fn toolpath_end(tp: &Toolpath) -> Option<[f64; 3]> {
    let last = tp.moves.iter().rev().find(|m| !matches!(m.kind, MoveKind::Section { .. }))?;
    match &last.kind {
        MoveKind::Cycle { retract, .. } => Some([last.to[0], last.to[1], retract.max(last.to[2])]),
        _ => Some(last.to),
    }
}

/// The operation's clearance height, read from its passes; `None` for a strategy that stores
/// none, an operation not in the setup, or a simultaneous multi-axis one (always started afresh).
fn clearance(setup: &Setup, tp: &Toolpath) -> Option<f64> {
    let op = setup.operations.iter().find(|o| o.id == tp.operation)?;
    let s = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(_) => return None,
    };
    let p = match s {
        Strategy::Face { passes }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. }
        | Strategy::Adaptive3d { passes, .. }
        | Strategy::Parallel3d { passes, .. }
        | Strategy::Scallop3d { passes, .. }
        | Strategy::Pencil3d { passes, .. }
        | Strategy::Contour3d { passes, .. }
        | Strategy::SteepShallow3d { passes, .. }
        | Strategy::Bore { passes, .. }
        | Strategy::Trace { passes, .. } => passes,
        _ => return None,
    };
    p.clearance_height.is_finite().then_some(p.clearance_height)
}

/// The highest rapid of a toolpath (a rapid's end, or a cycle's R plane); `None` when it has a
/// move the link can't see past (a probe, manual NC or engraving cycle) or no rapid at all.
fn top_rapid(tp: &Toolpath) -> Option<f64> {
    let mut top = None::<f64>;
    for m in &tp.moves {
        let z = match &m.kind {
            MoveKind::Rapid => m.to[2],
            MoveKind::Cycle { retract, .. } => retract.max(m.to[2]),
            MoveKind::Linear | MoveKind::Arc { .. } | MoveKind::Section { .. } => continue,
            _ => return None,
        };
        top = Some(top.map_or(z, |t| t.max(z)));
    }
    top.filter(|t| t.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_goes_up_across_then_down() {
        assert_eq!(move_on_points([0.0, 0.0, 1.0], [10.0, 0.0, 2.0], 15.0), vec![[0.0, 0.0, 15.0], [10.0, 0.0, 15.0], [10.0, 0.0, 2.0]]);
        // Already high enough: across at that height, then down.
        assert_eq!(move_on_points([0.0, 0.0, 20.0], [10.0, 0.0, 2.0], 15.0), vec![[10.0, 0.0, 20.0], [10.0, 0.0, 2.0]]);
        // Start straight over the end: just down.
        assert_eq!(move_on_points([10.0, 0.0, 15.0], [10.0, 0.0, 2.0], 15.0), vec![[10.0, 0.0, 2.0]]);
    }
}
