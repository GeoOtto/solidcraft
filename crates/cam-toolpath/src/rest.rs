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
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::adaptive::{self, Area, Entry, FrontStyle};
use crate::fixtures::KeepOut;
use crate::link::TOL_LINK;
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions};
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
    adaptive_levels(kernel, floor, cutter, passes, ae, feeds, style, Some(remaining), None, None, stop)
}

/// The level loop of [`adaptive_rest`], also run without `remaining` (every level cleared whole),
/// with `keep` (the fixtures' keep-out taken away from each level's tool centres), and with
/// `stock` (entered from outside the stock: cam-plan "Plan - 2D adaptive from outside the
/// stock"). `stock` is a superset of the stock's outline over its whole height (the box): each
/// level's tool centres farther than the tool radius and [`TOL_LINK`] from it are air the tool
/// comes straight down into ([`adaptive::clear_level_air`]); the keep-out has already been
/// taken from them, and the engagement is measured against the stock (a superset of the
/// material), so the first cuts in from the air are side cuts, not full slots.
#[allow(clippy::too_many_arguments)]
pub(crate) fn adaptive_levels<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    ae: f64,
    feeds: &Feeds,
    style: FrontStyle,
    remaining: Option<&dyn Remaining>,
    mut keep: Option<&mut KeepOut<'_>>,
    stock: Option<&[Region2]>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    let r = cutter.radius;
    let levels = depth_levels(passes)?;
    let top = match remaining {
        Some(rem) => match rem.top() {
            Some(t) => t,
            None => return Ok((Vec::new(), Vec::new())),
        },
        None => passes.top,
    };
    let centres = offset_regions(kernel, floor, -(r + passes.radial_stock_to_leave))?;
    if centres.is_empty() {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    // The tool centres that keep every part of the tool clear of the stock's column.
    let beside = match stock {
        Some(s) => Some(offset_regions(kernel, s, r + TOL_LINK)?),
        None => None,
    };
    let mut moves: Vec<Move> = Vec::new();
    let mut findings = Vec::new();
    let mut z_above = passes.top.max(top);
    let mut from = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        stop.check()?;
        let section = match remaining {
            Some(rem) => Some(section_of(rem, z, z_above, SECTION_TOL)?),
            None => None,
        };
        z_above = z;
        let area = match &section {
            Some(section) => to_clear(kernel, &centres, section, r)?,
            None => centres.clone(),
        };
        let area = match keep.as_deref_mut() {
            Some(keep) => keep.cut(kernel, area, z, &mut findings)?,
            None => area,
        };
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
        let air = match &beside {
            Some(b) => Some(kernel.region_boolean(&area, b, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?),
            None => None,
        };
        let material = section.as_deref().or(stock);
        let none = |_: f64| {};
        let level = adaptive::clear_level_air(
            kernel,
            Area::ToolCentre(&area),
            material,
            cutter,
            z,
            ae,
            feeds,
            &entry,
            style,
            stop,
            &none,
            adaptive::spreader(),
            air.as_deref().filter(|a| !a.is_empty()),
        );
        match level {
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
    pocket_levels(kernel, floor, cutter, passes, feeds, Some(remaining), None, stop)
}

/// The level loop of [`pocket_rest`], also run without `remaining` (every level cleared whole)
/// and with `keep` (the fixtures' keep-out taken away from each level's tool centres).
#[allow(clippy::too_many_arguments)]
pub(crate) fn pocket_levels<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    mut keep: Option<&mut KeepOut<'_>>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    let r = cutter.radius;
    let d = r + passes.radial_stock_to_leave;
    let levels = depth_levels(passes)?;
    let top = match remaining {
        Some(rem) => match rem.top() {
            Some(t) => t,
            None => return Ok((Vec::new(), Vec::new())),
        },
        None => passes.top,
    };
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
        let area = match remaining {
            Some(rem) => to_clear(kernel, &centres, &section_of(rem, z, z_above, SECTION_TOL)?, r)?,
            None => centres.clone(),
        };
        z_above = z;
        let area = match keep.as_deref_mut() {
            Some(keep) => keep.cut(kernel, area, z, &mut findings)?,
            None => area,
        };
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
