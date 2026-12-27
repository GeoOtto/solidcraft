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
use crate::fixtures::{Column, KeepOut};
use crate::link::TOL_LINK;
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions_until};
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
    stock: Option<&Beside<'_>>,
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
    let centres = offset_regions_until(kernel, floor, -(r + passes.radial_stock_to_leave), stop)?;
    if centres.is_empty() {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    // The tool centres that keep every part of the tool clear of the stock's column, by the
    // reach the tool comes down beside the stock with (worked out once for each reach).
    let mut beside: Vec<(f64, Vec<Region2>)> = Vec::new();
    let mut moves: Vec<Move> = Vec::new();
    let mut findings = Vec::new();
    let mut z_above = passes.top.max(top);
    let mut from = passes.top;
    let mut steered = (style == FrontStyle::Steered).then(Steered::default);
    let style = if steered.is_some() { FrontStyle::Sharp } else { style };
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
        let air = match stock {
            Some(st) => {
                let reach = st.reach(z);
                let clear = match beside.iter().find(|(r, _)| *r == reach) {
                    Some((_, b)) => b.clone(),
                    None => {
                        let b = offset_regions_until(kernel, st.outline, reach + TOL_LINK, stop)?;
                        beside.push((reach, b.clone()));
                        b
                    }
                };
                Some(kernel.region_boolean(&area, &clear, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?)
            }
            None => None,
        };
        let material = section.as_deref().or(stock.map(|st| st.outline));
        let air = air.as_deref().filter(|a| !a.is_empty());
        let none = |_: f64| {};
        let level = match steered.as_mut().map(|s| s.level(kernel, &area, material, cutter, z, ae, feeds, &entry, stop, air)).transpose()? {
            Some(Some(level)) => Ok(level),
            _ => adaptive::clear_level_air(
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
                air,
            ),
        };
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
    findings.extend(steered.and_then(|s| s.given_up).map(|(at, why)| Finding { at, kind: FindingKind::note(why, &[at[2]]) }));
    Ok((moves, findings))
}

/// The levels [`crate::steer`] cuts of one operation (the trial switch).
#[derive(Default)]
struct Steered {
    /// The passes of the level before, with what they were laid for: most levels are alike.
    laid: Option<(LaidFor, crate::steer::Laid)>,
    /// Where a level was first left to today's passes, and what is said of it.
    given_up: Option<([f64; 3], &'static str)>,
}

/// The tool centres, the stock, and the air a level was laid for.
type LaidFor = (Vec<Region2>, Option<Vec<Region2>>, Option<Vec<Region2>>);

impl Steered {
    /// The level `z`, or `None` where today's passes are to cut it.
    #[allow(clippy::too_many_arguments)]
    fn level<K: Regions>(
        &mut self,
        kernel: &K,
        area: &[Region2],
        material: Option<&[Region2]>,
        cutter: Cutter,
        z: f64,
        ae: f64,
        feeds: &Feeds,
        entry: &Entry,
        stop: Stop,
        air: Option<&[Region2]>,
    ) -> Result<Option<(Vec<Move>, Vec<Finding>)>, ToolpathError> {
        let alike = self.laid.as_ref().is_some_and(|((a, m, b), _)| a == area && m.as_deref() == material && b.as_deref() == air);
        if !alike {
            // Not known, stock stands wherever the tool reaches.
            let everywhere = match material {
                Some(_) => Vec::new(),
                None => adaptive::grow(kernel, area, cutter.radius, stop)?,
            };
            let stands = material.unwrap_or(&everywhere);
            let laid = crate::steer::laid(kernel, area, stands, cutter, ae, feeds, entry, stop, air.unwrap_or(&[]), &|_| {});
            self.laid = match laid {
                Ok(laid) => Some(((area.to_vec(), material.map(<[Region2]>::to_vec), air.map(<[Region2]>::to_vec)), laid)),
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
                Err(why) => {
                    log::warn!("the new Adaptive passes made nothing at height {z:.4} mm: {why}");
                    let at = area.first().and_then(|r| r.outer.segs.first()).map_or([0.0, 0.0, z], |s| [s.start().x, s.start().y, z]);
                    self.given_up.get_or_insert((at, crate::rough3d::steered_note(&why)));
                    None
                }
            };
        }
        Ok(self.laid.as_ref().map(|(_, laid)| laid.at(z, feeds, entry).0).map(|c| (c.moves, c.findings)))
    }
}

/// The stock a level is entered beside ([`adaptive_levels`] from outside the stock): its outline
/// over its whole height (a superset), its top, and the tool as bands over its tip.
pub(crate) struct Beside<'a> {
    pub outline: &'a [Region2],
    pub top: f64,
    pub column: Column,
}

impl Beside<'_> {
    /// How far off the stock's column the tool centre must come down to cut at `z`: the widest
    /// part of the tool that reaches down beside the stock (Verify Vera's #147 rule, every tool
    /// part): each band whose bottom is below the stock top at that depth, so a shank or holder
    /// wider than the flutes keeps the descent off the stock wall as well. A band whose bottom is
    /// at that depth counts too, so a level at the stock top still keeps the flutes off it.
    pub fn reach(&self, z: f64) -> f64 {
        let depth = self.top - z;
        self.column.bands.iter().filter(|b| b.low <= depth).map(|b| b.radius).fold(0.0, f64::max)
    }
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
    let centres = offset_regions_until(kernel, floor, -d, stop)?;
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
        let grown = offset_regions_until(kernel, &area, d, stop)?;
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

#[cfg(test)]
mod tests {
    use super::Beside;
    use crate::fixtures::{Band, Column};

    #[test]
    fn the_reach_at_the_stock_top_is_the_flutes() {
        // Flutes radius 5 up to 10, a shank radius 8 above (Verify Vera on #387: a level at the
        // stock top read no reach at all).
        let column = Column {
            bands: vec![Band { low: 0.0, high: 10.0, radius: 5.0 }, Band { low: 10.0, high: 40.0, radius: 8.0 }],
            shank_to: 40.0,
            holder: false,
        };
        let beside = Beside { outline: &[], top: 1.0, column };
        assert_eq!(beside.reach(1.0), 5.0);
        assert_eq!(beside.reach(-5.0), 5.0);
        assert_eq!(beside.reach(-9.0), 8.0);
        assert_eq!(beside.reach(-20.0), 8.0);
    }
}
