//! 2.5D rest machining (cam-plan "Plan - 2.5D rest machining (2026-12-06)"): a 2D adaptive or a
//! 2D pocket that clears, at each depth, only where the operations before it left material.
//!
//! Per level `z`, the material is read in the band from `z` up to the level above (or, for the
//! first, up to the higher of the operation's top and the material's top): the band rule Verify
//! Vera set for rest, so material left between two levels is cleared at the lower one. The tool
//! centres that could touch it ([`to_clear`]) are cleared with [`adaptive::clear_level`], and the
//! engagement is measured against that material (a superset: more measured, never less). The
//! pocket clears the same tool centres with its rings, planned per level.
//!
//! Each level comes down from the last level that was cut everywhere it had material: a level
//! that left a piece uncut (no room for the helix) is not taken as cleared, so the next level's
//! descent starts above it.
//!
//! What [`Remaining`] says narrows the area cleared and nothing else: no move is turned into a
//! rapid, no link stays down and no descent is placed because of it. A rest piece with no room
//! for the entry helix is left with its [`FindingKind::NoEntry`] finding, as any adaptive
//! piece is.

use cad_values::Region2;
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, Passes};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::adaptive::{self, Area, Entry, FrontStyle};
use crate::offset::offset_regions;
use crate::pocket;
use crate::remaining::{Remaining, section_of, to_clear};
use crate::{Cutter, Feeds, Stop, ToolpathError, check_passes, depth_levels};

/// How much wider than the true material a section is read (mm): the in-process stock's own
/// cells are coarser, so this only rounds the band's outline.
pub const SECTION_TOL: f64 = 0.01;

/// 2D adaptive clearing of `floor` (pocket floors, islands as holes) with `passes`, at radial
/// width `ae`, only where `remaining` holds material: per level, the tool centres within the
/// tool radius of the material in that level's band. A level with nothing to cut makes no
/// moves; with nothing left anywhere the toolpath is empty.
///
/// # Errors
/// Bad passes or width, a section `remaining` refuses ([`ToolpathError::Remaining`]), or a
/// kernel refusal. A level whose every piece has no room for the helix is a finding, not an
/// error.
#[allow(clippy::too_many_arguments)]
pub fn adaptive_rest<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    ae: f64,
    feeds: &Feeds,
    style: FrontStyle,
    remaining: &dyn Remaining,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    let r = cutter.radius;
    let levels = depth_levels(passes)?;
    let Some(top) = remaining.top() else { return Ok((Vec::new(), Vec::new())) };
    let centres = offset_regions(kernel, floor, -(r + passes.radial_stock_to_leave))?;
    if centres.is_empty() {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    let mut moves: Vec<Move> = Vec::new();
    let mut findings = Vec::new();
    let mut z_above = passes.top.max(top);
    let mut from = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        stop.check()?;
        let section = section_of(remaining, z, z_above, SECTION_TOL)?;
        z_above = z;
        let area = to_clear(kernel, &centres, &section, r)?;
        if area.is_empty() {
            continue;
        }
        let entry = Entry {
            from,
            ramp_angle: passes.ramp_angle,
            helix_diameter: passes.helix_diameter,
            retract_height: passes.retract_height,
            clearance_height: passes.clearance_height,
            radial_stock: passes.radial_stock_to_leave,
        };
        match adaptive::clear_level(kernel, Area::ToolCentre(&area), Some(&section), cutter, z, ae, feeds, &entry, style, stop) {
            Ok((level, found)) => {
                let whole = !found.iter().any(|f| matches!(f.kind, FindingKind::NoEntry { .. }));
                push_level(&mut moves, level, i, levels.len());
                findings.extend(found);
                // Cut everywhere it had material: the next level comes down from here.
                if whole {
                    from = z;
                }
            }
            Err(ToolpathError::NoEntry { x, y, helix_diameter }) => {
                findings.push(Finding { at: [x, y, z], kind: FindingKind::NoEntry { helix_diameter } });
            }
            Err(e) => return Err(e),
        }
    }
    Ok((moves, findings))
}

/// 2D pocket clearing of `floor` (pocket floors, islands as holes) with `passes`, only where
/// `remaining` holds material: per level, the rings of the tool centres within the tool radius
/// of the material in that level's band (read as [`adaptive_rest`] reads it), each level ramped
/// into from the level above it. A level with nothing to cut makes no moves.
///
/// The rings are those [`pocket::pocket`] makes for the floor `A ⊕ d` (A the tool centres to
/// clear, `d` the tool radius plus the radial stock): its tool-centre region `(A ⊕ d) ⊖ d` holds
/// A and lies inside the operation's own tool-centre region `floor ⊖ d`, so the rings clear all
/// of A and never come nearer a wall than the full pocket's.
///
/// # Errors
/// Bad passes, a section `remaining` refuses ([`ToolpathError::Remaining`]), or a kernel
/// refusal. Material the rings cannot reach is an [`FindingKind::Unreached`] finding.
pub fn pocket_rest<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    feeds: &Feeds,
    remaining: &dyn Remaining,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    let r = cutter.radius;
    let d = r + passes.radial_stock_to_leave;
    let levels = depth_levels(passes)?;
    let Some(top) = remaining.top() else { return Ok((Vec::new(), Vec::new())) };
    let centres = offset_regions(kernel, floor, -d)?;
    if centres.is_empty() {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    let mut moves: Vec<Move> = Vec::new();
    let mut findings = Vec::new();
    let mut z_above = passes.top.max(top);
    let mut from = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        stop.check()?;
        let section = section_of(remaining, z, z_above, SECTION_TOL)?;
        z_above = z;
        let area = to_clear(kernel, &centres, &section, r)?;
        if area.is_empty() {
            continue;
        }
        let grown = offset_regions(kernel, &area, d)?;
        let level = Passes { top: from, bottom: z, stepdown: (from - z).max(crate::geom2::TOL), ..passes.clone() };
        match pocket::pocket(kernel, &grown, cutter, &level, feeds, stop) {
            Ok(level) => {
                push_level(&mut moves, level, i, levels.len());
                from = z;
            }
            Err(ToolpathError::ToolDoesNotFit | ToolpathError::NoGeometry) => {
                // Rounding of a sliver: the rings found nothing to run.
                if let Some(q) = area.first().and_then(|a| a.outer.segs.first()).map(|s| s.start()) {
                    findings.push(Finding { at: [q.x, q.y, z], kind: FindingKind::Unreached });
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok((moves, findings))
}

/// Appends one level's moves, its section named for the level `i` of `n`.
fn push_level(moves: &mut Vec<Move>, level: Vec<Move>, i: usize, n: usize) {
    let name = format!("depth {}", i + 1);
    let last = i + 1 == n;
    moves.extend(level.into_iter().map(|mut m| {
        if let MoveKind::Section { .. } = m.kind {
            m.kind = MoveKind::Section { name: name.clone(), finishing: last };
        }
        m
    }));
}
