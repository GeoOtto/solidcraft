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
//! What [`Remaining`] says narrows the area cleared, and tells an adaptive where the whole tool
//! can come straight down with no material under or beside it ([`open_round`]): there it does, and
//! the helix is for what is closed all round. No move is turned into a rapid and no link stays
//! down because of it. A closed piece with no room for the helix is left with its
//! [`FindingKind::NoEntry`] finding, as any adaptive piece is.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, Passes};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::adaptive::{self, Area, Entry, FrontStyle};
use crate::face::RUN_OUT;
use crate::fixtures::{Column, KeepOut};
use crate::link::TOL_LINK;
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions_until, segment_band};
use crate::pocket;
use crate::remaining::{Remaining, combine, grown, meet, section_of, to_clear};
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
/// material), so the first cuts in from the air are side cuts, not full slots. With `remaining`
/// the air is what that leaves open ([`open_round`]), and `stock` says only the tool's width.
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
        // What stands over this depth, the depths above included: the tool comes down past it all.
        let open = match (remaining, &section, stock) {
            (Some(rem), Some(section), Some(st)) if !section.is_empty() => {
                let over = section_of(rem, z, passes.top.max(top), SECTION_TOL)?;
                let clear = |area: Vec<Region2>| match keep.as_deref() {
                    Some(keep) => keep.clear_of(kernel, area, z),
                    None => Ok(area),
                };
                open_round(kernel, &centres, (section, r), (&over, st.reach(z).max(r)), &clear, stop)?
            }
            _ => None,
        };
        let (area, open, cut_in) = match (open, &section) {
            (Some(Round { area, open, way_in }), _) => (area, Some(open), way_in),
            (None, Some(section)) => (to_clear(kernel, &centres, section, r)?, None, None),
            (None, None) => (centres.clone(), None, None),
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
            // Less the fixtures' keep-out, as the area is.
            Some(_) if remaining.is_some() => open.map(|open| meet(kernel, &open, &area)).transpose()?,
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
        let level = match steered
            .as_mut()
            .map(|s| s.level(kernel, &area, material, cutter, z, ae, feeds, &entry, stop, (air, cut_in.is_some())))
            .transpose()?
        {
            Some(Some(level)) => Ok(level),
            _ => {
                let way_in = match (cut_in, air) {
                    (Some(w), Some(open)) => Some(opening(kernel, meet(kernel, &w, &area)?, open, r)?).filter(|w| !w.is_empty()),
                    _ => None,
                };
                adaptive::clear_level_landing(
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
                    (way_in.as_deref().or(air), way_in.is_some().then_some(air).flatten()),
                    &adaptive::Kept::default(),
                )
                .map(|c| (c.moves, c.findings))
            }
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

/// Where a level of rest machining runs when the tool comes straight down beside what is left.
struct Round {
    area: Vec<Region2>,
    /// The part of it where the whole tool is clear of all that stands.
    open: Vec<Region2>,
    /// The part where only the flutes are clear of what the level cuts, when a wide shank or holder
    /// makes that more. Every piece of it has an open place to come down in
    /// ([`adaptive::clear_level_landing`]).
    way_in: Option<Vec<Region2>>,
}

/// The tool centres of `centres` a level of rest machining runs over when the tool can come straight
/// down beside what is left. They are those the flutes, of radius `r`, touch `section`, the material of
/// the level, from, with a strip beside them; and the open places by it, where nothing that stands
/// `over` the depth is within `reach` of the tool's center. Where a wide shank or holder keeps those
/// farther off it is only one of them for each piece, and a way in. `clear` takes away what is kept off
/// for other reasons. `None` where nothing is open, or the kernel can't tell: then the level is entered
/// by its helix.
fn open_round<K: Regions>(
    kernel: &K,
    centres: &[Region2],
    (section, r): (&[Region2], f64),
    (over, reach): (&[Region2], f64),
    clear: &dyn Fn(Vec<Region2>) -> Result<Vec<Region2>, ToolpathError>,
    stop: Stop,
) -> Result<Option<Round>, ToolpathError> {
    let made = || -> Result<_, ToolpathError> {
        let wide = reach > r + RUN_OUT;
        let place = if wide { RUN_OUT.max(0.5 * r) } else { 0.5 * RUN_OUT };
        let closed = grown(kernel, over, reach + TOL_LINK)?;
        stop.check()?;
        let near = clear(to_clear(kernel, centres, section, reach + TOL_LINK + 2.0 * place)?)?;
        stop.check()?;
        let open = combine(kernel, &near, &closed, BoolOp::Cut)?;
        if open.is_empty() {
            return Ok(None);
        }
        let touching = to_clear(kernel, centres, section, r)?;
        if !wide {
            return Ok(Some(Round { area: combine(kernel, &touching, &near, BoolOp::Union)?, open, way_in: None }));
        }
        let beside = clear(to_clear(kernel, centres, section, r + TOL_LINK + RUN_OUT)?)?;
        let ways = ways_in(kernel, &beside, &near, &open, (r, place), stop)?;
        if ways.is_empty() {
            return Ok(None);
        }
        // A strip with no open place in it is no way in: its piece is ramped into as it always was.
        let round = opening(kernel, combine(kernel, &beside, &ways, BoolOp::Union)?, &open, r)?;
        let cutting = grown(kernel, section, r + TOL_LINK)?;
        let way_in = opening(kernel, combine(kernel, &round, &cutting, BoolOp::Cut)?, &open, r)?;
        if way_in.is_empty() {
            return Ok(None);
        }
        Ok(Some(Round { area: combine(kernel, &touching, &round, BoolOp::Union)?, open, way_in: Some(way_in) }))
    };
    match made() {
        Ok(made) => Ok(made),
        Err(ToolpathError::Cancelled) => Err(ToolpathError::Cancelled),
        Err(_) => Ok(None),
    }
}

/// Those of `pieces` with room in them for the tool, of radius `r`, to come down in `open`.
fn opening<K: Regions>(kernel: &K, pieces: Vec<Region2>, open: &[Region2], r: f64) -> Result<Vec<Region2>, ToolpathError> {
    let mut opening = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let room: f64 = meet(kernel, open, std::slice::from_ref(&piece))?.iter().map(Region2::area).sum();
        if room > adaptive::AIR_MIN_AREA * r * r {
            opening.push(piece);
        }
    }
    Ok(opening)
}

/// How many places a way in to one piece is looked for at ([`ways_in`]).
const WAYS_TRIED: usize = 6;

/// One straight way from `open` to each of `pieces`, inside `near`: the shortest there is room for, half
/// the tool wide, with a round place of radius `place` at its open end. A piece with none is left out.
/// A way may run through another piece's stock: `near` is where the level runs its tool, so that stock
/// is cut at this depth all the same, a pass at a time from the open side, and the way in is only what
/// lies clear of it.
fn ways_in<K: Regions>(
    kernel: &K,
    pieces: &[Region2],
    near: &[Region2],
    open: &[Region2],
    (r, place): (f64, f64),
    stop: Stop,
) -> Result<Vec<Region2>, ToolpathError> {
    let half = 0.25 * r;
    let sides = |of: &[Region2]| -> Vec<Seg2> { of.iter().flat_map(Region2::loops).flat_map(|l| l.segs.iter().copied()).collect() };
    let places = |of: &[Seg2]| -> Vec<Vec2> { of.iter().flat_map(|s| [s.start(), s.point_at(0.5)]).collect() };
    let nearest =
        |of: &[Seg2], p: Vec2| -> Option<Vec2> { of.iter().map(|s| s.point_at(s.closest_param(p))).min_by(|a, b| a.dist(p).total_cmp(&b.dist(p))) };
    let of_open = sides(open);
    let mut ways: Vec<Region2> = Vec::new();
    for piece in pieces {
        stop.check()?;
        let piece = std::slice::from_ref(piece);
        let of_piece = sides(piece);
        // From the open place to the piece, the shortest first.
        let from_piece = places(&of_piece).into_iter().filter_map(|q| nearest(&of_open, q).map(|p| (p, q)));
        let from_open = places(&of_open).into_iter().filter_map(|p| nearest(&of_piece, p).map(|q| (p, q)));
        let mut found: Vec<(Vec2, Vec2)> = from_piece.chain(from_open).collect();
        found.sort_by(|a, b| a.0.dist(a.1).total_cmp(&b.0.dist(b.1)));
        let mut tried: Vec<Vec2> = Vec::new();
        for (p, q) in found {
            if tried.len() >= WAYS_TRIED {
                break;
            }
            let Some(way) = (q - p).normalized() else { continue };
            if tried.iter().any(|t| t.dist(p) < r) {
                continue;
            }
            tried.push(p);
            let land = p - way * place;
            let down = Region2 { outer: Loop2::circle(land, place), holes: Vec::new() };
            let whole: f64 = meet(kernel, open, std::slice::from_ref(&down))?.iter().map(Region2::area).sum();
            if whole < 0.9 * down.area() {
                continue;
            }
            let lane = segment_band(&Seg2::Line { a: land, b: q + way * half }, half)?;
            let lane = combine(kernel, &lane, &[down], BoolOp::Union)?;
            let through = meet(kernel, near, &lane)?.into_iter().find_map(|part| {
                let part = vec![part];
                let joins = |to: &[Region2]| meet(kernel, &part, to).is_ok_and(|m| !m.is_empty());
                (joins(open) && joins(piece)).then_some(part)
            });
            if let Some(part) = through {
                ways = if ways.is_empty() { part } else { combine(kernel, &ways, &part, BoolOp::Union)? };
                break;
            }
        }
    }
    Ok(ways)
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
    /// The level `z`, or `None` where today's passes are to cut it. `wide` where a shank or holder makes
    /// `air` less than the flutes would ([`crate::steer::Laid::wide`]).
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
        (air, wide): (Option<&[Region2]>, bool),
    ) -> Result<Option<(Vec<Move>, Vec<Finding>)>, ToolpathError> {
        let alike = self.laid.as_ref().is_some_and(|((a, m, b), _)| a == area && m.as_deref() == material && b.as_deref() == air);
        if !alike {
            // Not known, stock stands wherever the tool reaches.
            let everywhere = match material {
                Some(_) => Vec::new(),
                None => adaptive::grow(kernel, area, cutter.radius, stop)?,
            };
            let stands = material.unwrap_or(&everywhere);
            let laid = crate::steer::laid(kernel, area, stands, cutter, ae, feeds, entry, stop, air.unwrap_or(&[]), &|_| {})
                .map(|l| if wide { l.wide(air.unwrap_or(&[]), ae) } else { l });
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
/// over its whole height (a superset; not read by rest machining, which has the stock itself), its
/// top, and the tool as bands over its tip.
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
    // The rings are the same at every depth that clears the same area.
    let mut last: Option<(Vec<Region2>, pocket::Plan)> = None;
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
        let level = Passes { top: from, bottom: z, stepdown: (from - z).max(crate::geom2::TOL), ..passes.clone() };
        let plan = match last.take().filter(|(of, _)| *of == area) {
            Some((_, plan)) => Ok(plan),
            None => {
                let grown = offset_regions_until(kernel, &area, d, stop)?;
                pocket::Plan::of(kernel, &grown, cutter, &level, false, stop)
            }
        };
        let cut = plan.and_then(|plan| {
            let cut = pocket::cut_plan(kernel, &plan, cutter, &level, feeds, None, stop);
            last = Some((area.clone(), plan));
            cut
        });
        match cut {
            Ok((level, _)) => {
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
