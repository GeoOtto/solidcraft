//! Drilling: one canned cycle per hole, holes visited nearest-first. The post expands or emits
//! each cycle (G81, G83, G84, ...).

use cad_values::Vec2;
use solidcraft_cam_model::{DrillCycle, Finding, FindingKind, Move, MoveKind, Tool};
use solidcraft_math::prelude::*;

use crate::ToolpathError;

/// A hole to drill: its axis position in the frame's XY plane, the Z of its top and how deep it
/// goes below that (mm, positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hole {
    pub at: Vec2,
    pub top: f64,
    pub depth: f64,
}

/// How much deeper than each hole the cycle goes (mm): the tool's point length
/// `(diameter / 2) / tan(tip_angle / 2)` when `tip_through` (not for a tap, whose depth is the
/// thread's), plus `break_through`.
///
/// # Errors
/// A `break_through` that is negative or not finite, or `tip_through` with a tool that has no
/// usable tip angle (`Parameter`, as a chamfer names it).
pub fn extra_depth(cycle: DrillCycle, tip_through: bool, break_through: f64, tool: &Tool) -> Result<f64, ToolpathError> {
    if !(break_through.is_finite() && break_through >= 0.0) {
        return Err(ToolpathError::Parameter { name: "break through", value: break_through });
    }
    let point = if tip_through && !matches!(cycle, DrillCycle::Tap { .. }) {
        let Some(tip) = tool.tip_angle else {
            return Err(ToolpathError::Parameter { name: "tool tip angle (none)", value: f64::NAN });
        };
        if !(tip.is_finite() && tip > 1e-3 && tip <= std::f64::consts::PI) {
            return Err(ToolpathError::Parameter { name: "tool tip angle", value: tip });
        }
        (tool.diameter / 2.0) / (tip / 2.0).tan()
    } else {
        0.0
    };
    if !point.is_finite() {
        return Err(ToolpathError::Parameter { name: "tool diameter", value: tool.diameter });
    }
    Ok(point + break_through)
}

/// Notes for a cycle that goes `extra` mm past each hole's floor (Verify Vera and Bench Ben,
/// #166), whichever setting the extra came from (the point length, the break through, or a
/// tap's break through). The R plane and peck counts follow the new depth; these only name what
/// the deeper cycle may reach, one note per hole at most:
/// - a blind hole (its floor above `stock_bottom`): the cycle goes on into the part under the
///   hole's floor. At the hole's floor.
/// - else a cycle bottom below `stock_bottom` with no workholding modelled (`has_workholding`
///   false): it drills through into what is under the part, and nothing under it is modelled.
///   At the cycle's bottom.
pub fn through_findings(holes: &[Hole], extra: f64, stock_bottom: f64, has_workholding: bool) -> Vec<Finding> {
    let mut found = Vec::new();
    // A flat-bottom (180°) tool's point length rounds to a hair above 0: not deeper.
    if extra <= THROUGH_TOL {
        return found;
    }
    for h in holes {
        let floor = h.top - h.depth;
        let bottom = floor - extra;
        if floor > stock_bottom + THROUGH_TOL {
            let text = format!("Drilled {extra:.2} mm past the floor of a blind hole");
            found.push(Finding { at: [h.at.x, h.at.y, floor], kind: FindingKind::Note { text } });
        } else if bottom < stock_bottom - THROUGH_TOL && !has_workholding {
            let text = format!("Drills {:.2} mm through the bottom of the stock; nothing under the part is modelled", stock_bottom - bottom);
            found.push(Finding { at: [h.at.x, h.at.y, bottom], kind: FindingKind::Note { text } });
        }
    }
    found
}

/// How far a hole's floor may sit from the stock's bottom and still count as through (mm).
pub const THROUGH_TOL: f64 = 1e-3;

/// Clearance plane above the stock top when the operation names none (mm).
pub const DEFAULT_CLEARANCE_ABOVE: f64 = 15.0;
/// Retract (R) plane above each hole's top when the operation names none (mm).
pub const DEFAULT_RETRACT_ABOVE: f64 = 2.5;

/// The moves for `holes` with `cycle`: rapid at the absolute `clearance` Z (above everything the
/// tool passes over, the stock top included; never below the highest hole's R plane) to each
/// hole, then one [`MoveKind::Cycle`] whose `to` is the hole's top, `depth` the depth below it
/// and `retract` the absolute Z of the R plane (`retract_above` the top), fed at `feed` (mm/min,
/// the operation's plunge feed: the cycle's feed into the hole; a post makes a tap's feed from
/// its pitch).
pub fn drill(holes: &[Hole], cycle: DrillCycle, clearance: f64, retract_above: f64, feed: f64) -> Result<Vec<Move>, ToolpathError> {
    if holes.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if !(feed.is_finite() && feed > 0.0) {
        return Err(ToolpathError::Parameter { name: "drilling feed", value: feed });
    }
    if !(retract_above.is_finite() && retract_above > 0.0) {
        return Err(ToolpathError::Parameter { name: "retract height above the hole", value: retract_above });
    }
    if !clearance.is_finite() {
        return Err(ToolpathError::Parameter { name: "clearance height", value: clearance });
    }
    check_cycle(cycle)?;
    for h in holes {
        if !(h.at.x.is_finite() && h.at.y.is_finite() && h.top.is_finite()) {
            return Err(ToolpathError::Parameter { name: "hole position", value: f64::NAN });
        }
        if !(h.depth.is_finite() && h.depth > 0.0) {
            return Err(ToolpathError::Parameter { name: "hole depth", value: h.depth });
        }
    }
    let highest_r = holes.iter().map(|h| h.top + retract_above).fold(f64::NEG_INFINITY, f64::max);
    if clearance < highest_r {
        return Err(ToolpathError::Parameter { name: "clearance height (below a hole's retract plane)", value: clearance });
    }
    let axis = [0.0, 0.0, 1.0];
    let mut moves = Vec::with_capacity(holes.len() * 2 + 1);
    for h in nearest_order(holes) {
        moves.push(Move { kind: MoveKind::Rapid, to: [h.at.x, h.at.y, clearance], axis, feed: 0.0 });
        moves.push(Move { kind: MoveKind::Cycle { cycle, depth: h.depth, retract: h.top + retract_above }, to: [h.at.x, h.at.y, h.top], axis, feed });
    }
    Ok(moves)
}

fn check_cycle(cycle: DrillCycle) -> Result<(), ToolpathError> {
    let (name, v, positive) = match cycle {
        DrillCycle::Drill { dwell_s } | DrillCycle::Bore { dwell_s } => ("dwell", dwell_s, false),
        DrillCycle::Peck { peck } | DrillCycle::ChipBreak { peck } => ("peck depth", peck, true),
        DrillCycle::Tap { .. } => return Ok(()),
    };
    if !v.is_finite() || v < 0.0 || (positive && v == 0.0) {
        return Err(ToolpathError::Parameter { name, value: v });
    }
    Ok(())
}

/// `holes` from the first, each next one the nearest not yet visited.
pub fn nearest_order(holes: &[Hole]) -> Vec<Hole> {
    let mut left: Vec<Hole> = holes.to_vec();
    let mut out = Vec::with_capacity(left.len());
    let mut at = match left.first() {
        Some(h) => h.at,
        None => return out,
    };
    while !left.is_empty() {
        let mut best = (0, f64::INFINITY);
        for (i, h) in left.iter().enumerate() {
            let d = h.at.dist(at);
            if d < best.1 {
                best = (i, d);
            }
        }
        let h = left.swap_remove(best.0);
        at = h.at;
        out.push(h);
    }
    out
}
