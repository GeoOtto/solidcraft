//! 3D adaptive roughing (George, 2026-12-05: "3D adaptive roughing first"): the part is sliced at
//! levels a stepdown apart, and each level is cleared with the 2D adaptive clearing
//! ([`crate::adaptive::clear_level`]) inside the region where the whole tool, holder included,
//! may stand at that height ([`waterline::level`]), held off the part by its stock to leave.
//!
//! Every level's area is proved on the exact faces with the tool grown by a margin, so each move
//! the clearing makes in it stands at least that margin off the part; a level's area lies inside
//! the one above it, so its entry from the level above is clear too. Links rise above the whole
//! part. Every level's moves, with the link into it, are proved again ([`verify`]) before they are
//! kept: an avoided face is a hard rule (George, 2026-12-06). A level that can't be cleared, or
//! whose moves fail that proof, is left out and named as a finding; the rest is still made.

use solidcraft_cam_model::{BetweenPasses, Finding, FindingKind, Move, MoveKind};
use solidcraft_cam_surface::{Stack, SurfaceError, search::Surface, verify::verify, waterline};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use std::sync::atomic::{AtomicU64, Ordering};

use crate::adaptive::{Area, Cleared, Entry, FrontStyle, Kept, clear_level_kept};
use crate::fixtures::{FIXTURE_SECTION_TOL, Fixtures, avoid_of};
use crate::link::TOL_LINK;
use crate::offset::offset_regions;
use crate::outline::regions_of;
use crate::remaining::{Remaining, section_of, to_clear};
use crate::{Cutter, Feeds, Loop2, Region2, Seg2, Stop, ToolpathError};

/// How far a level's outline stands in from the exact one, in cells: it is traced along the cells
/// and straightened inside them ([`waterline::level`]), so it steps in and out by up to a cell's
/// diagonal. The fit may leave out that much more.
const STEPS: f64 = 1.5;
/// Cells more than this many tolerances wide are said.
const COARSE_CELL: f64 = 1.5;
/// Said where a very big area is read in cells that coarse.
pub const COARSE_NOTE: &str =
    "This area is very big, so its walls may keep up to {} more stock than asked, and slots less than {} wider than the tool are left";

/// Most levels one operation may make.
pub const MAX_LEVELS: usize = 2000;

/// The largest stock skin rest roughing allows for, mm (Verify Vera, 2026-12-10). The stock
/// reader's own bound ([`Remaining::floor_skin`], [`Remaining::wall_skin`]) is used whole up to
/// this, so a floor or wall an earlier tool cut is not gone over again; a coarser stock, whose
/// bound is above it, gets no skin at all and its floors and walls are cut over again in the air
/// (safe, only slower) rather than more than this being left. It never rises without her OK; a
/// finer stock model brings the bound, and so what is left, down by itself.
pub const MAX_SKIN: f64 = 0.5;
/// Most material a rest level may leave on a floor an earlier operation cut, mm: the skin, and
/// never more than a quarter of the stepdown (Verify Vera, 2026-12-06).
pub const MAX_FLOOR_SKIN: f64 = MAX_SKIN;
/// The most of the stock's own skin rest roughing leaves on a wall an earlier tool cut (mm).
pub const MAX_WALL_SKIN: f64 = MAX_SKIN;
/// The most a wall skin may come to with the section's own sample squares on top of the stock's
/// skin, mm (0.024 in; Verify Vera, 2026-12-10): [`MAX_SKIN`] is on the stock's own skin
/// ([`Remaining::wall_skin`]), and what a section at the operation's tolerance adds
/// ([`Remaining::section_spread`]) rides on top of it, but the two together stay at or under
/// this. Over it, no wall skin at all: a coarse-tolerance operation goes round cut walls again
/// in the air rather than more than this being left on one.
pub const MAX_WALL_SKIN_WITH_SECTION: f64 = 0.6;
/// The wall skin allowed for: the stock's `own` and the section's `spread` together, or none
/// when the stock names none, its own is above [`MAX_WALL_SKIN`], or the two together are above
/// [`MAX_WALL_SKIN_WITH_SECTION`].
pub fn wall_skin_allowed(own: f64, spread: f64) -> f64 {
    if own > 0.0 && own <= MAX_WALL_SKIN && own + spread <= MAX_WALL_SKIN_WITH_SECTION { own + spread } else { 0.0 }
}
/// The skin allowed for, of the reader's bound: all of it, or none above [`MAX_SKIN`].
fn skin_allowed(bound: f64) -> f64 {
    if bound <= MAX_SKIN { bound } else { 0.0 }
}
/// A cutter's radius must be more than the wall skin by this (mm) for the skin to be taken off
/// its reach; a smaller cutter reaches as far as its radius.
const MIN_OVER_WALL_SKIN: f64 = 0.05;
/// Tool-centre area (mm2) left out by the wall skin below which nothing is said.
const WALL_SKIN_NOTE_AREA: f64 = 0.01;
/// How far past the skin a place still counts as beside what is cleared, for the same note.
const WALL_SKIN_NOTE_EDGE: f64 = 0.02;
/// The note where rest roughing left a wall's skin alone.
pub const WALL_SKIN_NOTE: &str = "Walls and floors an earlier tool already cut are not gone over again: up to {} may be left beside them";

/// What a 3D adaptive roughing asks for, in the toolpath frame (mm, radians).
#[derive(Clone, Debug, PartialEq)]
pub struct Rough3d {
    /// The stock's top: the first level's entry comes down from here.
    pub top: f64,
    /// The lowest level.
    pub bottom: f64,
    pub stepdown: f64,
    /// Radial width of cut (at most the tool's radius).
    pub ae: f64,
    /// How far a level's area may stand inside the exact one (never outside it).
    pub tolerance: f64,
    pub ramp_angle: Option<f64>,
    pub helix_diameter: Option<f64>,
    /// Asked link heights: links rise to these or above the whole part, whichever is higher.
    pub retract_height: f64,
    pub clearance_height: f64,
    pub style: FrontStyle,
    /// Step up (George, 2026-12-10: "Our 3d adaptive lacks the step up"): after the levels, each
    /// space between two levels is cut again from the bottom up in steps of at most this, only
    /// where the part's slope left steps. `None`: off.
    pub fine_stepdown: Option<f64>,
    /// Flats (George, 2026-12-10: "I also want it to detect where flats are"): heights of flat
    /// faces facing up, the stock to leave on them included; a level is added just above each
    /// one inside the levels' span, so the flat is cleared to its stock.
    pub flats: Vec<f64>,
    /// Heights to step up at between the levels, whatever `fine_stepdown` says: where a radius is left
    /// at the foot of a wall, the ones it is cut at.
    pub foot: Vec<f64>,
    /// Every flat face facing up, whether or not `flats` asks for levels of their own: its
    /// height, and its height with the stock to leave on it. A level that falls on one is lifted
    /// just off it ([`FLAT_ABOVE`]): exactly on it there is no room for the tool, and the whole
    /// stepdown over it was left (Finn, 2026-12-22).
    pub floors: Vec<[f64; 2]>,
    /// The deepest stepdown that keeps the tool's body over the foot of stock its corner leaves along the
    /// walls ([`solidcraft_cam_model::Tool::stepdown_over_foot`]); `None`, no stepdown brings it there.
    pub body_over: Option<f64>,
    /// The deepest stepdown whose next level cuts that foot away ([`solidcraft_cam_model::Tool::stepdown_cutting_foot`]);
    /// `None`, a sharp corner leaves none.
    pub foot_cut: Option<f64>,
    /// How far up from its tip the tool cuts: over that, what stands beside it is rubbed on, not cut.
    /// Infinite, not known.
    pub flutes: f64,
    /// The trial switch: every level is cut by [`crate::steer`], the tool steered by the stock left
    /// standing. What it can't do is cut the way it is with this off, and said ([`STEERED_OFF_NOTE`],
    /// [`STEERED_LEVELS_NOTE`]).
    pub steered: bool,
    /// How the tool goes from one pass to the next at a depth.
    pub between: BetweenPasses,
    /// A level with no way in from outside may cut a lane to the stock's edge past the boundary. Not where
    /// the person picked the faces to cut.
    pub lane: bool,
}

/// The moves and what the strategy has to say about them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roughed {
    pub moves: Vec<Move>,
    pub findings: Vec<Finding>,
}

/// Why no toolpath was made.
#[derive(Debug, thiserror::Error)]
pub enum Rough3dError {
    #[error(transparent)]
    Surface(#[from] SurfaceError),
    #[error(transparent)]
    Toolpath(#[from] ToolpathError),
}

/// How much (mm) the last level may be deeper than its stepdown rather than have a pass of its own.
const LEVEL_SLACK: f64 = 1e-3;

/// The level heights from the top down: a stepdown apart, the last at `bottom`.
pub fn levels(top: f64, bottom: f64, stepdown: f64) -> Result<Vec<f64>, Rough3dError> {
    for (name, v) in [("top", top), ("bottom", bottom), ("stepdown", stepdown)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    if !(stepdown > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepdown", value: stepdown }.into());
    }
    if !(bottom < top) {
        return Err(ToolpathError::Parameter { name: "bottom (below the top)", value: bottom }.into());
    }
    // A depth that divides evenly comes out a hair over in inches: no second pass at the bottom for it.
    let n = ((top - bottom - LEVEL_SLACK) / stepdown).ceil();
    if !(n <= MAX_LEVELS as f64) {
        return Err(ToolpathError::TooManyPasses.into());
    }
    let n = (n as usize).max(1);
    Ok((1..=n).map(|k| if k == n { bottom } else { top - stepdown * k as f64 }).filter(|z| *z >= bottom).collect())
}

/// Material a step-up level leaves when thinner than this many tolerances on each side: two
/// levels' fitted outlines of one wall differ by up to about three tolerances, and a lap round
/// every wall at every step-up level would cut nothing.
const STEP_SLIVER: f64 = 2.0;

/// On a slope a thinner piece is real stock, down to this many tolerances wide: thinner, and it is
/// left for the next step-up level, which finds it wider.
const STEP_SLOPE: f64 = 1.5;

/// How far past a band the part is looked for, in tolerances: the outlines stand off it that much.
const STEP_PAST: f64 = 8.0;

/// How often the way in is halved to find where the tool rests between two heights.
const STEP_HALVES: usize = 8;

/// How far from both heights, as a share of the step, the tool rests on a slope between two levels.
const STEP_BETWEEN: f64 = 0.05;

/// A thin piece no farther than this many of its least widths from what is cut is only the two
/// levels' outlines differing on a wall ([`Job::step_left`]).
const STEP_BESIDE: f64 = 2.0;

/// What a step-up level has to cut ([`Job::step_left`]).
struct StepLeft {
    zone: Vec<Region2>,
    air: Vec<Region2>,
    /// The material there.
    left: Vec<Region2>,
    /// The places of its area it leaves, where stock stands all the same.
    standing: Vec<Region2>,
}

/// Whether all of the edge of `piece`, looked at every quarter of `radius`, is within `reach` of the
/// edge of one of `of`.
fn beside_all(piece: &Region2, of: [&[Region2]; 2], reach: f64, radius: f64) -> bool {
    let edges = || of.into_iter().flatten().flat_map(Region2::loops).flat_map(|lp| lp.segs.iter());
    piece.loops().flat_map(|lp| lp.segs.iter()).all(|s| {
        let n = (4.0 * s.length() / radius).ceil().clamp(1.0, 1e4) as usize;
        (0..n).all(|k| {
            let p = s.point_at(k as f64 / n as f64);
            edges().any(|e| e.distance_to(p) <= reach)
        })
    })
}

/// Why a roughing with no cut said so, from what its `levels` levels found.
fn nothing_cut(quiet: &[Quiet], levels: usize) -> String {
    let count = |q: Quiet| quiet.iter().filter(|&&k| k == q).count();
    let (none, room, out) = (count(Quiet::NoMaterial), count(Quiet::NoRoom), count(Quiet::OutsideBoundary));
    let mut why = Vec::new();
    if none > 0 {
        why.push(format!("at {none} of {levels} levels the earlier toolpaths left nothing this tool can reach"));
    }
    let over = count(Quiet::NoStock);
    if over > 0 {
        why.push(format!("at {over} of {levels} levels there is no stock"));
    }
    if room > 0 {
        why.push(format!("at {room} of {levels} levels the tool, with its stock to leave, has no room beside the part"));
    }
    if out > 0 {
        why.push(format!("at {out} of {levels} levels the places the tool has room are all outside the boundary"));
    }
    let clamped = count(Quiet::UnderFixture);
    if clamped > 0 {
        why.push(format!("at {clamped} of {levels} levels a fixture stands in the way of all there is to cut"));
    }
    let past = count(Quiet::PastPart);
    if past > 0 {
        why.push(format!("{past} of {levels} levels are lower than the cut may go past the part's lower edge"));
    }
    if why.is_empty() {
        why.push("no level between the top and the bottom had anything to cut".to_string());
    }
    format!("Nothing was cut between {{}} and {{}}: {}. Check the boundary, the stock to leave and the top and bottom heights.", why.join("; "))
}

/// How far above a flat (its stock to leave included) its level stands, in tolerances: a level's
/// area is worked out for the tool half a tolerance lower ([`Job::outline`]), and a part read as
/// facets takes an eighth more, so at this height the tool may stand over the whole flat.
pub(crate) const FLAT_ABOVE: f64 = 0.75;

/// The heights just above each flat in `flats` that lie inside the span of the levels `zs` (top
/// down) with no level within a tolerance of them already, highest first. They are cut after the
/// levels, as the step-up levels are: only where the level below could not reach. (As levels of
/// their own, each flat inside a part added a whole trip round its outside, cutting walls the
/// level below cuts anyway: Locator Pin Base, 2026-12-22, three trips where one does.)
fn flat_levels(zs: &[f64], flats: &[f64], s: &Rough3d) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for &h in flats {
        let z = h + FLAT_ABOVE * s.tolerance;
        if !z.is_finite() || z < s.bottom || z > s.top - s.tolerance {
            continue;
        }
        if zs.iter().chain(&out).any(|m| (m - z).abs() <= s.tolerance) {
            continue;
        }
        out.push(z);
    }
    out.sort_by(|a, b| b.total_cmp(a));
    out
}

/// `zs` (top down) with each level that falls on one of the `floors`, or in the stock to leave on
/// it, lifted just off it. One that would then stand at the level above it is left as it is: that
/// level cuts the floor.
fn off_floors(zs: Vec<f64>, floors: &[[f64; 2]], s: &Rough3d) -> Vec<f64> {
    let mut above = s.top;
    zs.into_iter()
        .map(|z| {
            let lifted = floors
                .iter()
                .filter(|[floor, _]| z >= floor - 1e-6)
                .map(|[_, left]| left + FLAT_ABOVE * s.tolerance)
                .filter(|l| l.is_finite() && *l > z && *l < above - s.tolerance)
                .fold(z, f64::max);
            above = lifted;
            lifted
        })
        .collect()
}

/// The levels as they are cut, top down: [`levels`], each one that falls right on a flat face or in
/// the stock to leave on it lifted just over that. The next one is then that much deeper than the
/// stepdown below it.
pub fn levels_cut(s: &Rough3d) -> Result<Vec<f64>, Rough3dError> {
    Ok(off_floors(levels(s.top, s.bottom, s.stepdown)?, &s.floors, s))
}

/// The note where the deepest levels could not be cleared, beside the red finding there.
pub const BOTTOM_LEFT_NOTE: &str = "Up to {} of stock is left above the lowest level, at height {}: the tool could not clear it";

/// Stock left past what was asked, where the tool has no room to get in, stands no more than this
/// (mm, .020 in) before it is said (Vera, 2026-12-24: judged by the metal, not the area).
const SLIVER_STANDS: f64 = 0.508;

/// The trial switch is on, and this toolpath asks for something the new passes don't do.
pub const STEERED_OFF_NOTE: &str = "The new Adaptive passes don't cut both ways yet: today's passes are used here";

/// The trial switch is on, and the new passes found no way on a level: the first one.
pub const STEERED_LEVELS_NOTE: &str =
    "The new Adaptive passes can't cut every level of this toolpath: from height {}, today's passes are used where they can't";

/// The trial switch is on, and the new passes went wrong on a level: a fault of theirs, not a place
/// they don't get to. The log has the reason.
pub const STEERED_FAULT_NOTE: &str =
    "The new Adaptive passes went wrong at height {}, and today's passes are used there: please report this, it is a fault in the new ones";

/// At a side load of this many tool radii and more, a level the new passes cut is cut by today's laps
/// too, and the quicker kept. The tool's whole width is no more than 1.43 times such a load, so there is
/// little to win by holding it, and held they come out as many short passes with long ways back.
const STEERED_OR_LAPS: f64 = 1.4;

/// Whether `a` cuts a level quicker than `b`.
fn quicker(a: &[Move], b: &[Move], feeds: &Feeds) -> bool {
    crate::steer::time(a, feeds) < crate::steer::time(b, feeds)
}

/// What is said where the new passes gave `why` instead of a level.
pub(crate) fn steered_note(why: &ToolpathError) -> &'static str {
    match why {
        ToolpathError::NoGeometry | ToolpathError::ToolDoesNotFit | ToolpathError::TooNarrow { .. } | ToolpathError::NoEntry { .. } => {
            STEERED_LEVELS_NOTE
        }
        _ => STEERED_FAULT_NOTE,
    }
}

/// The plain line where more than that stands, the most on any level.
pub const SLIVER_LEFT_NOTE: &str = "Up to {} of stock is left at height {}, past what was asked: the tool has no room to get in there";

/// Said where a cut held to the part's lower edge goes round the part that comes low only, and stock
/// wider than that stands beside it. The highest it was left at.
pub const FARTHER_OUT_NOTE: &str =
    "From height {} down, only stock near the lower part is cut, since the part ends higher on another side. Wider stock stays standing";

/// Said where a level comes in through stock past the boundary ([`Job::lanes`]). The width it clears.
pub const LANE_NOTE: &str = "Cuts a lane {} wide past the boundary, to come in from the stock's edge";

/// How far past the boundary, in tool radii, stock is gone through to come in from its edge.
const LANE_MOST: f64 = 10.0;

/// How far inside the boundary a lane begins, in tool radii: beside a part whose boundary is a tool's
/// width out there is only a radius of room.
const LANE_IN: f64 = 0.25;

/// The most lanes looked at from one piece of the boundary at one height, the shortest first.
const LANES_TRIED: usize = 48;

/// The plain line where a level cut nothing because of one fixture, after the fixture's name.
pub const UNDER_FIXTURE_NOTE: &str = " is in the way of all there is to cut from height {} to {}";

/// [`UNDER_FIXTURE_NOTE`] where it is one level alone.
const UNDER_FIXTURE_ONE: &str = " is in the way of all there is to cut at height {}";

/// The note, after the fixture's name, for stock left beside it because the tool keeps its clearance.
pub const BESIDE_FIXTURE_NOTE: &str = " keeps the tool off some of the stock, which is left there from height {} to {}";

/// [`BESIDE_FIXTURE_NOTE`] where it is one level alone.
const BESIDE_FIXTURE_ONE: &str = " keeps the tool off some of the stock, which is left there at height {}";

/// Once, at the first level that couldn't be worked out, with what stopped it.
pub const LEVEL_NOT_WORKED_OUT: &str = "The program could not work out the level at height {}, so it is left. What stopped it: ";

/// The note beside the red finding where a flat floor is left high.
pub const FLOOR_HIGH_NOTE: &str = "Up to {} of stock is left on the flat floor at height {}";

/// The note where the tool fits nowhere on `n` of the part's flat floors, with the height of the widest.
#[must_use]
pub fn no_room_note(n: usize) -> String {
    match n {
        1 => "The tool doesn't fit down to the flat floor at height {}, so the stock over it stays. A smaller tool has to rough it".to_string(),
        n => format!(
            "The tool doesn't fit down to {n} flat floors, the widest at height {{}}, so the stock over them stays. A smaller tool has to rough them"
        ),
    }
}

/// The note where flats are off and the levels leave stock standing on a flat face.
pub const FLOOR_LEFT_NOTE: &str =
    "Find flats is off: up to {} of stock stays on the flat face at height {}, between two levels. Turn Find flats on, or set a level there";

/// The note where a pocket's floor stands between two levels, the lower one has no room there, and no
/// fine stepdown goes on down to it.
pub const POCKET_FLOOR_LEFT_NOTE: &str =
    "Up to {} of stock is left on a pocket's floor under height {}: another full stepdown has no room there. A fine stepdown cuts it";

/// Less than this left on such a floor (mm, .010 in) isn't said.
const POCKET_FLOOR_LEAST: f64 = 0.254;

/// The flat face the levels `zs` (top down) leave the most stock on, over what was asked and
/// what a level just off it leaves, and how much: the lowest level above it is the last that can
/// cut over it, a step-up height ([`Rough3d::fine_stepdown`]) between two of them too. `None` where
/// no floor under the top is left with any.
fn left_on_floors(zs: &[f64], fine: Option<f64>, s: &Rough3d) -> Option<(f64, f64)> {
    // The step-up heights as [`Work::step_up`] makes them: up from each level to the one above.
    let steps: Vec<f64> = fine.map_or_else(Vec::new, |fine| {
        std::iter::once(s.top).chain(zs.iter().copied()).zip(zs).flat_map(|(above, &z)| step_heights(z, above, fine)).collect()
    });
    let mut worst: Option<(f64, f64)> = None;
    for &[floor, asked] in &s.floors {
        if !(floor < s.top && floor >= s.bottom - 1e-6) {
            continue;
        }
        let lowest = zs.iter().copied().filter(|z| *z >= floor - 1e-6).fold(s.top, f64::min);
        // A step-up height inside the stock to leave on the face doesn't cut over it.
        let lowest = steps.iter().copied().filter(|z| *z >= asked - 1e-6).fold(lowest, f64::min);
        let left = lowest - asked;
        if left > (FLAT_ABOVE + 1.0) * s.tolerance && worst.is_none_or(|w| left > w.1) {
            worst = Some((floor, left));
        }
    }
    worst
}

/// What stands between the passes on a flat floor `moves` cut, where the side load is wider than
/// the flat of the tool's end (its corner radius `corner`, the radius for a ball): 2D Adaptive's
/// own note ([`crate::adaptive::FLOOR_RIDGE_NOTE`]). Not said for a floor asked to keep stock: a
/// finishing pass takes the ridges with it.
#[must_use]
pub fn floor_ridges(moves: &[Move], s: &Rough3d, radius: f64, corner: f64) -> Option<Finding> {
    use crate::adaptive::{FLOOR_RIDGE_LEAST, FLOOR_RIDGE_NOTE, floor_ridge};
    let ridge = floor_ridge(radius, corner, s.ae);
    if ridge <= FLOOR_RIDGE_LEAST {
        return None;
    }
    // A level over a floor stands just off it.
    let off = (FLAT_ABOVE + 0.5) * s.tolerance;
    let on_floor = |z: f64| s.floors.iter().any(|[floor, left]| left - floor < FLOOR_RIDGE_LEAST && z >= floor - 1e-6 && z <= left + off);
    let cut = moves.iter().find(|m| !m.kind.is_marker() && !matches!(m.kind, MoveKind::Rapid) && on_floor(m.to[2]))?;
    Some(Finding { at: cut.to, kind: FindingKind::note(FLOOR_RIDGE_NOTE, &[ridge]) })
}

/// The step-up heights between a level at `low` and the one above at `high`, from the bottom up:
/// evenly spaced, at most `fine` apart, neither end included.
fn step_heights(low: f64, high: f64, fine: f64) -> Vec<f64> {
    let gap = high - low;
    if !(gap > fine && fine > 0.0) {
        return Vec::new();
    }
    let n = (gap / fine).ceil().min(MAX_LEVELS as f64) as usize;
    (1..n).map(|j| low + gap * j as f64 / n as f64).collect()
}

/// The XY box of the regions (each arc by its own box).
pub(crate) fn extent_of(regions: &[Region2]) -> Option<([f64; 2], [f64; 2])> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut add = |x: f64, y: f64| {
        lo = [lo[0].min(x), lo[1].min(y)];
        hi = [hi[0].max(x), hi[1].max(y)];
    };
    for reg in regions {
        for lp in reg.loops() {
            for s in &lp.segs {
                match s {
                    Seg2::Line { a, b } => {
                        add(a.x, a.y);
                        add(b.x, b.y);
                    }
                    // The arc's own box, not its circle's: a nearly straight side can be an arc
                    // of a very large radius.
                    Seg2::Arc { .. } => {
                        let b = s.bounds();
                        add(b.min.x, b.min.y);
                        add(b.max.x, b.max.y);
                    }
                    _ => return None,
                }
            }
        }
    }
    (lo[0] <= hi[0] && lo[1] <= hi[1] && lo.iter().chain(&hi).all(|v| v.is_finite())).then_some((lo, hi))
}

/// One level's answer, for [`rough_spread`]'s spreader to carry between threads.
pub struct LevelDone(Result<LevelOut, Rough3dError>);

#[cfg(test)]
thread_local! {
    /// On this thread, the level at this height can't be worked out.
    static LEVEL_REFUSED: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
    /// On this thread, only the coarsest outline clears the level at this height.
    static ONLY_COARSE: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// What one level made.
#[derive(Default)]
struct LevelOut {
    moves: Vec<Move>,
    findings: Vec<Finding>,
    /// Moves were kept: the next level's entry comes down from this one.
    cut: bool,
    /// Done (cleared, or nothing to cut here): the next rest level reads its band up to here.
    done: bool,
    /// Rest roughing with no material left at all: nothing changes.
    nothing: bool,
    /// Where it left stock standing within its reach ([`Cleared::uncut`]).
    uncut: Vec<Region2>,
    /// Of that, the floor its passes did not reach ([`Cleared::unreached`]).
    unreached: Vec<Region2>,
    /// Cut on the coarsest outline, so it left a tolerance more on every wall.
    coarse: bool,
    /// Why the level cut nothing, when it did not and nothing went wrong.
    quiet: Option<Quiet>,
    /// A step-up level no outline could clear: a point of it, for a flat to be named by.
    missed: Option<[f64; 3]>,
    /// Where the shank or holder would meet stock the levels above left, so this one went less far.
    held_off: Vec<HeldOff>,
    /// The step-up heights cut, or with nothing left to cut.
    steps: Vec<f64>,
    /// Where the tool's center really went, less what the fixtures keep the passes off: air from
    /// above down to the level's height, which a step-up level above it comes down into. What is not
    /// in it stands. `None`: not known.
    went: Option<Vec<Region2>>,
    /// The lanes past the boundary it came in along ([`Job::ways_in`]).
    lanes: Vec<Lane>,
}

/// A level cut on the coarsest outline leaves a tolerance more on every wall than the others. The shank of one below
/// goes by that where no flutes took it since: said. `thicker`, the tops of the bands it still stands in; `high`, the
/// top of this level's own.
fn rubs_on_coarse(o: &mut LevelOut, z: f64, high: f64, flutes: f64, thicker: &mut Vec<f64>) {
    if !o.cut {
        return;
    }
    if o.coarse {
        thicker.push(high);
        return;
    }
    thicker.retain(|top| *top > z + flutes + TOL_LINK);
    let first = o.moves.iter().find(|m| !m.kind.is_marker());
    if let (false, Some(m)) = (thicker.is_empty(), first) {
        o.findings.push(Finding { at: [m.to[0], m.to[1], z], kind: FindingKind::note(MAY_RUB_NOTE, &[z]) });
    }
}

/// What keeps one part of the tool out of stock the cutter alone would reach.
#[derive(Clone, Copy, Debug)]
struct KeptOut {
    part: solidcraft_cam_surface::Part,
    /// The part itself is in its way, else stock still standing.
    by_part: bool,
    /// A place left, at the height it starts from.
    at: [f64; 3],
    /// The length its own line names (mm).
    needs: f64,
    /// How much more the tool must stick out to clear it; for the shank, how much longer a neck (mm).
    more: f64,
    /// A level is not cut at all, or stock is left standing: red, not a note.
    red: bool,
    /// Its line, said when it is alone.
    why: &'static str,
}

/// The one line for all that keeps the tool out: its own where that is one thing, else what is in the way
/// of what, from the highest place down, with the stick-out (and neck) that clears it all, so nobody
/// lengthens the tool for one line and meets the next (Vera, 2026-12-25). Red where any of it is. The
/// stock left starts at the depth over the first one not cut: of `levels` or the `top` (it named the one
/// not cut, -3.5 with the last cut at -3; Bill, 2026-12-25).
fn stops_short(kept: &[KeptOut], levels: &[f64], top: f64) -> Option<Finding> {
    use solidcraft_cam_surface::Part;
    let first = kept.iter().max_by(|a, b| a.at[2].total_cmp(&b.at[2]))?;
    let from = levels.iter().copied().filter(|&z| z > first.at[2] + TOL_LINK).fold(top, f64::min);
    let line = |why: String, lengths: Vec<f64>| {
        let red = kept.iter().any(|k| k.red);
        let kind = if red { FindingKind::LeftUncut { why, lengths } } else { FindingKind::note(why, &lengths) };
        Finding { at: first.at, kind }
    };
    if kept.len() == 1 {
        return Some(line(first.why.to_string(), vec![from, first.needs]));
    }
    let has = |part: Part| kept.iter().any(|k| k.part == part);
    let who: Vec<&str> =
        [(Part::Shank, "shank"), (Part::Holder, "holder"), (Part::Spindle, "spindle")].iter().filter(|p| has(p.0)).map(|p| p.1).collect();
    let who = match who.as_slice() {
        [a, b, c] => format!("{a}, {b} and {c}"),
        parts => parts.join(" and "),
    };
    let of = match (kept.iter().any(|k| k.by_part), kept.iter().any(|k| !k.by_part)) {
        (true, true) => "the part and stock still standing",
        (true, false) => "the part",
        _ => "stock still standing",
    };
    let most = |shank: bool| kept.iter().filter(|k| (k.part == Part::Shank) == shank).map(|k| k.more).fold(0.0, f64::max);
    let mut lengths = vec![from];
    let clears = match (has(Part::Shank), has(Part::Holder) || has(Part::Spindle)) {
        (true, true) => {
            lengths.extend([most(true), most(false)]);
            "A neck {} longer, with the tool sticking out {} more, clears them all"
        }
        (true, false) => {
            lengths.push(most(true));
            "A neck {} longer clears them all"
        }
        _ => {
            lengths.push(most(false));
            "Sticking the tool out {} more clears them all"
        }
    };
    Some(line(format!("The {who} would hit {of}, so some stock is left from height {{}} down. {clears}"), lengths))
}

/// Stock left at a level because the shank or holder would meet stock standing above it.
#[derive(Clone, Copy, Debug)]
struct HeldOff {
    /// A place left, at the level's height.
    at: [f64; 3],
    /// How long the tool must be below its holder to cut it (mm); for the spindle, how much longer
    /// the tool must stick out.
    needs: f64,
    /// Which part of the tool is in the way.
    part: solidcraft_cam_surface::Part,
}

/// The red line where the holder would meet stock still standing.
pub const HOLDER_STOCK_LEFT: &str =
    "The holder would hit stock still standing, so some stock is left from height {} down. At least {} of tool below the holder clears that stock";

/// The same where the shank, wider than the cutter, meets it first: more tool below the holder does
/// not help there.
pub const SHANK_STOCK_LEFT: &str = "The shank, wider than the cutter, would hit stock still standing, so some stock is left from height {} down. A neck no wider than the cutter for at least {} clears that stock";

/// The red line where stock is left because the machine's spindle would run into stock still
/// standing: the height it is left from, and how much longer the tool has to stick out.
pub const SPINDLE_STOCK_LEFT: &str =
    "The spindle would hit stock still standing, so some stock is left from height {} down. A tool sticking out at least {} more clears that stock";

/// The red lines where the part itself, not stock, keeps the holder, shank or spindle out: the height
/// stock is left from, and how much more tool is enough to clear the part.
pub const HOLDER_PART_LEFT: &str =
    "The holder would hit the part, so some stock is left from height {} down. Sticking the tool out {} more clears the part";
pub const SHANK_PART_LEFT: &str =
    "The shank, wider than the cutter, would hit the part, so some stock is left from height {} down. A neck {} longer clears the part";
pub const SPINDLE_PART_LEFT: &str =
    "The spindle would hit the part, so some stock is left from height {} down. Sticking the tool out {} more clears the part";

/// The red line where a level could not cut a lump of stock, so the levels below keep off it: they
/// would else feed through it at more than one stepdown.
pub const LUMP_LEFT: &str = "Some stock could not be cut at height {}, so it is left from there down";

/// Said once where the holder is kept off standing stock and the passes leave ridges on the floor.
pub const HOLDER_OVER_RIDGES_NOTE: &str =
    "The holder is kept clear of the stock left standing, but not of the ridges up to {} high the passes leave on a floor";

/// Said where what the holder meets could not be worked out.
pub const HOLDER_NOT_CHECKED: &str = "The holder could not be checked against the stock still standing from height {} down: watch for it in Simulate";
/// The note where the tool is not kept off what stands on a wall over its flutes ([`Job::skins_over`]).
pub const MAY_RUB_NOTE: &str = "The shank may rub on stock left on the walls above its flutes, from height {} down: watch for it in Simulate";

/// Said where the shank runs through what the tool's rounded corner leaves at the foot of the level
/// above.
pub const SHANK_ON_FOOT_NOTE: &str = "The corner radius leaves a foot of stock along the walls at each depth, and the shank just over the flutes rubs up to {} of it at the next depth, moves between cuts along a wall too, so those run at the cutting feed. A stepdown of {} or less keeps the shank over it";

/// The most heights looked at for the part standing in the way, before the ones between two of them.
const PART_LOOKS: usize = 24;

/// Less of the foot than this, mm (.002 in), is not worth a line.
const SHANK_ON_FOOT_LEAST: f64 = 0.05;

/// The note for levels whose stepdown is about as deep as `tool`'s flutes are long, so its body runs
/// through that foot at the next level: how much of its height, and
/// [`solidcraft_cam_model::Tool::stepdown_over_foot`]. `None` where it
/// stays clear, or there is no level below another.
pub fn shank_on_foot(tool: &solidcraft_cam_model::Tool, levels: &[f64]) -> Option<FindingKind> {
    let step = levels.windows(2).filter_map(|w| Some(w.first()? - w.last()?)).fold(0.0, f64::max);
    let most = tool.stepdown_over_foot()?;
    (step > most + SHANK_ON_FOOT_LEAST).then(|| FindingKind::note(SHANK_ON_FOOT_NOTE, &[step - most, most]))
}

/// Red where one step down is deeper than `tool`'s flutes are long, whatever its shape
/// ([`past_flutes`]). By the steps asked for: a level lifted off a flat leaves the next one a little
/// deeper than that, by no more than the lift.
pub fn deeper_than_flutes(tool: &solidcraft_cam_model::Tool, s: &Rough3d) -> Option<FindingKind> {
    let zs = levels(s.top, s.bottom, s.stepdown).ok()?;
    past_flutes(tool, std::iter::once(s.top).chain(zs.iter().copied()).zip(&zs).map(|(over, z)| over - z).fold(0.0, f64::max))
}

/// Red where passes `cut` (mm) deep are deeper than `tool`'s flutes are long: the stock over them is
/// left for the shank. `None` where the flutes reach, or the tool has no flute length on record.
pub fn past_flutes(tool: &solidcraft_cam_model::Tool, cut: f64) -> Option<FindingKind> {
    let flutes = Some(tool.flute_length).filter(|f| f.is_finite() && *f > 0.0)?;
    (cut > flutes + crate::FLUTE_SLACK + 1e-6).then_some(FindingKind::DeeperThanFlutes { cut, flutes })
}

/// How far the shank and holder stay off stock still standing, mm (.02 in).
pub const HOLDER_CLEARANCE: f64 = 0.508;

/// The stock the levels cut so far leave standing, for the shank and holder to stay clear of. Kept
/// only where the tool goes deeper than its length below the holder ([`Job::stands_after`]).
#[derive(Default)]
struct Standing {
    bands: std::sync::Mutex<Vec<Band>>,
    /// What a band and the ones above it keep a wide part off, by band, part and the height its low
    /// end is at where the cutter's rounded corner matters there.
    grown: std::sync::Mutex<std::collections::HashMap<(usize, usize, Option<u64>), std::sync::Arc<Vec<Region2>>>>,
    /// Where (the tool's center) a level left a lump of stock it could not reach, by its height:
    /// nothing below goes there.
    lumps: std::sync::Mutex<Vec<Floor>>,
}

/// Where one wide part of the tool keeps the tool's center off, at a height.
enum PartOff {
    /// It stays over all that stands.
    Clear,
    Off(std::sync::Arc<Vec<Region2>>),
    /// Could not be worked out.
    Unknown,
}

/// The heights one level cut, and what stands in them and above.
#[derive(Clone)]
struct Band {
    low: f64,
    high: f64,
    /// Where the tool's center went at `low`.
    area: std::sync::Arc<Vec<Region2>>,
    /// `None`: could not be worked out.
    stands: Option<std::sync::Arc<Vec<Region2>>>,
}

/// A level that was cut, and the stock it left standing within its reach ([`Cleared::uncut`]).
type Floor = (f64, Vec<Region2>);

/// What stays where the tool can't get in ([`Job::stands_past`]).
enum Stands {
    /// No more than [`SLIVER_STANDS`] past what was asked.
    Sliver,
    /// This much past it, here.
    Past(f64, solidcraft_math::Vec2),
    /// The tool's radius or more, or not known: a place left out, not a sliver.
    Whole,
}

/// The feed, in percent, a [`crate::steer::FULL_WIDTH_NOTE`] line says.
fn full_width_share(text: &str) -> Option<u32> {
    text.strip_prefix(crate::steer::FULL_WIDTH_NOTE)?.split_once('%')?.0.parse().ok()
}

/// [`SLIVER_LEFT_NOTE`], [`COARSE_NOTE`], [`WALL_SKIN_NOTE`], [`MAY_RUB_NOTE`], [`STEERED_LEVELS_NOTE`],
/// [`FARTHER_OUT_NOTE`] and [`STEERED_FAULT_NOTE`] once, for the most on any level, [`UNDER_FIXTURE_NOTE`] and
/// [`BESIDE_FIXTURE_NOTE`] once for each fixture, over all the levels it is in the way of, and
/// [`LEVEL_NOT_WORKED_OUT`] for the first level.
fn said_once(found: Vec<Finding>) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::with_capacity(found.len());
    for f in found {
        let the_most = |t: &str| {
            [LANE_NOTE, FARTHER_OUT_NOTE, SLIVER_LEFT_NOTE, COARSE_NOTE, WALL_SKIN_NOTE, MAY_RUB_NOTE, STEERED_LEVELS_NOTE, STEERED_FAULT_NOTE]
                .contains(&t)
        };
        let of_fixture = |t: &str| t.ends_with(UNDER_FIXTURE_NOTE) || t.ends_with(BESIDE_FIXTURE_NOTE);
        let one_line = |t: &str| the_most(t) || of_fixture(t);
        let FindingKind::Note { text, lengths } = &f.kind else {
            out.push(f);
            continue;
        };
        let unmade = |t: &str| t.starts_with(LEVEL_NOT_WORKED_OUT);
        if unmade(text) && out.iter().any(|k| matches!(&k.kind, FindingKind::Note { text, .. } if unmade(text))) {
            continue;
        }
        // Slowed in a narrow gap: the slowest feed of any level.
        if let Some(share) = full_width_share(text) {
            let same = |k: &Finding| match &k.kind {
                FindingKind::Note { text, .. } => full_width_share(text),
                _ => None,
            };
            match out.iter_mut().find_map(|k| same(k).map(|was| (k, was))) {
                Some((k, was)) if share < was => *k = f,
                Some(_) => {}
                None => out.push(f),
            }
            continue;
        }
        let kept = out.iter_mut().find(|k| one_line(text) && matches!(&k.kind, FindingKind::Note { text: t, .. } if t == text));
        match kept {
            Some(kept) if the_most(text) => {
                if let FindingKind::Note { lengths: most, .. } = &kept.kind
                    && lengths.first() > most.first()
                {
                    *kept = f;
                }
            }
            Some(kept) => {
                if let FindingKind::Note { lengths: span, .. } = &mut kept.kind
                    && let ([high, low], Some(z)) = (span.as_mut_slice(), lengths.first())
                {
                    *high = high.max(*z);
                    *low = low.min(*z);
                }
            }
            None => out.push(f),
        }
    }
    for f in &mut out {
        if let FindingKind::Note { text, lengths } = &mut f.kind
            && let Some((name, one)) = [(UNDER_FIXTURE_NOTE, UNDER_FIXTURE_ONE), (BESIDE_FIXTURE_NOTE, BESIDE_FIXTURE_ONE)]
                .into_iter()
                .find_map(|(all, one)| Some((text.strip_suffix(all)?, one)))
            && let [high, low] = lengths.as_slice()
            && high - low < TOL_LINK
        {
            f.kind = FindingKind::note(format!("{name}{one}"), &[*high]);
        }
    }
    out
}

/// The `moves` of the level at `z` with every one that does not cut held to the `cutting` feed where it comes
/// within `near` of the edge of `area` (the tool's center): the shank rubs the foot of stock along the
/// wall there, 200 in/min on George's plate (Vera, 2026-12-25). A line is split where it comes near.
fn slowed_by_walls(moves: Vec<Move>, area: &[Region2], z: f64, near: f64, feeds: &Feeds) -> Vec<Move> {
    let cutting = feeds.cutting;
    let edges: Vec<solidcraft_math::Seg2> = area.iter().flat_map(|g| g.loops()).flat_map(|l| l.segs.iter().copied()).collect();
    // Each edge with its box, by the box's left side, and the widest box: a move looks only at the edges
    // whose boxes it comes near.
    let mut edges: Vec<([f64; 4], solidcraft_math::Seg2)> = edges.into_iter().map(|s| (crate::trim::seg_box(&s), s)).collect();
    edges.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    let widest = edges.iter().map(|(b, _)| b[2] - b[0]).fold(0.0, f64::max);
    // The edges near a move through `points`.
    let beside = |points: &[[f64; 3]]| -> Vec<&solidcraft_math::Seg2> {
        let of = |i: usize| points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[i]), hi.max(p[i])));
        let ((x0, x1), (y0, y1)) = (of(0), of(1));
        let first = edges.partition_point(|(b, _)| b[0] < x0 - near - widest);
        let over = edges.get(first..).unwrap_or_default().iter().take_while(|(b, _)| b[0] <= x1 + near);
        over.filter(|(b, _)| b[2] >= x0 - near && b[1] <= y1 + near && b[3] >= y0 - near).map(|(_, s)| s).collect()
    };
    let by = |edges: &[&solidcraft_math::Seg2], p: [f64; 3]| edges.iter().any(|s| s.distance_to(solidcraft_math::Vec2::new(p[0], p[1])) < near);
    let level = |p: [f64; 3]| (p[2] - z).abs() < TOL_LINK;
    let mut out = Vec::with_capacity(moves.len());
    let mut at: Option<[f64; 3]> = None;
    for mut m in moves {
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let Some(a) = at.replace(m.to) else {
            out.push(m);
            continue;
        };
        let b = m.to;
        // A pass over what is already cut goes as fast as a link; one that cuts light, no more than so much faster.
        let light = if matches!(m.role, solidcraft_cam_model::MoveRole::Cut) { feeds.light_cuts.max(1.0) } else { 1.0 };
        let between = m.feed > cutting * light + 1e-6 && level(a) && level(b);
        match m.kind {
            MoveKind::Linear if between => {
                let n = ((b[0] - a[0]).det_hypot(b[1] - a[1]) / (near / 2.0)).ceil().clamp(1.0, 1e4) as usize;
                let on = |k: usize| std::array::from_fn(|i| if k == n { b[i] } else { a[i] + (b[i] - a[i]) * k as f64 / n as f64 });
                let edges = beside(&[a, b]);
                let by_wall = |p: [f64; 3]| by(&edges, p);
                let mut slow = by_wall(a) || by_wall(on(1));
                for k in 1..=n {
                    let next = k < n && (by_wall(on(k)) || by_wall(on(k + 1)));
                    if k == n || next != slow {
                        out.push(Move { to: on(k), feed: if slow { cutting } else { m.feed }, ..m.clone() });
                        slow = next;
                    }
                }
                continue;
            }
            // An arc in or out of a pass is short: slowed whole, also where only its middle comes near.
            MoveKind::Arc { center, normal, ccw } if between => {
                let points = crate::keep_clear::arc_points(a, &m, center, normal, ccw);
                let edges = beside(&points);
                if points.iter().any(|&p| by(&edges, p)) {
                    m.feed = cutting;
                }
            }
            _ => {}
        }
        out.push(m);
    }
    out
}

/// The red line for the lumps the level at `z` could not reach.
fn lumps_left(out: &mut Roughed, o: &LevelOut, z: f64) {
    let p = o.unreached.first().and_then(|g| g.outer.segs.first()).map_or(solidcraft_math::Vec2::ZERO, |s| s.start());
    out.findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::LeftUncut { why: LUMP_LEFT.to_string(), lengths: vec![z] } });
}

/// The height a way in to the level at `z` may come down from: `from`, or, where any of it, ramping
/// from there in `moves`, lies over stock the level at `from` left standing, the lowest of the
/// `floors` above (from the top down) that left none there, else `top`.
fn cleared_down_to(moves: &[Move], z: f64, from: f64, floors: &[Floor], top: f64, radius: f64) -> f64 {
    use solidcraft_math::prelude::*;
    if floors.iter().all(|(_, uncut)| uncut.is_empty()) {
        return from;
    }
    let mut fed = Vec::new();
    for w in moves.windows(2) {
        // Every feed on the way in, the last one down onto the floor at `z` too; a pass on that
        // floor starts on it.
        if w[0].to[2] > z + TOL_LINK && w[1].to[2] <= from + TOL_LINK {
            crate::landing::feed_along(&w[1].kind, w[0].to, w[1].to, radius, &mut fed);
        }
    }
    let piece = crate::landing::CHORD * radius;
    let stands = |uncut: &[Region2]| {
        let on = |p: solidcraft_math::Vec2| uncut.iter().any(|g| g.outer.contains(p) && !g.holes.iter().any(|h| h.contains(p)));
        fed.iter().any(|&(a, b, _)| {
            let (a, b) = (solidcraft_math::Vec2::new(a[0], a[1]), solidcraft_math::Vec2::new(b[0], b[1]));
            let n = (b.dist(a) / piece).ceil().clamp(1.0, 1e4) as usize;
            (0..=n).any(|k| on(a + (b - a) * (k as f64 / n as f64)))
        })
    };
    floors.iter().rev().filter(|(at, _)| *at >= from).find(|(_, uncut)| !stands(uncut)).map_or(top, |(at, _)| *at)
}

/// Why a level cut nothing without a finding of its own: said once for the toolpath when no level
/// cut anything (Iggy, 2026-12-10: under go-through an empty toolpath must say why).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quiet {
    /// Rest roughing: the earlier operations left nothing this tool can reach here.
    NoMaterial,
    /// The setup's stock doesn't reach this height.
    NoStock,
    /// The tool, with its stock to leave, has no room to stand at this height.
    NoRoom,
    /// Where the tool has room is outside the boundary.
    OutsideBoundary,
    /// Everything there was to cut stands within a fixture's avoid distance.
    UnderFixture,
    /// Under the part's own lower edge, as far as the cut is asked to go past it.
    PastPart,
}

/// Runs `job(0..n)` and gives the answers in order (`None` for a job that was lost), perhaps on
/// several threads at once, calling `wait` on the calling thread every so often while they run
/// (there the progress bar hears how far the levels have got). The jobs call the kernel, so the
/// threads must be the kernel's own (`solidcraft_kernel::map_on_threads_watched`), never plain
/// ones.
pub type Spread<'a> = &'a dyn Fn(usize, &(dyn Fn(usize) -> LevelDone + Sync), &mut dyn FnMut()) -> Vec<Option<LevelDone>>;

/// The share of a level's progress spent before its clearing starts (the level's outline, read
/// from the part); the clearing tells how far it has got through the rest.
const LEVEL_OUTLINE_SHARE: f64 = 0.1;

/// 3D adaptive roughing of `part` with `stack` (the tool and its stock to leave, groups included)
/// inside `boundary` (regions the tool's centre may be in, in the toolpath frame's XY).
///
/// `remaining`: the material the operations before left (rest roughing), or `None` to clear
/// everything inside the stock. With it, each level clears only where the cutter could touch
/// that material ([`crate::remaining::to_clear`]) and measures engagement against it; levels
/// above its top are skipped. It never turns a feed into a rapid or keeps the tool down.
///
/// `surface_stop` ends it at the next level or search once its flag is set, and is told the
/// fraction of the levels done ([`rough_spread`] also tells it how far each level has got).
#[allow(clippy::too_many_arguments)]
pub fn rough<K: Regions + Sync>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
) -> Result<Roughed, Rough3dError> {
    rough_spread(kernel, part, stack, cutter, boundary, s, feeds, remaining, surface_stop, None, None)
}

/// Where a level may be entered from outside the stock (George, 2026-12-09: "the 3d adaptive
/// should be able to cut from outside of the stock"): the tool comes straight down beside the
/// stock, in air, and cuts in from the side instead of helixing into the material.
#[derive(Clone, Copy)]
pub struct Outside<'a> {
    /// The stock, a superset of the material (the conservative in-process stock, or the setup's
    /// stock outline as a prism): every part of the tool comes down outside it, grown by the part's
    /// radius and [`TOL_LINK`], at every height from its bottom up to the stock's top.
    pub stock: &'a dyn Remaining,
    /// The stock's own shape, where `stock` is only the box around it: going straight down is
    /// judged on it (never where the tool goes). `None`: on the stock left, else on `stock`.
    pub standing: Option<&'a dyn Remaining>,
    /// The setup's fixtures, kept out of the same way (their avoid distances, [`Fixtures::avoid`], past each part).
    /// None checked: entered from outside anyway, with one red warning. `None`, no vise or fixture
    /// in the setup: nothing is said (George's card, 2026-12-25: "No line at all").
    pub fixtures: Option<&'a (dyn Fixtures + Sync)>,
    /// Whether the tool's center may go past the boundary to come in from beside the stock. Not
    /// past a region the person drew: it holds the tool's center, and a level comes in from the
    /// side only where the region itself reaches the air.
    pub past_boundary: bool,
}

/// How far beside what a rest level cuts the open air is joined to it, in cutter radii: room to
/// come down and to end a pass in. (At 2 the passes over a round blank's corners ended short and left
/// strips for a second lap.)
const AIR_BESIDE: f64 = 2.5;

/// Why the fixtures are named as not checked at a level.
const FIXTURES_NOT_KEPT_OFF: &str = "the tool could not be kept out of the fixtures at this height: watch for it in Simulate";

/// The same at a ledge between two levels, which is then left as the levels leave it.
const LEDGE_NOT_KEPT_OFF: &str = "the tool could not be kept out of the fixtures at a ledge between two depths, so that ledge is left as it is";

/// The name the red warning gives when none of the setup's fixtures was checked.
pub const NO_WORKHOLDING: &str = "workholding";

/// [`rough_spread`], entering each level from outside the stock where it is open to the side
/// (see [`Outside`]); a level or piece with no air beside it is entered by the helix as before.
#[allow(clippy::too_many_arguments)]
pub fn rough_outside<K: Regions + Sync>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
    spread: Option<Spread<'_>>,
    pieces: Option<crate::adaptive::Spread<'_>>,
    outside: Option<Outside<'_>>,
) -> Result<Roughed, Rough3dError> {
    let mut got = rough_with(kernel, part, stack, cutter, boundary, s, feeds, remaining, surface_stop, spread, pieces, outside, &Kept::default())?;
    // Down through what the levels above really cut, at the link feed.
    let stop = match surface_stop.flag() {
        Some(f) => Stop::on(f),
        None => Stop::NEVER,
    };
    let flutes = |p: &&solidcraft_cam_surface::Piece| p.part == solidcraft_cam_surface::Part::Flutes;
    let corner = stack.pieces.iter().filter(flutes).map(|p| p.radius - p.flat).fold(0.0, f64::max);
    let known = remaining.or(outside.map(|o| o.standing.unwrap_or(o.stock)));
    let top = known.and_then(Remaining::top).unwrap_or(s.top);
    let wide = stack.pieces.iter().filter(|p| !flutes(p) && p.radius > cutter.radius + TOL_LINK).map(|p| (p.lift, p.radius)).collect();
    // Coming down at a rapid goes by the stock that is never less than there is.
    let most = remaining.or(outside.map(|o| o.stock));
    let highest = most.and_then(Remaining::top).unwrap_or(top);
    let stands = |z: f64| most.and_then(|r| section_of(r, z.min(highest), highest, s.tolerance).ok());
    let column = crate::landing::Column::new(cutter.radius, corner, wide, highest, &stands)
        .with_flutes(s.foot_cut.map_or(f64::INFINITY, |over| over + corner));
    let link = feeds.link_feed();
    // Where the corner leaves feet along the walls that nothing cuts, a lift is worked out off them, level
    // by level ([`Job::off_the_feet`]): none is added here.
    let feet = s.foot_cut.is_some_and(|over| s.stepdown > over + SHANK_ON_FOOT_LEAST);
    if s.between == BetweenPasses::Quicker && !feet {
        crate::between::lift_where_quicker(&mut got.moves, &column, s.retract_height, feeds.plunge, link, stop)?;
    }
    // The first level's ramp comes down from the operation's own top, which can be well over the stock.
    crate::landing::ramps_from_stock(&mut got.moves, &column, feeds.plunge, stop)?;
    crate::landing::land_fast(&mut got.moves, &column, feeds.plunge, link, stop)?;
    // With no ramp set too: the tool comes down in the air or in a hole where it finds one, and a
    // place where it found none is said.
    let skin = known.map_or(0.0, Remaining::floor_skin);
    let standing = |low: f64, high: f64| {
        let high = high.min(top);
        known.and_then(|r| section_of(r, low.min(high), high, s.tolerance).ok())
    };
    if let Some(hit) = crate::landing::into_stock(&got.moves, cutter.radius, top, skin, &standing, stop)? {
        got.findings.insert(0, Finding { at: hit.at, kind: FindingKind::StraightIntoStock { depth: hit.depth, no_ramp: s.ramp_angle.is_none() } });
    }
    // One warning per toolpath, not one a level.
    let mut seen = std::collections::BTreeSet::new();
    got.findings.retain(|f| match &f.kind {
        FindingKind::FixtureUnchecked { fixture, .. } => seen.insert(fixture.clone()),
        _ => true,
    });
    Ok(got)
}

/// [`rough`], with the levels worked out at the same time where `spread` runs its jobs on
/// several threads (George, 2026-12-07: a 10 x 8 in plate took minutes, one level after another
/// on one core). The answer is the same moves and findings as [`rough`] gives.
///
/// A level needs two things from the levels above it: the height its entry comes down from, and
/// (rest roughing) the height its band is read up to. Both are almost always the level above, so
/// every level is worked out at once on that guess, each proved on its own; they are then joined
/// in order, the link into each proved from where the tool really is. From the first level whose
/// guess was wrong (a level above it was skipped or left), the rest are worked out from what is
/// now known, on the guess that they go the way the last level kept went; an answer already
/// worked out from the same two things is used, never worked out twice.
#[allow(clippy::too_many_arguments)]
pub fn rough_spread<K: Regions + Sync>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
    spread: Option<Spread<'_>>,
    pieces: Option<crate::adaptive::Spread<'_>>,
) -> Result<Roughed, Rough3dError> {
    rough_with(kernel, part, stack, cutter, boundary, s, feeds, remaining, surface_stop, spread, pieces, None, &Kept::default())
}

#[allow(clippy::too_many_arguments)]
fn rough_with<K: Regions + Sync>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
    spread: Option<Spread<'_>>,
    pieces: Option<crate::adaptive::Spread<'_>>,
    outside: Option<Outside<'_>>,
    kept: &Kept,
) -> Result<Roughed, Rough3dError> {
    if !(s.tolerance.is_finite() && s.tolerance > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: s.tolerance }.into());
    }
    for (name, v) in [("retract height", s.retract_height), ("clearance height", s.clearance_height)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    let zs = levels_cut(s)?;
    let flats = flat_levels(&zs, &s.flats, s);
    if zs.len() + flats.len() > MAX_LEVELS {
        return Err(ToolpathError::TooManyPasses.into());
    }
    let fine = match s.fine_stepdown {
        None => None,
        Some(f) if f.is_finite() && f > 0.0 => (f < s.stepdown).then_some(f),
        Some(f) => return Err(ToolpathError::Parameter { name: "fine stepdown", value: f }.into()),
    };
    let Some(extent) = extent_of(boundary) else {
        return Err(ToolpathError::NoGeometry.into());
    };
    let stop = match surface_stop.flag() {
        Some(f) => Stop::on(f),
        None => Stop::NEVER,
    };
    // What a job on another thread is given: the flag without the progress report, which stays on
    // this thread.
    let flag = surface_stop.flag();
    let outlines = Outlines::new();
    let sums = Sums::default();
    let rests = Rests::default();
    let standing = Standing::default();
    let skins = Skins(zs.iter().map(|_| OfLevel::default()).collect());
    let ways = Ways { zs: zs.clone(), got: std::sync::Mutex::new(WaysGot::default()) };
    let job = Job {
        kernel,
        part,
        stack,
        cutter,
        boundary,
        s,
        feeds,
        remaining,
        extent,
        pieces,
        outside,
        outlines: &outlines,
        sums: &sums,
        rests: &rests,
        skins: &skins,
        kept,
        standing: &standing,
        ways: &ways,
    };
    let wide = job.wide();
    let lowest = zs.iter().copied().fold(f64::INFINITY, f64::min);
    job.stands_over_top(zs.first().copied().unwrap_or(s.top))?;
    let mut held_off: Vec<HeldOff> = Vec::new();
    // Rest roughing worked out at once: whether each level has anything to cut, read with its
    // band up to the level above (as it is when every level above is done), so the guess about
    // where each level's entry comes down from follows the levels that will cut.
    let will_cut: Vec<Option<bool>> = match (remaining, spread) {
        (Some(r), Some(spread)) => {
            let flag = surface_stop.flag();
            job.skins_ahead(r, spread, flag);
            let ask = |j: usize| {
                let band = j.checked_sub(1).and_then(|i| zs.get(i)).copied();
                zs.get(j).map(|&z| {
                    job.rest_at(r, z, band, &mut Sums::start(), flag.map_or(solidcraft_cam_surface::Stop::NEVER, solidcraft_cam_surface::Stop::on))
                })
            };
            spread(
                zs.len(),
                &|j| {
                    let cut = match ask(j) {
                        Some(Ok(RestAt::Rest { .. })) => Some(true),
                        Some(Ok(RestAt::Nothing { done: true, .. })) => Some(false),
                        _ => None,
                    };
                    LevelDone(Ok(LevelOut { cut: cut == Some(true), done: cut.is_some(), ..LevelOut::default() }))
                },
                &mut || {},
            )
            .into_iter()
            .map(|d| match d {
                Some(LevelDone(Ok(o))) => o.done.then_some(o.cut),
                _ => None,
            })
            .collect()
        }
        // Rest milling off: the levels over the stock's top cut nothing, the ones in it do.
        (None, Some(_)) => match outside.and_then(|o| o.stock.top()) {
            Some(top) if zs.first().is_some_and(|z| *z > top) => zs.iter().map(|z| Some(*z <= top)).collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let mut ahead = Sums::start();
    if let (None, Some(spread)) = (remaining, spread) {
        job.read_ahead(&zs, spread, flag);
        sums.lap(&mut ahead, "part outlines read ahead");
    }
    let began = Sums::start();
    // Levels worked out at once on a guess, and those kept: the rest were guesses that did not
    // come true, worked out for nothing.
    let (mut worked, mut redone) = (0_usize, 0_usize);

    let mut out = Roughed::default();
    let mut from = s.top;
    // The last level done (cleared, or with nothing to cut): a level reads the material left from
    // its height up to there, so a ledge left between two levels is cleared, and measured, at the
    // lower one, and so is what a level that could not be cleared left.
    let mut done_at: Option<f64> = None;
    // The area each level cleared, for the step-up levels above it.
    let mut areas: Vec<(f64, Vec<Region2>)> = Vec::new();
    // The levels cut, from the top down, and the stock each left standing.
    let mut floors: Vec<Floor> = Vec::new();
    // The levels the tool has no room at where stock stands: what stands over the part there is left.
    let mut no_room: Vec<f64> = Vec::new();
    // The levels with nothing left to cut: an earlier operation was there, or they are over the stock.
    let mut open: Vec<f64> = Vec::new();
    // Why levels cut nothing, for the note when none cut anything.
    let mut quiet: Vec<Quiet> = Vec::new();
    // With step-up levels, the levels take the first half of the bar.
    let count = if fine.is_some() || !flats.is_empty() || !s.foot.is_empty() { 2 * zs.len().max(1) } else { zs.len().max(1) };
    // The share last shown: never shown going back when levels are worked out again.
    let mut shown: f64 = 0.0;
    let keep = |o: LevelOut,
                z: f64,
                held_off: &mut Vec<HeldOff>,
                out: &mut Roughed,
                from: &mut f64,
                done_at: &mut Option<f64>,
                areas: &mut Vec<(f64, Vec<Region2>)>,
                floors: &mut Vec<Floor>,
                no_room: &mut Vec<f64>,
                open: &mut Vec<f64>,
                quiet: &mut Vec<Quiet>| {
        if matches!(o.quiet, Some(Quiet::NoRoom | Quiet::OutsideBoundary | Quiet::PastPart)) {
            no_room.push(z);
        }
        // Rest roughing, the part's own walls are all that shows where there is room beside them.
        let walls = remaining.is_some() && o.quiet == Some(Quiet::OutsideBoundary);
        if o.done && (walls || matches!(o.quiet, Some(Quiet::NoMaterial | Quiet::NoStock))) {
            open.push(z);
        }
        quiet.extend(o.quiet);
        // What it really cut: a step above counts the stock it kept off beside a fixture as standing.
        if o.cut
            && let Some(a) = o.went
        {
            areas.push((z, a));
        }
        held_off.extend(o.held_off);
        out.moves.extend(o.moves);
        out.findings.extend(o.findings);
        if o.cut {
            *from = z;
            floors.push((z, o.uncut));
        }
        if o.done {
            *done_at = Some(z);
        }
    };
    // At once: for each level, the answers worked out on guesses that have not come true (yet),
    // each with what it was worked out from; and how the last level kept went.
    let mut held: Vec<Vec<((f64, Option<f64>), Option<LevelDone>)>> = zs.iter().map(|_| Vec::new()).collect();
    let mut last = Went::Cut;
    // The tops of the bands left a tolerance thicker on the walls ([`rubs_on_coarse`]).
    let mut thicker: Vec<f64> = Vec::new();
    let mut k = 0;
    while k < zs.len() {
        stop.check()?;
        shown = shown.max(k as f64 / count as f64);
        surface_stop.report(shown);
        let Some(spread) = spread else {
            // One after another, each from where the tool is.
            let z = zs[k];
            let start = out.moves.last().map(|m| m.to);
            let o = job.level(z, from, done_at, Some(start), surface_stop, &|_| {}, None)?;
            let mut o = job.down_from_floor(o, z, from, done_at, start, &floors, surface_stop)?;
            if !job.lanes_hold(&o, k)? {
                continue;
            }
            let high = k.checked_sub(1).and_then(|i| zs.get(i)).copied().unwrap_or(s.top);
            job.stands_after(&o, z, high, lowest)?;
            if job.lumps_after(&o, z, high)? {
                lumps_left(&mut out, &o, z);
            }
            rubs_on_coarse(&mut o, z, high, s.flutes, &mut thicker);
            keep(o, z, &mut held_off, &mut out, &mut from, &mut done_at, &mut areas, &mut floors, &mut no_room, &mut open, &mut quiet);
            k += 1;
            continue;
        };
        // All the levels left at once: the first from what is known, the others on a guess of
        // what the levels above each will have done. The first guess is that each was cut and
        // done. Once a level has been kept, the guess is that the levels below it go the way it
        // went: after one that cut nothing and was left, that they are all left too (each then
        // starts from where this one does); after one with nothing to cut, that none has. A
        // level's answer is kept only when it was worked out from what really came before it, so
        // the toolpath is the one made one level after another; an answer worked out on a guess
        // that has not come true yet is held, and used if it does.
        let (k0, zs) = (k, &zs[..]);
        // Where the holder reaches down past stock a level not kept yet is to cut, what stands there
        // is not known: those levels wait for it.
        let known_from = k0.checked_sub(1).and_then(|i| zs.get(i)).copied().unwrap_or(s.top);
        let ready = |z: f64| wide.first().is_none_or(|(lift, ..)| known_from <= z + lift);
        let end = (k0 + 1..zs.len()).find(|&j| zs.get(j).is_none_or(|&z| !ready(z))).unwrap_or(zs.len());
        let real = (from, done_at);
        // With each rest level's answer known ahead, the guess walks down them from what is
        // real: a level that will cut is where the next comes down from.
        let ahead: Vec<(f64, Option<f64>)> = {
            let mut at = real;
            let mut v = Vec::with_capacity(zs.len().saturating_sub(k0));
            for (j, &z) in zs.iter().enumerate().skip(k0) {
                v.push(at);
                at = match will_cut.get(j).copied().flatten() {
                    Some(true) => (z, Some(z)),
                    Some(false) => (at.0, Some(z)),
                    None => at,
                };
            }
            v
        };
        let known = !will_cut.is_empty() && last != Went::Left;
        let guess = move |j: usize| -> (f64, Option<f64>) {
            if j == k0 {
                return real;
            }
            if known && let Some(&g) = ahead.get(j - k0) {
                return g;
            }
            match last {
                Went::Cut => (zs[j - 1], Some(zs[j - 1])),
                Went::NothingToCut => (real.0, Some(zs[j - 1])),
                Went::Left => real,
            }
        };
        let jobs: Vec<(usize, (f64, Option<f64>))> =
            (k0..end).map(|j| (j, guess(j))).filter(|(j, g)| held.get(*j).is_none_or(|h| h.iter().all(|(on, _)| on != g))).collect();
        // How far each level has got (0 to 1, as the bits of an f64: for numbers of one sign
        // their order is the numbers' order, so the largest wins and the share never goes back).
        let got: Vec<AtomicU64> = jobs.iter().map(|_| AtomicU64::new(0)).collect();
        let mut wait = || {
            let levels: f64 = got.iter().map(|g| f64::from_bits(g.load(Ordering::Relaxed))).sum();
            shown = shown.max((k0 as f64 + levels) / count as f64).min(1.0);
            surface_stop.report(shown);
        };
        worked += jobs.len();
        let made = spread(
            jobs.len(),
            &|i| {
                let Some(&(j, (from, done_at))) = jobs.get(i) else {
                    return LevelDone(Err(ToolpathError::NoGeometry.into()));
                };
                let quiet = match flag {
                    Some(f) => solidcraft_cam_surface::Stop::on(f),
                    None => solidcraft_cam_surface::Stop::NEVER,
                };
                let reached = |f: f64| {
                    if let Some(g) = got.get(i)
                        && f.is_finite()
                    {
                        g.fetch_max(f.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                    }
                };
                let level = job.level(zs[j], from, done_at, None, quiet, &reached, None);
                reached(1.0);
                LevelDone(level)
            },
            &mut wait,
        );
        for (&(j, on), got) in jobs.iter().zip(made) {
            if let Some(h) = held.get_mut(j) {
                h.push((on, got));
            }
        }
        for j in k0..end {
            let z = zs[j];
            let Some(at) = held.get(j).and_then(|h| h.iter().position(|(on, _)| *on == (from, done_at))) else {
                break;
            };
            stop.check()?;
            let mut o = match held[j].swap_remove(at).1 {
                Some(LevelDone(o)) => o?,
                // A job that was lost is done here.
                None => job.level(z, from, done_at, Some(out.moves.last().map(|m| m.to)), surface_stop, &|_| {}, None)?,
            };
            held[j].clear();
            // The link into the level, from where the tool really is: the one move its own proof
            // could not cover. Not proved, the level is worked out again as one after another
            // would have (it then tries its coarser outline).
            let start = out.moves.last().map(|m| m.to);
            let first = o.moves.iter().position(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Section { .. }));
            if let (true, Some(at), Some(first)) = (o.cut, start, first) {
                match verify(part, stack, None, &o.moves[..=first], Some(at), s.tolerance, surface_stop) {
                    Ok(()) => {}
                    Err(SurfaceError::Unsafe { .. }) => {
                        redone += 1;
                        o = job.level(z, from, done_at, Some(start), surface_stop, &|_| {}, None)?;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            o = job.down_from_floor(o, z, from, done_at, start, &floors, surface_stop)?;
            if !job.lanes_hold(&o, j)? {
                // This level and those below were worked out with the lane it can't take.
                held.iter_mut().for_each(Vec::clear);
                break;
            }
            let high = j.checked_sub(1).and_then(|i| zs.get(i)).copied().unwrap_or(s.top);
            job.stands_after(&o, z, high, lowest)?;
            let lumps = job.lumps_after(&o, z, high)?;
            if lumps {
                lumps_left(&mut out, &o, z);
            }
            last = if o.cut {
                Went::Cut
            } else if o.done {
                Went::NothingToCut
            } else {
                Went::Left
            };
            rubs_on_coarse(&mut o, z, high, s.flutes, &mut thicker);
            keep(o, z, &mut held_off, &mut out, &mut from, &mut done_at, &mut areas, &mut floors, &mut no_room, &mut open, &mut quiet);
            k = j + 1;
            shown = shown.max(k as f64 / count as f64);
            surface_stop.report(shown);
            if lumps {
                // The levels below were worked out without the lump in their way.
                held.iter_mut().for_each(Vec::clear);
                break;
            }
        }
    }
    let mut t = Sums::start();
    let mut steps: Vec<f64> = Vec::new();
    if fine.is_some() || !flats.is_empty() || !s.foot.is_empty() {
        job.step_up(
            &zs,
            &areas,
            (&floors, &no_room, &open),
            fine.unwrap_or(f64::INFINITY),
            &flats,
            &mut out,
            (&mut held_off, &mut steps),
            surface_stop,
            spread,
        )?;
    }
    job.sums.lap(&mut t, "fine steps and flats");
    // (Between two levels on a flat face it was said above.)
    if fine.is_none()
        && !out.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == FLOOR_LEFT_NOTE))
        && let Some((at, left)) = job.left_on_pocket_floors(&zs, &areas, (&no_room, &open), &flats, surface_stop)?
    {
        out.findings.push(Finding { at, kind: FindingKind::note(POCKET_FLOOR_LEFT_NOTE, &[left, at[2]]) });
    }
    job.sums.lap(&mut t, "floors left in pockets");
    let (in_the_way, nothing_at) = job.part_in_the_way(&zs, &steps, surface_stop)?;
    use solidcraft_cam_surface::Part;
    let wide = job.wide();
    let mut kept_out = Vec::new();
    for (part, why) in [(Part::Shank, SHANK_STOCK_LEFT), (Part::Holder, HOLDER_STOCK_LEFT), (Part::Spindle, SPINDLE_STOCK_LEFT)] {
        let of_it = || held_off.iter().filter(|h| h.part == part);
        if let Some(first) = of_it().max_by(|a, b| a.at[2].total_cmp(&b.at[2])) {
            // Under where the part lets the tool down at all no level was looked at, but the tool this
            // line asks for has to reach there too.
            let lowest = nothing_at.unwrap_or(f64::INFINITY);
            let needs = of_it().map(|h| h.needs + (h.at[2] - lowest).max(0.0)).fold(0.0, f64::max);
            // The spindle's is how much longer already, the others' from the tip.
            let has = if part == Part::Spindle { 0.0 } else { wide.iter().filter(|w| w.2 == part).map(|w| w.0).fold(f64::INFINITY, f64::min) };
            let more = if has.is_finite() { (needs - has).max(0.0) } else { needs };
            kept_out.push(KeptOut { part, by_part: false, at: first.at, needs, more, red: true, why });
        }
    }
    kept_out.extend(in_the_way);
    // The finer steps between two levels go further down than the upper one.
    steps.extend(&zs);
    out.findings.extend(stops_short(&kept_out, &steps, s.top));
    sums.lap(&mut t, "the part in the way of the holder");
    let ridge = crate::adaptive::floor_ridge(cutter.radius, cutter.corner, s.ae);
    if ridge >= crate::adaptive::FLOOR_RIDGE_LEAST && standing.bands.lock().is_ok_and(|b| !b.is_empty()) {
        let at = out.moves.first().map_or([0.0; 3], |m| m.to);
        out.findings.push(Finding { at, kind: FindingKind::note(HOLDER_OVER_RIDGES_NOTE, &[ridge]) });
    }
    // Said once, from the highest level down.
    let mut said = false;
    out.findings
        .retain(|f| !matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why == HOLDER_NOT_CHECKED) || !std::mem::replace(&mut said, true));
    sums.lap(&mut t, "step-up levels, whole (wall time)");
    if let Some(b) = began {
        sums.report();
        solidcraft_cam_surface::stage_times::print(
            &format!(
                "3D adaptive: whole roughing (wall time); {} levels, {worked} worked out at once ({} on guesses not kept), {redone} redone for their link",
                zs.len(),
                worked.saturating_sub(zs.len())
            ),
            b.elapsed().as_secs_f64(),
        );
    }
    surface_stop.report(1.0);
    if !out.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }))
        && !out.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached))
    {
        out.findings.push(Finding { at: [0.0, 0.0, s.bottom], kind: FindingKind::note(nothing_cut(&quiet, zs.len()), &[s.top, s.bottom]) });
    }
    // The deepest levels could not be cleared: the red finding there says so, this how much is left.
    if let Some(&lowest) = zs.last() {
        let cleared = done_at.unwrap_or(s.top);
        if cleared > lowest + s.tolerance && out.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)) {
            out.findings.push(Finding { at: [0.0, 0.0, lowest], kind: FindingKind::note(BOTTOM_LEFT_NOTE, &[cleared - lowest, lowest]) });
        }
    }
    if s.flats.is_empty()
        && let Some((floor, left)) = left_on_floors(&zs, fine, s)
    {
        out.findings.push(Finding { at: [0.0, 0.0, floor], kind: FindingKind::note(FLOOR_LEFT_NOTE, &[left, floor]) });
    }
    if s.steered
        && feeds.both_ways
        && let Some(first) = out.moves.first()
    {
        out.findings.push(Finding { at: first.to, kind: FindingKind::note(STEERED_OFF_NOTE, &[]) });
    }
    out.findings = said_once(std::mem::take(&mut out.findings));
    // A corner or note met again on every level is listed once (Theo's `across_levels`).
    out.findings = crate::adaptive::across_levels(std::mem::take(&mut out.findings));
    Ok(out)
}

/// A stage of one level that took this long (seconds) gets a line of its own.
pub(crate) const SLOW_STAGE: f64 = 1.0;

/// Time summed by stage over every level of one roughing, on whichever thread worked it out, for
/// the stage-time lines (`MILLMOLD_STAGE_TIMES`); nothing is timed when they are off.
#[derive(Default)]
struct Sums(std::sync::Mutex<Vec<(&'static str, f64, usize)>>);

impl Sums {
    /// When a stage starts, if stage times are on.
    fn start() -> Option<std::time::Instant> {
        solidcraft_cam_surface::stage_times::on().then(std::time::Instant::now)
    }
    /// Adds the time since `t` (and one more of it) to `what`, and restarts `t`.
    fn lap(&self, t: &mut Option<std::time::Instant>, what: &'static str) {
        let Some(at) = t else { return };
        let secs = at.elapsed().as_secs_f64();
        *t = Some(std::time::Instant::now());
        // Said at once when it was slow, with the thread's name or number, so a run that is
        // stopped still shows which level (the thread's last "begins" line) held it up.
        if secs >= SLOW_STAGE {
            solidcraft_cam_surface::stage_times::print(&format!("3D adaptive: slow: {what}"), secs);
        }
        if let Ok(mut v) = self.0.lock() {
            match v.iter_mut().find(|(w, _, _)| *w == what) {
                Some(e) => {
                    e.1 += secs;
                    e.2 += 1;
                }
                None => v.push((what, secs, 1)),
            }
        }
    }
    /// One line a stage: its time summed over the levels (on all cores) and how many times.
    fn report(&self) {
        if let Ok(v) = self.0.lock() {
            for (what, secs, n) in v.iter() {
                solidcraft_cam_surface::stage_times::print(&format!("3D adaptive: {what} (summed over levels, {n} times)"), *secs);
            }
        }
    }
}

/// The tool-fit outlines worked out so far in one roughing, by height, slack and area, shared by
/// the levels' threads. An outline is the same whoever works it out, so which thread's is kept
/// changes nothing.
struct Outlines {
    held: std::sync::Mutex<std::collections::HashMap<[u64; 6], std::sync::Arc<waterline::Level>>>,
    /// The cells of the grids being read now, and the bell for a level waiting to read its own.
    reading: std::sync::Mutex<f64>,
    done: std::sync::Condvar,
    /// The cores the whole roughing has.
    cores: usize,
}

/// Most grid cells read at the same time over all the levels, some 5 bytes each: about 200 MB
/// (George, 2026-12-23: a 30 in part on an 8 GB laptop took it to 90% of its memory). A level
/// whose grid would go over it waits, and its reading then has the cores of those that wait; one
/// on its own is read however big it is.
const CELLS_AT_ONCE: f64 = 40.0e6;

impl Outlines {
    /// For a roughing with the cores a call made now, on this thread, would use.
    fn new() -> Outlines {
        let cores = solidcraft_cam_par::threads();
        Outlines { held: Default::default(), reading: Default::default(), done: Default::default(), cores }
    }
    fn get(&self, key: [u64; 6]) -> Option<std::sync::Arc<waterline::Level>> {
        self.held.lock().ok()?.get(&key).cloned()
    }
    /// The outline at a height nobody read, where the nearest ones read above and below it (with
    /// the same slack and area) have the same cells: every height between them has those cells
    /// too ([`waterline::Level::cells`]).
    fn between(&self, key: [u64; 6]) -> Option<std::sync::Arc<waterline::Level>> {
        let z = f64::from_bits(key[0]);
        let held = self.held.lock().ok()?;
        let (mut low, mut high): (Option<(f64, &std::sync::Arc<waterline::Level>)>, Option<(f64, &std::sync::Arc<waterline::Level>)>) = (None, None);
        for (k, level) in held.iter().filter(|(k, _)| k[1..] == key[1..]) {
            let at = f64::from_bits(k[0]);
            if at <= z && low.is_none_or(|(l, _)| at > l) {
                low = Some((at, level));
            }
            if at >= z && high.is_none_or(|(h, _)| at < h) {
                high = Some((at, level));
            }
        }
        let ((_, low), (_, high)) = (low?, high?);
        (low.cells.is_some() && low.cells == high.cells).then(|| low.clone())
    }
    fn keep(&self, key: [u64; 6], level: waterline::Level) -> std::sync::Arc<waterline::Level> {
        let level = std::sync::Arc::new(level);
        if let Ok(mut held) = self.held.lock() {
            held.insert(key, level.clone());
        }
        level
    }
    /// Runs `read`, which reads a grid of `cells`, once there is room for it ([`CELLS_AT_ONCE`]).
    /// What it reads is the same however long it waits.
    fn read<R>(&self, cells: f64, read: impl FnOnce() -> R) -> R {
        /// Gives the cells back, also when the reading panics.
        struct Room<'a>(&'a Outlines, f64);
        impl Drop for Room<'_> {
            fn drop(&mut self) {
                let mut reading = self.0.reading.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                *reading = (*reading - self.1).max(0.0);
                self.0.done.notify_all();
            }
        }
        let cells = if cells.is_finite() { cells.max(1.0).ceil() } else { 1.0 };
        let mut reading = self.reading.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while *reading > 0.0 && *reading + cells > CELLS_AT_ONCE {
            reading = self.done.wait(reading).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *reading += cells;
        drop(reading);
        let _room = Room(self, cells);
        let at_once = (CELLS_AT_ONCE / cells).max(1.0) as usize;
        solidcraft_cam_par::with_threads((self.cores / at_once).max(solidcraft_cam_par::threads()), read)
    }
}

/// Which of `pieces` holds `region`, known to lie whole in one of them: the one with a point of its
/// edge in it, or nearest it (the edges can be shared, and joined a rounding apart).
fn piece_with(pieces: &[Region2], region: &Region2) -> Option<usize> {
    piece_at(pieces, region.outer.segs.first()?.mid())
}

/// Which of `pieces` holds `p`, or is nearest it.
pub(crate) fn piece_at(pieces: &[Region2], p: solidcraft_math::Vec2) -> Option<usize> {
    let off = |piece: &Region2| {
        let inside = piece.outer.contains(p) && !piece.holes.iter().any(|h| h.contains(p));
        if inside { 0.0 } else { piece.loops().flat_map(|l| &l.segs).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min) }
    };
    (0..pieces.len()).map(|k| (k, off(&pieces[k]))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| k)
}

/// Whether `moves` go down at an angle or round a helix, from nearer `from` than `z`, in a piece of
/// `area` that has some of `air`.
fn ramps_beside_air(moves: &[Move], area: &[Region2], air: &[Region2], [z, from]: [f64; 2]) -> bool {
    let open: Vec<usize> = air.iter().filter_map(|a| piece_with(area, a)).collect();
    moves.windows(2).any(|w| {
        let [p, m] = w else { return false };
        let (across, down) = ((m.to[0] - p.to[0]).det_hypot(m.to[1] - p.to[1]), p.to[2] - m.to[2]);
        matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })
            && down > TOL_LINK
            && p.to[2] - z > 0.5 * (from - z)
            && (across > TOL_LINK || matches!(m.kind, MoveKind::Arc { .. }))
            && piece_at(area, solidcraft_math::Vec2::new(p.to[0], p.to[1])).is_some_and(|k| open.contains(&k))
    })
}

/// The places within `r` of the line from `a` to `b`, square across at `a` and round at `b`.
fn lane_shape(a: solidcraft_math::Vec2, b: solidcraft_math::Vec2, r: f64) -> Region2 {
    let along = (b - a).normalized().unwrap_or(solidcraft_math::Vec2::new(1.0, 0.0));
    let side = solidcraft_math::Vec2::new(along.y, -along.x) * r;
    let segs = vec![
        Seg2::Line { a: a + side, b: b + side },
        Seg2::Arc { center: b, radius: r, start: side.y.det_atan2(side.x), sweep: std::f64::consts::PI },
        Seg2::Line { a: b - side, b: a - side },
        Seg2::Line { a: a - side, b: a + side },
    ];
    Region2 { outer: Loop2 { segs }, holes: Vec::new() }
}

/// What [`Job::air`] needs that does not change with the outline tried ([`Job::beside`]).
struct Beside {
    /// What the tool must stay out of on its way down: each part of it grown by its own radius.
    cover: Vec<Region2>,
    /// The fixtures alone: the tool may cut in beside the stock but never into them.
    fixture_cover: Vec<Region2>,
    /// The level's bounds grown by the reach, less where the tool would cut stock the bounds keep.
    near: Vec<Region2>,
    /// Whether fixtures were there to check.
    checked: bool,
    /// How much wider than the cutter the tool is where it comes down beside the stock (mm): the shank,
    /// or the holder once the level lies that deep in it.
    wider: f64,
}

/// The area of `regions` (mm2).
/// `rest` less its small pieces (each under [`SKIN_PIECE_TOOLS`] of the cutter's disc) where all
/// the material of `section` the cutter reaches from the piece is thinner than `skin` across:
/// nothing of it is left once it is shrunk by half the skin. A piece that can't be measured is
/// kept. `skin` 0 keeps every piece.
fn thick_enough<K: Regions>(kernel: &K, rest: Vec<Region2>, section: &[Region2], radius: f64, skin: f64) -> Vec<Region2> {
    use solidcraft_math::Region2Geom;
    if !(skin > 0.0 && radius > 0.0) {
        return rest;
    }
    let small = SKIN_PIECE_TOOLS * std::f64::consts::PI * radius * radius;
    rest.into_iter()
        .filter(|piece| {
            if piece.area() >= small {
                return true;
            }
            let Some(reach) = crate::remaining::grown_quick(std::slice::from_ref(piece), radius) else { return true };
            let Ok(material) = crate::remaining::meet(kernel, section, &reach) else { return true };
            if material.is_empty() {
                return true;
            }
            offset_regions(kernel, &material, -0.5 * skin).map_or(true, |core| !core.is_empty())
        })
        .collect()
}

/// How big a piece of a rest level's area [`thick_enough`] measures, in the cutter's discs: a
/// larger one is kept as it is.
const SKIN_PIECE_TOOLS: f64 = 4.0;

fn area_of(regions: &[Region2]) -> f64 {
    use solidcraft_math::Region2Geom;
    regions.iter().map(|r| r.area()).sum()
}

/// How a level went, for the guess about the levels below it.
#[derive(Clone, Copy, PartialEq)]
enum Went {
    /// Cut (and so done).
    Cut,
    /// Done with nothing to cut: the tool stays where it was.
    NothingToCut,
    /// Not cleared and left: the next level starts from what this one did.
    Left,
}

/// The rest levels' areas worked out so far in one roughing, by height and band.
#[derive(Default)]
struct Rests(std::sync::Mutex<std::collections::HashMap<(u64, Option<u64>), RestAt>>);

/// Where the skin the levels leave on walls an earlier tool cut keeps the tool's center off, for each
/// level what it and the ones above it leave ([`Job::skins_off`]). `None`: not worked out, nothing is kept off.
struct Skins(Vec<OfLevel>);

#[derive(Default)]
struct OfLevel {
    /// Its area read off the stock alone, and what its passes sweep there; empty, nothing to cut.
    swept: std::sync::OnceLock<Option<(Vec<Region2>, Vec<Region2>)>>,
    /// What it leaves of the stock on walls in its own band ([`Job::skins_own`]).
    own: std::sync::OnceLock<Option<Vec<Region2>>>,
    off: std::sync::OnceLock<Option<SkinOff>>,
    /// The pieces of its area the skins over it would take most of ([`Job::cramped`]).
    cramped: std::sync::OnceLock<Vec<Region2>>,
    /// Where it takes the skins off for such pieces lower down ([`Job::skin_taken`]).
    taken: std::sync::OnceLock<Option<Taken>>,
    /// What the levels down to it leave of the skins once they went for them ([`Job::off_after`]).
    after: std::sync::OnceLock<Option<Vec<Region2>>>,
}

/// Where a level goes to the wall itself ([`Job::skin_taken`]).
struct Taken {
    /// That alone.
    along: Vec<Region2>,
    /// The level's whole area with it.
    rest: Vec<Region2>,
    /// The stock of its band, where nothing else there is to cut.
    section: Option<Vec<Region2>>,
}

/// What stands, and that grown by the cutter's radius.
#[derive(Clone)]
struct SkinOff {
    /// In the level's own band alone.
    own: std::sync::Arc<Vec<Region2>>,
    stands: std::sync::Arc<Vec<Region2>>,
    off: std::sync::Arc<Vec<Region2>>,
}

/// The least share of a piece of a level that must be left for the skins over it to take the rest: with
/// less, the piece is cut whole, and the tool may rub on them.
const SKIN_KEEPS: f64 = 0.5;

/// How far (mm) a short side may leave the arc it stands for, one after another, where an outline doesn't grow as it is
/// ([`Job::grown_near`]): a few tenths of a thousandth of an inch, up to about one.
const GROWN_CHORDS: [f64; 3] = [0.01, 0.03, 0.003];

/// The outlines tried where the kernel refused to clear a level's first, in its slack ([`Job::level_made`]).
const HAIR_COARSER: [f64; 2] = [1.15, 1.3];

/// `regions` with every arc as short sides within `sag` of it.
fn chorded(regions: &[Region2], sag: f64) -> Vec<Region2> {
    let of = |lp: &Loop2| -> Loop2 {
        let mut pts = Vec::new();
        for seg in &lp.segs {
            let n = match seg {
                Seg2::Arc { radius, sweep, .. } if *radius > sag => {
                    (sweep.abs() / (2.0 * (1.0 - sag / radius).det_acos())).ceil().clamp(1.0, 4096.0) as usize
                }
                _ => 1,
            };
            pts.extend((0..n).map(|k| seg.point_at(k as f64 / n as f64)));
        }
        Loop2 { segs: (0..pts.len()).map(|i| Seg2::Line { a: pts[i], b: pts[(i + 1) % pts.len()] }).collect() }
    };
    regions.iter().map(|g| Region2 { outer: of(&g.outer), holes: g.holes.iter().map(of).collect() }).collect()
}

/// Kept this far or farther (mm) off what a level would cut, by the skins over it, it is said.
const SKIN_SAID: f64 = 0.5;

/// How far the corners of `lost` are from `kept` at the most.
fn farthest(lost: &[Region2], kept: &[Region2]) -> f64 {
    let corners = lost.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).map(|s| s.start());
    corners.filter_map(|p| Some(crate::link::nearest_inside(kept, p)?.dist(p))).fold(0.0, f64::max)
}

/// A rest level's area ([`Job::rest_at`]).
#[derive(Clone)]
enum RestAt {
    /// Nothing to cut: `done` (else no material left at all), and why.
    Nothing { done: bool, quiet: Quiet },
    /// The area to clear, the section it was read from, and the wall skin that shortened the
    /// reach with the area the whole radius would reach.
    /// `closer`: the same section by [`Remaining::closer`], where the area was read from that.
    Rest { rest: Vec<Region2>, section: Vec<Region2>, closer: Option<Vec<Region2>>, skinned: Option<(f64, Option<Vec<Region2>>)> },
}

/// Where the tool's center may not be at a level for what the levels above left standing.
#[derive(Default)]
struct KeptOff {
    /// For the shank and holder ([`Job::hold_off`]).
    holder: Vec<Region2>,
    /// For lumps not reached ([`Job::lumps_off`]).
    lumps: Vec<Region2>,
    /// For the skins left on walls over the flutes ([`Job::skins_over`]).
    skins: Vec<Region2>,
    /// All of them.
    all: Vec<Region2>,
}

/// A space between two levels, with the step-up levels to cut in it ([`Job::gap`]).
struct Space<'a> {
    /// The height the tool comes down from: the nearest cleared level above, or the stock's top.
    high: f64,
    /// The level right above, where an earlier operation left nothing over it: the tool comes down
    /// from there if the stock shows it clear.
    open: Option<f64>,
    /// The area the level at the bottom of the space cleared, if it cleared any.
    seed: Option<&'a [Region2]>,
    /// The height of the level that cleared it.
    low: f64,
    /// The heights from the bottom up, and whether each stands just above a flat.
    heights: Vec<(f64, bool)>,
    /// The levels cut, and the stock each left standing.
    floors: &'a [Floor],
}

/// The most the corners it is fitted from stand inside its arcs, and the most the fit leaves
/// out of those, mm.
const SMOOTH_SAG: f64 = 0.001;

/// Outlines with fewer pieces than this are left as they are.
const SMOOTH_MIN_PIECES: usize = 48;

/// `regions` (a stock section grown by the tool's radius) with each outline as few lines and
/// arcs, taking in at most `take_in` and leaving out at most twice
/// [`SMOOTH_SAG`]. The
/// simulation's sections are made of squares, so a round or slanted side comes as hundreds of
/// stair steps, each an arc of its own once grown, though they stray from the true side by less
/// than a square; every front of the clearing carried them all, and each boolean took seconds (George's 1.0 bar,
/// 2026-12-22). A region whose fit does not hold together is left as it is.
fn smoothed(regions: Vec<Region2>, take_in: f64) -> Vec<Region2> {
    let fit = |lp: &Loop2| -> Loop2 {
        if lp.segs.len() < SMOOTH_MIN_PIECES {
            return lp.clone();
        }
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for seg in &lp.segs {
            let n = match seg {
                Seg2::Arc { radius, sweep, .. } if *radius > SMOOTH_SAG => {
                    let step = 2.0 * (1.0 - SMOOTH_SAG / radius).det_acos();
                    (sweep.abs() / step).ceil().clamp(1.0, 4096.0) as usize
                }
                _ => 1,
            };
            for k in 0..n {
                let q = seg.point_at(k as f64 / n as f64);
                pts.push([q.x, q.y]);
            }
        }
        let fitted = crate::outline::fit_band(&pts, take_in, SMOOTH_SAG);
        let (was, now) = (lp.signed_area(), fitted.signed_area());
        let most = take_in * crate::geom2::length(&lp.segs) + 1e-6;
        if fitted.segs.len() < lp.segs.len() && (now - was).abs() <= most { fitted } else { lp.clone() }
    };
    regions.into_iter().map(|g| Region2 { outer: fit(&g.outer), holes: g.holes.iter().map(fit).collect() }).collect()
}

/// Stock left at a level for the holder's sake smaller than this (mm2) is not named.
const HELD_LEAST: f64 = 1.0;

/// How far the strip between a rest area and the air beside it overlaps both (mm).
const ENTRY_JOIN: f64 = 0.02;

/// What every level of one roughing shares.
struct Job<'a, K: Regions + Sync> {
    kernel: &'a K,
    part: &'a dyn Surface,
    stack: &'a Stack,
    cutter: Cutter,
    boundary: &'a [Region2],
    s: &'a Rough3d,
    feeds: &'a Feeds,
    remaining: Option<&'a dyn Remaining>,
    extent: ([f64; 2], [f64; 2]),
    /// How a level's separate pieces are planned at the same time (see
    /// [`crate::adaptive::clear_level_spread`]); `None`, one after another.
    pieces: Option<crate::adaptive::Spread<'a>>,
    outside: Option<Outside<'a>>,
    outlines: &'a Outlines,
    sums: &'a Sums,
    rests: &'a Rests,
    skins: &'a Skins,
    kept: &'a Kept,
    standing: &'a Standing,
    ways: &'a Ways,
}

/// The ways in through stock past the boundary ([`Job::ways_in`]), worked out when a level first wants one.
struct Ways {
    /// The levels' heights, from the top down.
    zs: Vec<f64>,
    got: std::sync::Mutex<WaysGot>,
}

/// A lane past the boundary, for the tool's center and as wide as the tool cuts it.
#[derive(Clone, Debug)]
struct Lane {
    center: Region2,
    cut: Region2,
    at: solidcraft_math::Vec2,
}

#[derive(Default)]
struct WaysGot {
    /// `None`: not looked for yet.
    lanes: Option<Vec<Lane>>,
    /// The first level they are for.
    first: Option<usize>,
    /// The lanes the levels kept so far cut, and down to where.
    opened: Vec<(Lane, f64)>,
    /// How many times they were looked for again ([`Job::lanes_hold`]).
    again: usize,
}

/// How often lanes are looked for again before the levels left go down as without any.
const LANES_AGAIN: usize = 2;

impl<K: Regions + Sync> Job<'_, K> {
    /// The heights above the tip where the shank or holder is wider than the cutter and than
    /// everything below it, with how wide (radius) and which it is, from the bottom up. What is no wider goes only
    /// where the cutter has been.
    fn wide(&self) -> Vec<(f64, f64, solidcraft_cam_surface::Part)> {
        let mut parts: Vec<_> =
            self.stack.pieces.iter().filter(|p| p.part != solidcraft_cam_surface::Part::Flutes).map(|p| (p.lift, p.radius, p.part)).collect();
        parts.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
        let mut widest = self.cutter.radius + TOL_LINK;
        parts.retain(|&(_, r, _)| {
            let wider = r > widest;
            widest = widest.max(r);
            wider
        });
        parts
    }

    /// Whether a foot stands along the walls over the level at `z` that the tool's body meets: one of the
    /// levels above has the next one deeper below it than the flutes take off, and nothing cuts its foot
    /// after that, at this level or any below ([`Rough3d::body_over`]).
    fn foot_over(&self, z: f64) -> bool {
        let s = self.s;
        s.body_over.is_some_and(|over| self.foot_left(z, over).is_some())
    }

    /// The highest level over `z` with the next one more than `over` below it.
    fn foot_left(&self, z: f64, over: f64) -> Option<f64> {
        let s = self.s;
        let zs = levels_cut(s).unwrap_or_default();
        zs.windows(2).find(|w| w[0] > z + TOL_LINK && w[0] - w[1] > over + SHANK_ON_FOOT_LEAST).map(|w| w[0])
    }

    /// The `moves` of the level at `z` kept off the feet standing on the walls above it as they go up and down.
    fn off_the_feet(&self, moves: Vec<Move>, z: f64, here: &[Region2], area: &[Region2], stock: Option<&[Region2]>) -> Vec<Move> {
        let (s, corner) = (self.s, self.cutter.corner);
        let Some(foot) = s.foot_cut.and_then(|over| self.foot_left(z, over)) else { return moves };
        let slack = 4.0 * s.tolerance;
        let (cutting, plunge) = (self.feeds.cutting, self.feeds.plunge);
        let feet =
            crate::landing::Feet { z, top: foot + corner + slack, radius: self.cutter.radius, corner, slack, here, area, stock, cutting, plunge };
        crate::landing::lifts_off_the_walls(moves, &feet)
    }

    /// The stock the holder is kept off: what is left of it, else the setup's.
    fn stock(&self) -> Option<&dyn Remaining> {
        self.remaining.or(self.outside.map(|o| o.stock))
    }

    /// The stock over the toolpath's top. The first level, at `first`, cuts through a layer of it
    /// (what a facing left out of the setup's plain stock, too) where nothing wider than the cutter
    /// comes down that far; more than that, no level cuts.
    fn stands_over_top(&self, first: f64) -> Result<(), Rough3dError> {
        let top = self.stock().and_then(Remaining::top).unwrap_or(f64::NEG_INFINITY);
        if top > self.s.top + self.s.tolerance && !self.cuts_from_over(first, top) { self.stands(self.s.top, top, &[]) } else { Ok(()) }
    }

    /// Whether a level at `z` cuts the stock over the toolpath's top, up to `top`, with it.
    fn cuts_from_over(&self, z: f64, top: f64) -> bool {
        self.wide().first().is_none_or(|(lift, ..)| top <= z + lift)
    }

    /// After the level at `z` is kept: what it left standing between it and `high`, the level above,
    /// where the holder comes down that far on the way to `lowest`.
    fn stands_after(&self, o: &LevelOut, z: f64, high: f64, lowest: f64) -> Result<(), Rough3dError> {
        let over = self.stock().and_then(Remaining::top).filter(|&top| high >= self.s.top && top > high && self.cuts_from_over(z, top));
        let high = over.unwrap_or(high);
        if self.wide().first().is_none_or(|(lift, ..)| lowest + lift >= high) {
            return Ok(());
        }
        self.stands(z, high, if o.cut { o.went.as_deref().unwrap_or_default() } else { &[] })
    }

    /// Adds the stock standing from `low` to `high` once the tool's center has been all over `area`.
    fn stands(&self, low: f64, high: f64, area: &[Region2]) -> Result<(), Rough3dError> {
        let Some(stock) = self.stock() else { return Ok(()) };
        let last = self.standing.bands.lock().ok().and_then(|b| b.last().cloned());
        let work = || -> Result<Vec<Region2>, ToolpathError> {
            // What the rounded corner leaves at `low` the next level cuts, from its own height up.
            let left = self.not_swept(stock, (low, high), area, high - low)?;
            self.joined(last.as_ref().and_then(|b| b.stands.as_deref()).cloned().unwrap_or_default(), left)
        };
        let stands = if last.as_ref().is_some_and(|b| b.stands.is_none()) {
            None
        } else {
            match work() {
                Ok(all) => Some(std::sync::Arc::new(all)),
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(_) => None,
            }
        };
        if let Ok(mut b) = self.standing.bands.lock() {
            b.push(Band { low, high, area: std::sync::Arc::new(area.to_vec()), stands });
        }
        Ok(())
    }

    /// The stock from `low` to `high` the tool does not sweep with its center all over `area` at
    /// `low`, as wide as it is `up` above its tip; never told smaller than it is.
    fn not_swept(&self, stock: &dyn Remaining, (low, high): (f64, f64), area: &[Region2], up: f64) -> Result<Vec<Region2>, ToolpathError> {
        let section = section_of(stock, low, high, self.s.tolerance)?;
        let (r, corner) = (self.cutter.radius, self.cutter.corner);
        let rise = (corner - up).clamp(0.0, corner);
        let wide = r - corner + (corner * corner - rise * rise).max(0.0).sqrt() - self.s.tolerance - crate::offset::ABOUT;
        if area.is_empty() || wide <= 0.0 {
            return Ok(section);
        }
        crate::remaining::combine(self.kernel, &section, &crate::offset::grown_about(self.kernel, area, wide)?, BoolOp::Cut)
    }

    /// Two areas as one. Two that all but touch along a wall the kernel refuses; with the arcs of one as short sides
    /// ([`GROWN_CHORDS`]) they cross or stay apart.
    fn joined(&self, a: Vec<Region2>, b: Vec<Region2>) -> Result<Vec<Region2>, ToolpathError> {
        let both = |b: &[Region2]| crate::remaining::combine(self.kernel, &a, b, BoolOp::Union);
        match (a.is_empty(), b.is_empty()) {
            (true, _) => Ok(b),
            (_, true) => Ok(a),
            _ => both(&b).or_else(|why| GROWN_CHORDS.into_iter().find_map(|sag| both(&chorded(&b, sag)).ok()).ok_or(why)),
        }
    }

    /// Where the tool's center may not be at `z`, for its shank and holder to clear the stock still
    /// standing above ([`HOLDER_CLEARANCE`]). Empty where they stay over all of it (George,
    /// 2026-12-24: "it should only check for a holder if the tool goes below the stick out of the
    /// holder from the stock top"); `None` where it could not be worked out.
    fn hold_off(&self, z: f64) -> Result<Option<Vec<Region2>>, ToolpathError> {
        let mut off: Vec<Region2> = Vec::new();
        for i in 0..self.wide().len() {
            match self.part_off(z, i)? {
                PartOff::Clear => {}
                PartOff::Off(grown) => off = self.joined(off, grown.to_vec())?,
                PartOff::Unknown => return Ok(None),
            }
        }
        Ok(Some(off))
    }

    /// After the level at `z` is kept: the lumps of stock it could not reach, wider than the load
    /// (less is a sliver the next level takes along), which the levels below keep off. Whether
    /// there are any.
    fn lumps_after(&self, o: &LevelOut, z: f64, high: f64) -> Result<bool, Rough3dError> {
        if o.unreached.is_empty() {
            return Ok(false);
        }
        let work = || -> Result<bool, ToolpathError> {
            // With no stock handed over there may be some anywhere the level did not reach.
            let left = match self.stock() {
                Some(stock) => crate::remaining::meet(self.kernel, &o.unreached, &section_of(stock, z, high.max(z), self.s.tolerance)?)?,
                None => o.unreached.clone(),
            };
            Ok(!left.is_empty() && !offset_regions(self.kernel, &left, -self.s.ae / 2.0)?.is_empty())
        };
        match work() {
            Ok(false) => return Ok(false),
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
            // Not known to be a sliver: a lump.
            Ok(true) | Err(_) => {}
        }
        let off = crate::remaining::grown(self.kernel, &o.unreached, self.s.tolerance).unwrap_or_else(|_| o.unreached.clone());
        self.standing.lumps.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((z, off));
        Ok(true)
    }

    /// Where the tool's center may not be at `z` for the lumps the levels above could not reach.
    fn lumps_off(&self, z: f64) -> Result<Vec<Region2>, ToolpathError> {
        let lumps = self.standing.lumps.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let mut off = Vec::new();
        for (_, lump) in lumps.into_iter().filter(|(at, _)| *at > z + TOL_LINK) {
            off = self.joined(off, lump)?;
        }
        Ok(off)
    }

    /// Where in `area` the tool's center may not be at `z` for the skin the levels above leave on a wall
    /// ([`Remaining::wall_skin`]) over the tool's flutes: cut to the wall itself under one, the shank rubbed
    /// on it and every lift went through it at a rapid. And whether the tool may still rub on one: where
    /// keeping off it would leave most of a piece, or it can't be worked out ([`MAY_RUB_NOTE`]).
    fn skins_over(&self, z: f64, area: &[Region2], stop: solidcraft_cam_surface::Stop<'_>) -> Result<(Vec<Region2>, bool), ToolpathError> {
        let flutes = self.s.flutes;
        let (Some(r), low) = (self.remaining, z + flutes) else { return Ok((Vec::new(), false)) };
        if area.is_empty() || low >= r.top().unwrap_or(f64::NEG_INFINITY) || self.wall_skin(r) <= 0.0 {
            return Ok((Vec::new(), false));
        }
        let Some(last) = self.band_over(z) else { return Ok((Vec::new(), false)) };
        let Some(mut off) = self.off_after(r, last, stop) else { return Ok((Vec::new(), true)) };
        let mut rubs = false;
        for piece in area {
            let one = std::slice::from_ref(piece);
            if self.mostly_lost(one, &off)? {
                off = crate::remaining::combine(self.kernel, &off, one, BoolOp::Cut)?;
                rubs = true;
            }
        }
        Ok((off, rubs))
    }

    /// The lowest level whose band reaches over the flutes of the tool at `z`.
    fn band_over(&self, z: f64) -> Option<usize> {
        let (zs, low) = (&self.ways.zs, z + self.s.flutes);
        let over = |j: usize| j.checked_sub(1).and_then(|i| zs.get(i)).copied().unwrap_or(f64::INFINITY) > low + TOL_LINK;
        (0..zs.len()).rev().find(|&j| zs[j] > z + TOL_LINK && over(j))
    }

    /// Whether keeping off `off` would leave most of `piece`.
    fn mostly_lost(&self, piece: &[Region2], off: &[Region2]) -> Result<bool, ToolpathError> {
        Ok(area_of(&crate::remaining::combine(self.kernel, piece, off, BoolOp::Cut)?) < SKIN_KEEPS * area_of(piece))
    }

    /// The pieces of the `j`th level the skins over it would take most of, by the stock alone. None where that
    /// can't be worked out: the level itself says so.
    fn cramped(&self, r: &dyn Remaining, j: usize, stop: solidcraft_cam_surface::Stop<'_>) -> &[Region2] {
        let work = || -> Option<Vec<Region2>> {
            let z = *self.ways.zs.get(j)?;
            if z + self.s.flutes >= r.top()? || self.wall_skin(r) <= 0.0 {
                return None;
            }
            let last = self.band_over(z)?;
            let (went, _) = self.swept(r, j, stop)?;
            if went.is_empty() {
                return None;
            }
            let SkinOff { off, .. } = self.skins_off(r, last, self.s.flutes, stop)?;
            let mut lost = Vec::new();
            for piece in went {
                if self.mostly_lost(std::slice::from_ref(piece), &off).ok()? {
                    lost.push(piece.clone());
                }
            }
            Some(lost)
        };
        self.skins.0.get(j).map_or(&[], |l| l.cramped.get_or_init(|| work().unwrap_or_default()))
    }

    /// Where the `i`th level goes to the wall itself, for the pieces lower down that the skins would take most
    /// of ([`Job::cramped`]): along the skins its flutes take within the shank's reach of such a piece. `None`:
    /// nowhere, or it can't be worked out, and then no level counts on it.
    fn skin_taken(&self, r: &dyn Remaining, i: usize, stop: solidcraft_cam_surface::Stop<'_>) -> Option<&Taken> {
        let work = || -> Option<Taken> {
            let (zs, flutes) = (&self.ways.zs, self.s.flutes);
            let z = *zs.get(i)?;
            let mut near: [Vec<Region2>; 2] = Default::default();
            for (j, &low) in zs.iter().enumerate().skip(i + 1) {
                let Some(last) = self.band_over(low) else { continue };
                // The level under the last band takes the foot the cutter's corner leaves of it.
                let foot = i == last + 1 && zs[last] + self.cutter.corner > low + flutes + TOL_LINK && zs[last] + self.cutter.corner <= z + flutes;
                if i > last && !foot {
                    continue;
                }
                let pieces = self.cramped(r, j, stop);
                if !pieces.is_empty() {
                    let slot = &mut near[usize::from(foot)];
                    *slot = self.joined(std::mem::take(slot), pieces.to_vec()).ok()?;
                }
            }
            let mut along = Vec::new();
            for (near, band) in near.into_iter().zip([Some(i), i.checked_sub(1)]) {
                let Some(band) = band.filter(|_| !near.is_empty()) else { continue };
                let SkinOff { own, .. } = self.skins_off(r, band, flutes, stop)?;
                let reach = self.grown_near(&near, self.cutter.radius + self.s.tolerance)?;
                let skins = crate::remaining::meet(self.kernel, &own, &reach).ok()?;
                if !skins.is_empty() {
                    // Less a tolerance: along the wall, and not in the air beside it.
                    let by = to_clear(self.kernel, self.boundary, &skins, self.cutter.radius - self.s.tolerance).ok()?;
                    along = self.joined(along, by).ok()?;
                }
            }
            // Not where it keeps off the skins over its own flutes.
            if !along.is_empty()
                && z + flutes < r.top()?
                && let Some(over) = self.band_over(z)
            {
                along = crate::remaining::combine(self.kernel, &along, &self.off_after(r, over, stop)?, BoolOp::Cut).ok()?;
            }
            if along.is_empty() {
                return None;
            }
            let band = i.checked_sub(1).and_then(|i| zs.get(i)).copied();
            Some(match self.rest_alone(r, z, band, &mut None).ok()? {
                RestAt::Rest { rest, .. } => Taken { rest: self.joined(rest, along.clone()).ok()?, along, section: None },
                RestAt::Nothing { .. } => {
                    let high = band.unwrap_or(self.s.top.max(r.top().unwrap_or(z))).max(z);
                    let skin = skin_allowed(r.floor_skin()).min(0.25 * self.s.stepdown);
                    let section = section_of(r, (z + skin).min(high), high, self.s.tolerance).ok()?;
                    Taken { rest: along.clone(), along, section: Some(section) }
                }
            })
        };
        self.skins.0.get(i)?.taken.get_or_init(work).as_ref()
    }

    /// What of the skins down to the `last`th level's band the tool keeps off under them: [`Job::skins_off`], once the
    /// levels went for them ([`Job::skin_taken`]).
    fn off_after(&self, r: &dyn Remaining, last: usize, stop: solidcraft_cam_surface::Stop<'_>) -> Option<Vec<Region2>> {
        let work = || -> Option<Vec<Region2>> {
            let (zs, flutes) = (&self.ways.zs, self.s.flutes);
            let mut swept: Vec<Vec<Region2>> = Vec::new();
            for (i, &z) in zs.iter().enumerate().take(last + 1) {
                swept.push(match self.skin_taken(r, i, stop) {
                    Some(t) => self.swept_by(z, &t.along, stop)?.1,
                    None => Vec::new(),
                });
            }
            if swept.iter().all(Vec::is_empty) {
                return self.skins_off(r, last, flutes, stop).map(|s| s.off.to_vec());
            }
            let mut stands = Vec::new();
            for j in 0..=last {
                let mut own = self.skins_off(r, j, flutes, stop)?.own.to_vec();
                let high = j.checked_sub(1).map_or(self.s.top.max(r.top()?), |i| zs[i]);
                for (_, swept) in swept.iter().enumerate().skip(j).take_while(|(i, _)| *i == j || zs[*i] + flutes >= high) {
                    if !swept.is_empty() && !own.is_empty() {
                        own = crate::remaining::combine(self.kernel, &own, swept, BoolOp::Cut).ok()?;
                    }
                }
                stands = self.joined(stands, own).ok()?;
            }
            if stands.is_empty() {
                return Some(stands);
            }
            Some(smoothed(self.grown_near(&stands, self.cutter.radius)?, self.s.tolerance))
        };
        self.skins.0.get(last)?.after.get_or_init(work).clone()
    }

    /// The wall skin a rest level leaves, of the stock its area is read from.
    fn wall_skin(&self, r: &dyn Remaining) -> f64 {
        let by = r.closer().unwrap_or(r);
        wall_skin_allowed(by.wall_skin(), by.section_spread(self.s.tolerance))
    }

    /// `regions` grown by `d`. Passes round a strip that comes back on itself leave outlines with tips and gaps as
    /// thin as a needle, which the kernel refuses to grow after seconds: their arcs are taken as short sides then
    /// ([`GROWN_CHORDS`]), and only a region none of that grows is asked of the kernel.
    fn grown_near(&self, regions: &[Region2], d: f64) -> Option<Vec<Region2>> {
        let quick = |g: &[Region2]| {
            crate::offset::grown_unasked(g, d).or_else(|| GROWN_CHORDS.into_iter().find_map(|sag| crate::offset::grown_unasked(&chorded(g, sag), d)))
        };
        if let Some(all) = quick(regions) {
            return Some(all);
        }
        let mut all = Vec::new();
        for region in regions {
            let one = std::slice::from_ref(region);
            let one = match quick(one) {
                Some(one) => one,
                None => crate::offset::grown_about(self.kernel, one, d).ok()?,
            };
            all = self.joined(all, one).ok()?;
        }
        Some(all)
    }

    /// What the `i`th level's passes sweep, a tolerance more: what two levels' outlines of one wall differ
    /// by is no skin.
    fn swept(&self, r: &dyn Remaining, i: usize, stop: solidcraft_cam_surface::Stop<'_>) -> Option<&(Vec<Region2>, Vec<Region2>)> {
        let work = || -> Option<(Vec<Region2>, Vec<Region2>)> {
            let zs = &self.ways.zs;
            let (&z, band) = (zs.get(i)?, i.checked_sub(1).and_then(|i| zs.get(i)).copied());
            let RestAt::Rest { rest, .. } = self.rest_alone(r, z, band, &mut None).ok()? else { return Some(Default::default()) };
            self.swept_by(z, &rest, stop)
        };
        self.skins.0.get(i)?.swept.get_or_init(work).as_ref()
    }

    /// Where the tool's center goes of `rest` at `z`, and what it sweeps there.
    fn swept_by(&self, z: f64, rest: &[Region2], stop: solidcraft_cam_surface::Stop<'_>) -> Option<(Vec<Region2>, Vec<Region2>)> {
        // As the level itself reads it, so the outline is worked out once.
        let at = self.looked_at(rest);
        let slack = self.s.tolerance;
        let cell = waterline::cell_for(at.0, at.1, slack.max(waterline::MIN_SEGMENT));
        let here = regions_of(&self.outline(z, slack, at, stop).ok()?.loops, slack, STEPS * cell);
        let went = crate::remaining::meet(self.kernel, &here, rest).ok()?;
        if went.is_empty() {
            return Some(Default::default());
        }
        let swept = self.grown_near(&went, self.cutter.radius + slack)?;
        Some((went, swept))
    }

    /// What the levels leave of the stock on walls in the `j`th level's own band ([`Job::skins_off`]).
    fn skins_own(&self, r: &dyn Remaining, j: usize, flutes: f64, stop: solidcraft_cam_surface::Stop<'_>) -> Option<&Vec<Region2>> {
        let zs = &self.ways.zs;
        let work = || -> Option<Vec<Region2>> {
            let (&z, band) = (zs.get(j)?, j.checked_sub(1).and_then(|i| zs.get(i)).copied());
            let by = r.closer().unwrap_or(r);
            let high = band.unwrap_or(self.s.top.max(by.top()?)).max(z);
            let mut stands = match self.rest_alone(r, z, band, &mut None).ok()? {
                RestAt::Rest { section, closer, .. } => closer.unwrap_or(section),
                RestAt::Nothing { .. } => {
                    let skin = skin_allowed(by.floor_skin().max(0.0)).min(0.25 * self.s.stepdown);
                    section_of(by, (z + skin).min(high), high, self.s.tolerance).ok()?
                }
            };
            for i in (j..zs.len()).take_while(|&i| i == j || zs[i] + flutes >= high) {
                if stands.is_empty() {
                    break;
                }
                let (_, swept) = self.swept(r, i, stop)?;
                if !swept.is_empty() {
                    stands = crate::remaining::combine(self.kernel, &stands, swept, BoolOp::Cut).ok()?;
                }
            }
            Some(stands)
        };
        self.skins.0.get(j)?.own.get_or_init(work).as_ref()
    }

    /// Works out what the skins over the flutes need of each level, on every core: the first level asked needs
    /// it of all of them, and the others would wait for it.
    fn skins_ahead(&self, r: &dyn Remaining, spread: Spread<'_>, flag: Option<&std::sync::atomic::AtomicBool>) {
        let zs = &self.ways.zs;
        // The levels down to the last whose skins a level lower down is kept off.
        let Some(last) = r
            .top()
            .filter(|_| self.wall_skin(r) > 0.0)
            .and_then(|top| zs.iter().filter(|z| **z + self.s.flutes < top).filter_map(|z| self.band_over(*z)).max())
        else {
            return;
        };
        let mut t = Sums::start();
        let stop = || flag.map_or(solidcraft_cam_surface::Stop::NEVER, solidcraft_cam_surface::Stop::on);
        let on_all = |n: usize, work: &(dyn Fn(usize) + Sync)| {
            spread(
                n,
                &|j| {
                    work(j);
                    LevelDone(Ok(LevelOut::default()))
                },
                &mut || {},
            );
        };
        on_all(zs.len(), &|j| {
            let _ = self.swept(r, j, stop());
        });
        self.sums.lap(&mut t, "skins on walls: what the levels sweep");
        if flag.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
            return;
        }
        on_all(last + 1, &|j| {
            let _ = self.skins_own(r, j, self.s.flutes, stop());
        });
        let _ = self.skins_off(r, last, self.s.flutes, stop());
        self.sums.lap(&mut t, "skins on walls: what they leave");
        if flag.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
            return;
        }
        on_all(zs.len(), &|j| {
            let _ = self.cramped(r, j, stop());
        });
        self.sums.lap(&mut t, "skins on walls: the pieces under them");
    }

    /// What the levels down to the `j`th leave of the stock on walls, their area read off the stock alone:
    /// it is the same whichever level is worked out first. The levels whose flutes, `flutes` long, reach all the way up a band
    /// take what stands in it too.
    fn skins_off(&self, r: &dyn Remaining, j: usize, flutes: f64, stop: solidcraft_cam_surface::Stop<'_>) -> Option<SkinOff> {
        let above = match j.checked_sub(1) {
            Some(i) => Some(self.skins_off(r, i, flutes, stop)?),
            None => None,
        };
        let work = || -> Option<SkinOff> {
            let stands = self.skins_own(r, j, flutes, stop)?.clone();
            if stands.is_empty()
                && let Some(above) = &above
            {
                return Some(SkinOff { own: std::sync::Arc::default(), ..above.clone() });
            }
            let own = std::sync::Arc::new(stands.clone());
            let stands = self.joined(above.map(|a| a.stands.to_vec()).unwrap_or_default(), stands).ok()?;
            let off = match stands.is_empty() {
                true => Vec::new(),
                false => self.grown_near(&stands, self.cutter.radius)?,
            };
            Some(SkinOff { own, stands: stands.into(), off: smoothed(off, self.s.tolerance).into() })
        };
        self.skins.0.get(j)?.off.get_or_init(work).clone()
    }

    /// [`Job::hold_off`] for the `i`th wide part alone.
    fn part_off(&self, z: f64, i: usize) -> Result<PartOff, ToolpathError> {
        let Some(&(lift, radius, _)) = self.wide().get(i) else { return Ok(PartOff::Clear) };
        let bands = self.standing.bands.lock().map(|b| b.clone()).unwrap_or_default();
        let low = z + lift;
        let Some((k, band)) = bands.iter().enumerate().rev().find(|(_, b)| b.high > low + TOL_LINK) else { return Ok(PartOff::Clear) };
        let Some(stands) = &band.stands else { return Ok(PartOff::Unknown) };
        // Low enough to meet what the cutter's rounded corner left at the foot of the band.
        let foot = Some(low).filter(|&low| low < band.low + self.cutter.corner);
        let key = (k, i, foot.map(f64::to_bits));
        if let Some(g) = self.standing.grown.lock().ok().and_then(|g| g.get(&key).cloned()) {
            return Ok(PartOff::Off(g));
        }
        let mut stands = stands.to_vec();
        if let (Some(low), Some(stock)) = (foot, self.stock()) {
            stands = self.joined(stands, self.not_swept(stock, (band.low, band.high), &band.area, low - band.low)?)?;
        }
        let g = crate::offset::grown_about(self.kernel, &stands, radius + HOLDER_CLEARANCE + 2.0 * SMOOTH_SAG + crate::offset::ABOUT)?;
        let g = std::sync::Arc::new(smoothed(g, self.s.tolerance));
        if let Ok(mut all) = self.standing.grown.lock() {
            all.insert(key, g.clone());
        }
        Ok(PartOff::Off(g))
    }

    /// What the level at `z` leaves for the holder's sake: `lost`, the part of its area not gone
    /// over, less what the tool still cuts from the rest (`kept`). `None` where that is nothing.
    fn held(&self, z: f64, from: f64, lost: &[Region2], kept: &[Region2]) -> Result<Option<HeldOff>, ToolpathError> {
        let kernel = self.kernel;
        let Some(stock) = self.stock() else { return Ok(None) };
        let Some(p) = self.left_of(z, from, lost, kept, self.s.tolerance)? else { return Ok(None) };
        // Which part is in the way: the lowest one that is, since what is above it may be too.
        let (mut part, mut radius, mut lift) = (solidcraft_cam_surface::Part::Holder, 0.0, 0.0);
        for (i, (at, r, of)) in self.wide().into_iter().enumerate() {
            if let PartOff::Off(off) = self.part_off(z, i)?
                && !crate::remaining::meet(kernel, &off, lost)?.is_empty()
            {
                (part, radius, lift) = (of, r, at);
                break;
            }
        }
        // The highest stock there: the tool must be that long below the holder.
        let bands = self.standing.bands.lock().map(|b| b.clone()).unwrap_or_default();
        let near = crate::offset::grown_about(kernel, lost, radius + HOLDER_CLEARANCE)?;
        let mut top = stock.top().unwrap_or(from);
        for b in &bands {
            let Some(stands) = &b.stands else { break };
            if !stands.is_empty() && !crate::remaining::meet(kernel, stands, &near)?.is_empty() {
                top = b.high;
                break;
            }
        }
        let clears = top - z + HOLDER_CLEARANCE;
        let needs = if part == solidcraft_cam_surface::Part::Spindle { clears - lift } else { clears };
        Ok(Some(HeldOff { at: [p.x, p.y, z], needs, part }))
    }

    /// A place of the stock at `z` that only the tool at `lost` cuts, not at `kept` (told apart to
    /// `near`). `None` where that is next to nothing.
    fn left_of(&self, z: f64, from: f64, lost: &[Region2], kept: &[Region2], near: f64) -> Result<Option<solidcraft_math::Vec2>, ToolpathError> {
        let (kernel, r) = (self.kernel, self.cutter.radius);
        let Some(stock) = self.stock() else { return Ok(None) };
        let section = section_of(stock, z, from.max(z), self.s.tolerance)?;
        let left = crate::remaining::meet(kernel, &section, &crate::offset::grown_about(kernel, lost, r - self.s.tolerance)?)?;
        let left = if left.is_empty() || kept.is_empty() {
            left
        } else {
            crate::remaining::combine(kernel, &left, &crate::offset::grown_about(kernel, kept, r + near)?, BoolOp::Cut)?
        };
        if area_of(&left) < HELD_LEAST {
            return Ok(None);
        }
        let most = left.iter().max_by(|a, b| area_of(std::slice::from_ref(a)).total_cmp(&area_of(std::slice::from_ref(b))));
        Ok(most.and_then(|m| m.outer.segs.first()).map(Seg2::start))
    }

    /// Said where the part itself keeps the shank, holder or spindle out of stock the
    /// cutter alone would reach (George, 2026-12-24: "It didn't even tell me"). The levels keep
    /// off it, but only see less room. `zs`: the levels' heights, from the top down. In red where a
    /// level is not cut at all for it: the toolpath stops short. With the lowest such height. `steps`: the
    /// step-up heights cut between the levels.
    fn part_in_the_way(
        &self,
        zs: &[f64],
        steps: &[f64],
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<(Vec<KeptOut>, Option<f64>), Rough3dError> {
        use solidcraft_cam_surface::{Part, Piece};
        let (Some(top), Some(&low)) = (self.part.bounds().map(|b| b.max[2]), zs.last()) else { return Ok((Vec::new(), None)) };
        // The flat floors between the levels are cut to as well.
        let mut zs: Vec<f64> = zs.iter().chain(self.s.flats.iter().filter(|&&f| f > low && f < self.s.top)).copied().collect();
        zs.sort_by(|a, b| b.total_cmp(a));
        zs.dedup_by(|a, b| (*a - *b).abs() < TOL_LINK);
        let at = self.looked_at(self.boundary);
        let slack = 2.0 * self.s.tolerance;
        let cell = waterline::cell_for(at.0, at.1, self.s.tolerance.max(waterline::MIN_SEGMENT));
        // The cutter raised by `up`, the rest of the tool where it is.
        let room = |z: f64, up: f64, upto: &[Part]| -> Result<Vec<Region2>, Rough3dError> {
            let mut stack = self.stack.clone();
            for part in [Part::Shank, Part::Holder, Part::Spindle] {
                if !upto.contains(&part) {
                    stack = stack.without(part);
                }
            }
            let grown = stack.map(|p| Piece { lift: if p.part == Part::Flutes { p.lift } else { p.lift - up }, ..*p }).widened(slack);
            let level = waterline::level_quick(self.part, &grown, z + up - slack, at.0, at.1, cell, self.s.tolerance, surface_stop)?;
            Ok(crate::remaining::meet(self.kernel, &regions_of(&level.loops, slack, STEPS * cell), self.boundary)?)
        };
        let (mut found, mut nothing_at) = (Vec::new(), None::<f64>);
        let mut with = vec![Part::Flutes];
        for (part, why) in [(Part::Shank, SHANK_PART_LEFT), (Part::Holder, HOLDER_PART_LEFT), (Part::Spindle, SPINDLE_PART_LEFT)] {
            let before = with.clone();
            with.push(part);
            let lift = self.wide().iter().filter(|w| w.2 == part).map(|w| w.0).fold(f64::INFINITY, f64::min);
            if low + lift > top + slack {
                continue;
            }
            // Where stock is left at that height for this part, and whether nothing is cut there.
            let left_over = |z: f64, from: f64| -> Result<Option<(solidcraft_math::Vec2, bool)>, Rough3dError> {
                // The lowest may lie on a floor, where the slack leaves no room for any tool.
                let up = if z <= low { 2.0 * slack } else { 0.0 };
                let (all, kept) = (room(z, up, &before)?, room(z, up, &with)?);
                let lost = crate::remaining::combine(self.kernel, &all, &kept, BoolOp::Cut)?;
                if area_of(&lost) < HELD_LEAST {
                    return Ok(None);
                }
                Ok(self.left_of(z, from, &lost, &kept, 2.0 * (slack + cell))?.map(|p| (p, kept.is_empty())))
            };
            let over = |k: usize| k.checked_sub(1).and_then(|i| zs.get(i)).copied().unwrap_or(self.s.top);
            let left_at = |k: usize| zs.get(k).map_or(Ok(None), |&z| left_over(z, over(k)));
            // From the first height low enough down, not only the lowest: a ledge at the bottom may
            // be clear where the floor round a tall boss over it is not (Vera, 2026-12-24).
            let first = zs.partition_point(|&z| z + lift > top + slack);
            let stride = (zs.len() - first).div_ceil(PART_LOOKS).max(1);
            let mut looks: Vec<usize> = (first..zs.len()).step_by(stride).chain(zs.len().checked_sub(1)).collect();
            looks.dedup();
            // How far down the trouble goes.
            let (mut deepest, mut nothing) = (low, false);
            let (mut hit, mut next) = (None, first);
            for &k in &looks {
                if let Some((p, _)) = left_at(k)? {
                    hit = Some((k, p));
                    break;
                }
                next = k + 1;
            }
            let Some((seen, mut p)) = hit else { continue };
            let mut k = seen;
            for i in next..seen {
                if let Some((q, _)) = left_at(i)? {
                    (k, p) = (i, q);
                    break;
                }
            }
            // The heights not looked at under it count as hit too.
            for &i in looks.iter().rev().take_while(|&&i| i >= k) {
                if let Some((_, whole)) = left_at(i)? {
                    nothing = whole;
                    deepest = zs.get(i + stride - 1).copied().unwrap_or(low);
                    break;
                }
            }
            let mut z = zs.get(k).copied().unwrap_or(low);
            // The steps cut above that level: the highest that leaves some, by halves.
            let mut between: Vec<f64> =
                steps.iter().copied().filter(|&h| h > z + TOL_LINK && h < over(k) - TOL_LINK && h + lift <= top + slack).collect();
            between.sort_by(f64::total_cmp);
            let (mut from, mut upto) = (0, between.len());
            while from < upto {
                let half = (from + upto) / 2;
                match between.get(half) {
                    Some(&h) => match left_over(h, over(k))? {
                        Some((q, _)) => (z, p, from) = (h, q, half + 1),
                        None => upto = half,
                    },
                    None => break,
                }
            }
            let more = top - (deepest + lift) + HOLDER_CLEARANCE;
            // Stopping short is red: the pocket's bottom is not cut (Bill, 2026-12-25). Else a note: the
            // part leaves that stock to a longer tool or another setup.
            if nothing {
                nothing_at = Some(nothing_at.map_or(deepest, |d| d.min(deepest)));
            }
            found.push(KeptOut { part, by_part: true, at: [p.x, p.y, z], needs: more, more, red: nothing, why });
        }
        Ok((found, nothing_at))
    }

    /// The room beside a level's area for the tool to come down outside the stock.
    fn beside_reach(&self) -> f64 {
        if self.outside.is_some() { 2.0 * self.cutter.radius + 2.0 * TOL_LINK } else { 0.0 }
    }

    /// The area a level's outline is read over: `bounds`, and from outside the room beside them.
    fn looked_at(&self, bounds: &[Region2]) -> ([f64; 2], [f64; 2]) {
        let reach = self.beside_reach();
        let (lo, hi) = extent_of(bounds).unwrap_or(self.extent);
        ([lo[0] - reach, lo[1] - reach], [hi[0] + reach, hi[1] + reach])
    }

    /// Where the tool's center may go at `z` when the cut is held to the part's own lower edge at each
    /// place ([`Surface::past_part`]): over the part that comes that low, and a tool width (with the
    /// stock on its walls) round it. `None`: anywhere, as where all of the part comes that low.
    fn beside_part(&self, z: f64, stop: solidcraft_cam_surface::Stop<'_>) -> Result<std::sync::Arc<Option<Vec<Region2>>>, Rough3dError> {
        let Some(past) = self.part.past_part() else { return Ok(std::sync::Arc::new(None)) };
        let key = z.to_bits();
        let work = || -> Result<Option<Vec<Region2>>, Rough3dError> {
            let low = z + self.s.tolerance;
            if past.all_as_low(low, self.cutter.radius, stop)? {
                return Ok(None);
            }
            Ok(Some(crate::remaining::nested_loops(&past.outline_at(low, 2.0 * self.cutter.radius, stop)?)))
        };
        self.kept.beside_part.get(|k| *k == key, || key, work)
    }

    /// A place where the tool could take stock in `bounds` at a level and doesn't, held `beside` the
    /// part: `here` is where its center may stand. `None`: nowhere more than a scrap.
    fn stands_farther_out(
        &self,
        here: &[Region2],
        bounds: &[Region2],
        beside: &[Region2],
        material: Option<&[Region2]>,
    ) -> Result<Option<solidcraft_math::Vec2>, ToolpathError> {
        let reached = crate::remaining::grown(self.kernel, beside, self.cutter.radius)?;
        let mut left = crate::remaining::meet(self.kernel, here, bounds)?;
        if let Some(m) = material {
            left = crate::remaining::meet(self.kernel, &left, m)?;
        }
        let left = crate::remaining::combine(self.kernel, &left, &reached, BoolOp::Cut)?;
        let most =
            (area_of(&left) > HELD_LEAST).then(|| left.iter().max_by(|a, b| a.outer.signed_area().total_cmp(&b.outer.signed_area()))).flatten();
        Ok(most.and_then(|r| r.outer.segs.first()).map(Seg2::start))
    }

    /// The outline of where the tool, widened by `slack` and the margin, may stand at `z` over
    /// the area `at`. It depends only on those, not on what the levels above did: one worked out
    /// for a guess serves the level again, and one height's serves another with the same cells.
    fn outline(
        &self,
        z: f64,
        slack: f64,
        at: ([f64; 2], [f64; 2]),
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<std::sync::Arc<waterline::Level>, Rough3dError> {
        let (lo, hi) = at;
        let key = [z, slack, lo[0], lo[1], hi[0], hi[1]].map(f64::to_bits);
        if let Some(level) = self.outlines.get(key).or_else(|| self.outlines.between(key)) {
            return Ok(level);
        }
        let margin = 0.5 * self.s.tolerance;
        let cell = waterline::cell_for(lo, hi, self.s.tolerance.max(waterline::MIN_SEGMENT));
        let grown = self.stack.widened(margin + slack);
        let cells = (hi[0] - lo[0]) / cell * ((hi[1] - lo[1]) / cell);
        let read = || waterline::level_quick(self.part, &grown, z - margin, lo, hi, cell, self.s.tolerance, surface_stop);
        Ok(self.outlines.keep(key, self.outlines.read(cells, read)?))
    }

    /// Reads the outlines at `zs` (from the top down) ahead, only as many as it takes to know
    /// them all: the two ends, then the middle of every stretch whose ends differ. Beside
    /// straight walls most heights have the outline of the one above (George's 30 in part,
    /// 2026-12-23: 218 heights, a handful of outlines). What fails here fails again, and is
    /// said, at its own level.
    fn read_ahead(&self, zs: &[f64], spread: Spread<'_>, flag: Option<&std::sync::atomic::AtomicBool>) {
        let at = self.looked_at(self.boundary);
        let read = |k: usize| {
            let quiet = flag.map_or(solidcraft_cam_surface::Stop::NEVER, solidcraft_cam_surface::Stop::on);
            zs.get(k).and_then(|&z| self.outline(z, self.s.tolerance, at, quiet).ok()).and_then(|level| level.cells)
        };
        let mut ends = vec![0, zs.len().saturating_sub(1)];
        ends.dedup();
        let mut known: Vec<Option<Option<u64>>> = vec![None; zs.len()];
        while !ends.is_empty() {
            let got: Vec<std::sync::Mutex<Option<u64>>> = ends.iter().map(|_| std::sync::Mutex::new(None)).collect();
            spread(
                ends.len(),
                &|i| {
                    if let (Some(&k), Some(slot)) = (ends.get(i), got.get(i))
                        && let Ok(mut slot) = slot.lock()
                    {
                        *slot = read(k);
                    }
                    LevelDone(Ok(LevelOut::default()))
                },
                &mut || {},
            );
            for (&k, slot) in ends.iter().zip(got) {
                if let Some(known) = known.get_mut(k) {
                    *known = Some(slot.into_inner().unwrap_or(None));
                }
            }
            let read: Vec<(usize, Option<u64>)> = known.iter().enumerate().filter_map(|(k, c)| c.map(|c| (k, c))).collect();
            // A height whose cells are not known (a part read place by place) says nothing about
            // the others: each is then read at its own level, as before.
            ends = read
                .windows(2)
                .filter(|w| w[1].0 - w[0].0 > 1 && w[0].1.is_some() && w[1].1.is_some() && w[0].1 != w[1].1)
                .map(|w| w[0].0.midpoint(w[1].0))
                .collect();
        }
    }

    /// The level at `z`, its entry coming down from `from`, its rest band read up to `band_top`.
    /// `start`: where the tool is before it (`Some(None)`: nowhere yet), the link from there
    /// proved with the level; `None` when that is not known yet, and the link is proved later.
    fn level(
        &self,
        z: f64,
        from: f64,
        band_top: Option<f64>,
        start: Option<Option<[f64; 3]>>,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
        progress: &(dyn Fn(f64) + Sync),
        seed: Option<(&[Region2], f64)>,
    ) -> Result<LevelOut, Rough3dError> {
        let what = || format!("3D adaptive: {} at {z:.3} mm", if seed.is_some() { "step-up level" } else { "level" });
        let t = Sums::start();
        if t.is_some() {
            solidcraft_cam_surface::stage_times::begin(&what());
        }
        let out = match self.level_made(z, from, band_top, start, surface_stop, progress, seed) {
            // One level that can't be worked out is left and named; the others are still cut.
            Err(Rough3dError::Toolpath(why)) if why.at_one_spot() => {
                log::warn!("3D adaptive: the level at {z:.4} mm is left: {why}");
                Ok(self.level_left(z, seed.is_some(), &why))
            }
            made => made,
        };
        if let Some(t) = t {
            let moves = out.as_ref().map_or(0, |o| o.moves.len());
            solidcraft_cam_surface::stage_times::print(&format!("{}, {moves} moves", what()), t.elapsed().as_secs_f64());
        }
        out
    }

    /// The level at `z` left uncut, named where the boundary starts. A step-up level is only a finer
    /// pass, left as one no outline could clear.
    fn level_left(&self, z: f64, step_up: bool, why: &ToolpathError) -> LevelOut {
        let first = self.boundary.iter().flat_map(Region2::loops).flat_map(|l| &l.segs).next().map(Seg2::start);
        let at = first.map_or([0.0, 0.0, z], |p| [p.x, p.y, z]);
        if step_up {
            return LevelOut { done: true, missed: Some(at), ..LevelOut::default() };
        }
        let why = why.to_string().replace(['{', '}'], "");
        let said = FindingKind::note(format!("{LEVEL_NOT_WORKED_OUT}{why}"), &[z]);
        LevelOut { findings: [FindingKind::Unreached, said].map(|kind| Finding { at, kind }).into(), ..LevelOut::default() }
    }

    #[allow(clippy::too_many_arguments)]
    fn level_made(
        &self,
        z: f64,
        from: f64,
        band_top: Option<f64>,
        start: Option<Option<[f64; 3]>>,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
        progress: &(dyn Fn(f64) + Sync),
        seed: Option<(&[Region2], f64)>,
    ) -> Result<LevelOut, Rough3dError> {
        let Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, pieces, outside, sums, kept, .. } = *self;
        let mut t = Sums::start();
        let stop = match surface_stop.flag() {
            Some(f) => Stop::on(f),
            None => Stop::NEVER,
        };
        stop.check()?;
        #[cfg(test)]
        if LEVEL_REFUSED.get().is_some_and(|at| (at - z).abs() < 1e-6) {
            return Err(ToolpathError::Parameter { name: "direction of travel", value: 0.0 }.into());
        }
        let mut out = LevelOut::default();
        // Every move in a level's area stands at least half the tolerance off the part
        // ([`Job::outline`]), so the last check, which resolves to a quarter of the tolerance, can
        // prove it.
        // The level's outline is fitted with lines and arcs that may take in up to `slack` past it,
        // so it is worked out for the tool widened by that as well, but no lower: a point within
        // `slack` beside a proved one is still that far off the part. The kernel's fronts refuse
        // some outlines; a coarser fit, on an outline worked out for a tool widened by more, is
        // then tried. Between the two, ones a hair coarser where the kernel refused the first: what the
        // coarse one leaves on the walls, the shank rubs on at the levels under it.
        let slacks = [1.0, HAIR_COARSER[0], HAIR_COARSER[1], 2.0].map(|k| k * s.tolerance);
        let mut refused = false;
        // Cells no finer than the kernel takes, and fine enough that the area stands within about the
        // tolerance of the exact one.
        let cell = s.tolerance.max(waterline::MIN_SEGMENT);
        // Links above the whole part, with room for the tool grown by its stock below the tip.
        let above = part.bounds().map_or(f64::NEG_INFINITY, |b| b.max[2] + stack.below_tip() + s.tolerance);
        let retract = s.retract_height.max(above).max(s.top + s.tolerance);
        let clearance = s.clearance_height.max(retract);
        // Rest roughing: only where the cutter could touch the material left in this level's band.
        // The stock's wall skin, where it shortened the reach, and the area the whole radius reaches.
        let mut skinned: Option<(f64, Option<Vec<Region2>>)> = None;
        // The stock read closer, where that says what is left to cut.
        let mut closer: Option<Vec<Region2>> = None;
        let (rest, material) = match remaining {
            None => (None, None),
            Some(r) => match self.rest_at(r, z, band_top, &mut t, surface_stop)? {
                RestAt::Rest { rest, section, closer: near, skinned: sk } => {
                    skinned = sk;
                    closer = near;
                    (Some(rest), Some(section))
                }
                RestAt::Nothing { done, quiet } => {
                    out.nothing = !done;
                    out.done = done;
                    out.quiet = Some(quiet);
                    return Ok(out);
                }
            },
        };
        // Entered from outside, the engagement is measured against the stock's band too (a
        // superset of the material), so the first cuts in from the air are not taken as full
        // width.
        let material = match (material, outside) {
            (None, Some(o)) if o.stock.top().is_some() => section_of(o.stock, z, from.max(z), s.tolerance).ok(),
            (m, _) => m,
        };
        sums.lap(&mut t, "stock band (entered from outside)");
        // Over the stock's top (a top height set above it, a tilted block's low side) there is
        // only air: a level there is no pass, with rest milling off too.
        if rest.is_none() && material.as_ref().is_some_and(Vec::is_empty) {
            out.done = true;
            out.quiet = Some(Quiet::NoStock);
            return Ok(out);
        }
        let bounds = rest.as_deref().unwrap_or(boundary);
        // Room beside the area for the tool to come down outside the stock: the extent reaches
        // that far too, so the level's outline covers it.
        let (at_lo, at_hi) = self.looked_at(bounds);
        // No lower than the part comes at each place, or as far past it as asked.
        let ring = self.beside_part(z, surface_stop)?;
        let held = match ring.as_ref() {
            Some(ring) => Some(crate::remaining::meet(kernel, bounds, ring)?),
            None => None,
        };
        if held.as_ref().is_some_and(Vec::is_empty) {
            out.done = true;
            out.quiet = Some(Quiet::PastPart);
            return Ok(out);
        }
        let asked = bounds;
        let bounds = held.as_deref().unwrap_or(bounds);
        let cell = waterline::cell_for(at_lo, at_hi, cell);
        if cell > COARSE_CELL * s.tolerance {
            // The outline stands in from the exact one by up to a cell and its diagonal.
            let more = cell * (1.0 + std::f64::consts::SQRT_2);
            out.findings.push(Finding { at: [at_lo[0], at_lo[1], z], kind: FindingKind::note(COARSE_NOTE, &[more, 2.0 * more]) });
        }
        let entry = Entry {
            from,
            ramp_angle: s.ramp_angle,
            helix_diameter: s.helix_diameter,
            retract_height: retract,
            clearance_height: clearance,
            radial_stock: 0.0,
        };
        let mut left_at = None;
        let mut unsafe_at = None;
        // Where a piece was too tight to get into.
        let mut tight: Option<[f64; 2]> = None;
        // The first (the finest) outline's area there.
        let mut tight_area: Vec<Region2> = Vec::new();
        // The same for every outline tried: worked out once, when first wanted.
        let mut beside: Option<Option<Beside>> = None;
        let mut step_cover: Option<Option<Vec<Region2>>> = None;
        let mut kept_off: Option<KeptOff> = None;
        for (k, &slack) in slacks.iter().enumerate() {
            if (1..=HAIR_COARSER.len()).contains(&k) && !std::mem::take(&mut refused) {
                continue;
            }
            #[cfg(test)]
            if k < slacks.len() - 1 && ONLY_COARSE.get().is_some_and(|at| (at - z).abs() < 1e-6) {
                refused = true;
                continue;
            }
            let level = self.outline(z, slack, (at_lo, at_hi), surface_stop)?;
            sums.lap(&mut t, if k == 0 { "part outline at the level" } else { "part outline, coarser try" });
            if k == 0
                && let Some(&p) = level.unsettled.first()
            {
                out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
            }
            let Some(first) = level.loops.iter().find(|lp| !lp.is_empty()).map(|lp| lp[0]) else {
                // No room for the tool at this height: nothing to cut here.
                out.done = true;
                out.quiet = Some(Quiet::NoRoom);
                break;
            };
            left_at = Some(first);
            let here = regions_of(&level.loops, slack, STEPS * cell);
            if k == 0
                && let Some(ring) = ring.as_ref()
            {
                match self.stands_farther_out(&here, asked, ring, material.as_deref()) {
                    Ok(Some(p)) => out.findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(FARTHER_OUT_NOTE, &[z]) }),
                    Ok(None) => {}
                    Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                    // Not known: said, since it may stand.
                    Err(_) => out.findings.push(Finding { at: [first[0], first[1], z], kind: FindingKind::note(FARTHER_OUT_NOTE, &[z]) }),
                }
            }
            let Ok(area) = crate::remaining::meet(kernel, &here, bounds) else { continue };
            // What the levels above left: where the holder would meet it, and the lumps they could not reach.
            // Asked only where there is something to cut.
            if kept_off.is_none() && !area.is_empty() {
                sums.lap(&mut t, "area: outline meets boundary");
                let hold_off = match self.hold_off(z) {
                    Ok(Some(off)) => off,
                    Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                    Ok(None) | Err(_) => {
                        out.findings.push(Finding {
                            at: [at_lo[0], at_lo[1], z],
                            kind: FindingKind::LeftUncut { why: HOLDER_NOT_CHECKED.to_string(), lengths: vec![z] },
                        });
                        Vec::new()
                    }
                };
                // Refused, the level is left.
                let kept = self.lumps_off(z).and_then(|lumps| {
                    let (skins, rubs) = match self.skins_over(z, &area, surface_stop) {
                        Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
                        // Not worked out: cut to the wall, as without them.
                        got => got.unwrap_or((Vec::new(), true)),
                    };
                    if rubs {
                        out.findings.push(Finding { at: [first[0], first[1], z], kind: FindingKind::note(MAY_RUB_NOTE, &[z]) });
                    }
                    let all = self.joined(self.joined(hold_off.clone(), lumps.clone())?, skins.clone())?;
                    Ok(KeptOff { holder: hold_off, lumps, skins, all })
                });
                let kept = match kept {
                    Ok(kept) => kept,
                    Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                    Err(_) => {
                        let at = [at_lo[0], at_lo[1], z];
                        out.findings.push(Finding { at, kind: FindingKind::LeftUncut { why: LUMP_LEFT.to_string(), lengths: vec![z] } });
                        return Ok(out);
                    }
                };
                kept_off = Some(kept);
                sums.lap(&mut t, "holder against the stock standing");
            }
            let none = KeptOff::default();
            let KeptOff { holder: hold_off, lumps: lumps_off, skins, all: beside_off } = kept_off.as_ref().unwrap_or(&none);
            let area = if lumps_off.is_empty() || area.is_empty() {
                area
            } else {
                let Ok(kept) = crate::remaining::combine(kernel, &area, lumps_off, BoolOp::Cut) else { continue };
                kept
            };
            let area = if skins.is_empty() || area.is_empty() {
                area
            } else {
                let Ok(kept) = crate::remaining::combine(kernel, &area, skins, BoolOp::Cut) else { continue };
                // In a corner two skins keep the tool farther off than either is thick.
                let most = crate::remaining::combine(kernel, &area, &kept, BoolOp::Cut).map_or(0.0, |lost| farthest(&lost, &kept));
                if most > SKIN_SAID {
                    let wall = self.remaining.map_or(0.0, |r| self.wall_skin(r));
                    out.findings.push(Finding { at: [first[0], first[1], z], kind: FindingKind::note(WALL_SKIN_NOTE, &[most.max(wall)]) });
                }
                kept
            };
            let before = skinned.is_some().then(|| area.clone());
            let area = if hold_off.is_empty() || area.is_empty() {
                area
            } else {
                let Ok(kept) = crate::remaining::combine(kernel, &area, hold_off, BoolOp::Cut) else { continue };
                if area_of(&area) - area_of(&kept) > HELD_LEAST {
                    let held = match crate::remaining::meet(kernel, &area, hold_off).and_then(|lost| self.held(z, from, &lost, &kept)) {
                        Ok(held) => held,
                        Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                        // How much is left can't be worked out: said, with what clears all the stock.
                        Err(_) => {
                            let top = self.stock().and_then(Remaining::top).unwrap_or(from);
                            Some(HeldOff {
                                at: [first[0], first[1], z],
                                needs: top - z + HOLDER_CLEARANCE,
                                part: solidcraft_cam_surface::Part::Holder,
                            })
                        }
                    };
                    out.held_off.extend(held);
                }
                kept
            };
            // Said once (the levels' notes are joined) where the shortened reach left out a place
            // the whole radius would have had the tool cut: a place of the whole reach's area
            // farther than the skin from what is cleared here.
            if let Some((wall, whole)) = skinned.take() {
                // What the holder kept off is said in its own line.
                let area = before.as_ref().unwrap_or(&area);
                let left_out = match whole.map(|w| crate::remaining::meet(kernel, &here, &w)) {
                    Some(Ok(all)) if area.is_empty() => area_of(&all) > WALL_SKIN_NOTE_AREA,
                    Some(Ok(all)) => match crate::remaining::grown_quick(area, wall + WALL_SKIN_NOTE_EDGE)
                        .map(|near| crate::remaining::combine(kernel, &all, &near, BoolOp::Cut))
                    {
                        Some(Ok(left)) => area_of(&left) > WALL_SKIN_NOTE_AREA,
                        _ => area_of(&all) - area_of(area) > WALL_SKIN_NOTE_AREA,
                    },
                    _ => true,
                };
                if left_out {
                    out.findings.push(Finding { at: [first[0], first[1], z], kind: FindingKind::note(WALL_SKIN_NOTE, &[wall]) });
                }
            }
            sums.lap(&mut t, "area: outline meets boundary");
            if area.is_empty() {
                out.done = true;
                out.quiet = Some(Quiet::OutsideBoundary);
                break;
            }
            // A step-up level: it comes down into the level below's cleared area (`seed`) and cuts
            // only what is left between them, the material within reach of this level's area and
            // out of reach of the one below (it cleared everything within its own reach, from
            // its height up). Nothing left there: done, and its area is air down to here.
            // From outside: the air beside the stock (and any fixture), joined to the area where it
            // touches it. Anything the kernel refuses here leaves the helix entry, as before.
            let full = area.clone();
            let mut beside_fixture: Vec<Finding> = Vec::new();
            let mut fixtures_off = false;
            let mut standing = Vec::new();
            // A clamp may stand on a ledge between two levels: its own level keeps off it, and so does
            // the air it comes down in (Vera, 2026-12-24).
            let on_step = match (seed, outside.and_then(|o| o.fixtures).filter(|f| !f.names().is_empty())) {
                (Some((seed, _)), Some(f)) => {
                    let off = step_cover.get_or_insert_with(|| self.fixtures_at(f, z, retract).ok());
                    let less = |of: &[Region2], cover: &[Region2]| {
                        if cover.is_empty() { Ok(of.to_vec()) } else { crate::remaining::combine(kernel, of, cover, BoolOp::Cut) }
                    };
                    let clear = off.as_deref().and_then(|c| Some((less(&area, c).ok()?, less(seed, c).ok()?)));
                    stop.check()?;
                    let Some(clear) = clear else {
                        let reason = LEDGE_NOT_KEPT_OFF.to_string();
                        let kind = FindingKind::FixtureUnchecked { fixture: NO_WORKHOLDING.to_string(), reason };
                        out.findings.push(Finding { at: [first[0], first[1], z], kind });
                        out.done = true;
                        break;
                    };
                    Some(clear)
                }
                _ => None,
            };
            let (area, seed) = match (&on_step, seed) {
                (Some((area, clear)), Some((_, low))) => (area.clone(), Some((clear.as_slice(), low))),
                (_, seed) => (area, seed),
            };
            let (area, air, material_here) = match (seed, outside) {
                (Some((seed, low)), _) => match self.step_left(&area, seed, [low, z], material.as_deref(), surface_stop) {
                    Ok(Some(mut step)) => {
                        if let Some(o) = outside {
                            let beside =
                                beside.get_or_insert_with(|| self.beside(o, bounds, z, retract, self.beside_reach(), beside_off).ok().flatten());
                            // Refused, the tool goes down into it as before.
                            if let Some(b) = beside.as_ref() {
                                let joined = self.step_from_outside(o, b, &mut step, &here, z, material.as_deref(), stop, &mut out.findings);
                                if matches!(joined, Err(ToolpathError::Cancelled)) {
                                    return Err(ToolpathError::Cancelled.into());
                                }
                            }
                        }
                        standing = step.standing;
                        (step.zone, Some(step.air), Some(step.left))
                    }
                    // Nothing, or only slivers, to cut: done, but the seed stays the level below's
                    // (a sliver left here is still there for the next step-up level to see).
                    // One a finer outline found too tight to get into is still named: this outline
                    // only shrank it to a sliver.
                    Ok(None) => {
                        out.done = true;
                        out.missed = tight.map(|p| [p[0], p[1], z]);
                        break;
                    }
                    // A refused boolean: the coarser outline.
                    Err(_) => continue,
                },
                (None, Some(o)) => match beside
                    .get_or_insert_with(|| self.beside(o, bounds, z, retract, self.beside_reach(), beside_off).ok().flatten())
                    .as_ref()
                    .map(|b| {
                        let beside_it = self.air(o, b, &area, &here, z, stop, &mut out.findings)?;
                        let (got, lanes) = match self.lanes(o, b, beside_it.clone(), &area, retract, surface_stop) {
                            Err(e) if e != ToolpathError::Cancelled => (beside_it, Vec::new()),
                            got => got?,
                        };
                        let note = || FindingKind::note(LANE_NOTE, &[4.0 * self.cutter.radius]);
                        out.findings.extend(lanes.first().map(|l| Finding { at: [l.at.x, l.at.y, z], kind: note() }));
                        out.lanes = lanes;
                        Ok::<_, ToolpathError>(got)
                    }) {
                    Some(Ok(Some((joined, air)))) => {
                        fixtures_off = o.fixtures.is_some();
                        (joined, Some(air), material.clone())
                    }
                    // No air to come in from (or not worked out): the tool goes down in the stock,
                    // and keeps off the fixtures all the same.
                    got => {
                        let refused = !matches!(got, Some(Ok(None)));
                        let cover = beside.as_ref().and_then(Option::as_ref).map_or(&[][..], |b| b.fixture_cover.as_slice());
                        let clear = if cover.is_empty() { Ok(area.clone()) } else { crate::remaining::combine(kernel, &area, cover, BoolOp::Cut) };
                        if o.fixtures.is_some_and(|f| !f.names().is_empty()) && (clear.is_err() || (refused && cover.is_empty())) {
                            out.findings.push(Finding {
                                at: [first[0], first[1], z],
                                kind: FindingKind::FixtureUnchecked {
                                    fixture: NO_WORKHOLDING.to_string(),
                                    reason: FIXTURES_NOT_KEPT_OFF.to_string(),
                                },
                            });
                        }
                        fixtures_off = !cover.is_empty() && clear.is_ok();
                        (clear.unwrap_or(area), None, material.clone())
                    }
                },
                (None, None) => (area, None, material.clone()),
            };
            // What the passes may count as cleared: a step's own area clear of the fixtures (its zone
            // is only the band it cuts), a level's with the air it came in by.
            let clear_of_fixtures = match &on_step {
                Some((clear, _)) => Some(clear.clone()),
                None => fixtures_off.then(|| area.clone()),
            };
            // All of it under a fixture.
            if area.is_empty() {
                out.done = true;
                out.quiet = Some(Quiet::UnderFixture);
                if let Some(f) = outside.and_then(|o| o.fixtures) {
                    out.findings.extend(self.in_the_way(f, &full, z, retract, UNDER_FIXTURE_NOTE));
                }
                break;
            }
            // Some of it kept off a fixture: said where that leaves stock standing. What can't be
            // worked out says nothing, as nothing is cut there either way.
            if fixtures_off
                && let Some(f) = outside.and_then(|o| o.fixtures)
                && let Ok(lost) = crate::remaining::combine(kernel, &full, &area, BoolOp::Cut)
                && !lost.is_empty()
                && let Ok(Some(_)) = self.left_of(z, from, &lost, &area, s.tolerance)
            {
                beside_fixture = self.in_the_way(f, &lost, z, retract, BESIDE_FIXTURE_NOTE);
            }
            sums.lap(&mut t, if seed.is_some() { "step-up band" } else { "air beside the stock" });
            // A coarser outline tried after a failed one starts the clearing's share over, and so do
            // today's passes after the new ones give the level up; the share shown holds still until
            // it passes where the first got to (each level's largest share is the one kept).
            let clearing = |f: f64| progress(LEVEL_OUTLINE_SHARE + (1.0 - LEVEL_OUTLINE_SHARE) * f);
            progress(LEVEL_OUTLINE_SHARE);
            let steered =
                (s.steered && !feeds.both_ways).then(|| self.steered(&area, material_here.as_deref(), z, &entry, stop, &clearing, air.as_deref()));
            let by_todays = match &steered {
                Some(Err(ToolpathError::Cancelled)) => return Err(ToolpathError::Cancelled.into()),
                Some(Err(why)) => {
                    log::warn!("the new Adaptive passes made nothing at height {z:.4} mm: {why}");
                    Some(steered_note(why))
                }
                _ => None,
            };
            let todays = || {
                clear_level_kept(
                    kernel,
                    Area::ToolCentre(&area),
                    material_here.as_deref(),
                    cutter,
                    z,
                    s.ae,
                    feeds,
                    &entry,
                    s.style,
                    stop,
                    &clearing,
                    pieces,
                    air.as_deref(),
                    kept,
                )
            };
            let made = match steered {
                Some(Ok(new)) if s.ae >= STEERED_OR_LAPS * cutter.radius && s.ae <= crate::adaptive::most_load(s.style) * cutter.radius => {
                    match todays() {
                        Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                        Ok(laps) if laps.uncut.len() <= new.uncut.len() && quicker(&laps.moves, &new.moves, feeds) => Ok(laps),
                        _ => Ok(new),
                    }
                }
                // Down through the stock where the piece has a way in from outside, too tight for them.
                Some(Ok(new)) if air.as_deref().is_some_and(|a| ramps_beside_air(&new.moves, &area, a, [z, entry.from])) => match todays() {
                    Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                    Ok(laps)
                        if laps.uncut.len() <= new.uncut.len()
                            && !ramps_beside_air(&laps.moves, &area, air.as_deref().unwrap_or_default(), [z, entry.from]) =>
                    {
                        Ok(laps)
                    }
                    _ => Ok(new),
                },
                Some(Ok(new)) => Ok(new),
                _ => todays(),
            };
            match made {
                Ok(Cleared { moves, findings, mut uncut, unreached }) => {
                    out.findings.append(&mut beside_fixture);
                    if let Some(note) = by_todays {
                        out.findings.push(Finding { at: [first[0], first[1], z], kind: FindingKind::note(note, &[z]) });
                    }
                    uncut.append(&mut standing);
                    let moves = self.off_the_feet(moves, z, &here, &area, material_here.as_deref());
                    let joined = match crate::joined::joined(self.kernel, moves.clone(), &area, crate::joined::straying(s.tolerance, s.ae), stop) {
                        Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                        // Refused, the short cuts stay as they are.
                        got => got.unwrap_or_else(|_| moves.clone()),
                    };
                    sums.lap(&mut t, "clearing (2D adaptive)");
                    // Every move of the level is proved before it is kept (George: avoided faces
                    // are never touched), as it was before its short cuts were joined where the
                    // joined ones aren't. A level that fails is tried again with the coarser
                    // outline, then left and named, so the rest of the toolpath is still made.
                    let proved =
                        crate::joined::proved(joined, moves, z, |m| verify(part, stack, None, m, start.flatten(), s.tolerance, surface_stop));
                    sums.lap(&mut t, "proving the level's moves");
                    let moves = match proved {
                        Ok(moves) => moves,
                        Err(SurfaceError::Unsafe { x, y, z: uz, .. }) => {
                            unsafe_at = Some([x, y, uz]);
                            sums.lap(&mut t, "level not proved: coarser outline tried");
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    };
                    out.moves = if self.foot_over(z) { slowed_by_walls(moves, &here, z, cutter.corner, feeds) } else { moves };
                    for f in findings {
                        // A piece of the level with no way in, judged by the stock it leaves too.
                        let piece = match f.kind {
                            FindingKind::NoEntry { .. } => {
                                piece_at(&area, solidcraft_math::Vec2::new(f.at[0], f.at[1])).and_then(|k| area.get(k..=k))
                            }
                            _ => None,
                        };
                        match piece.map(|p| self.stands_past(p, material_here.as_deref(), closer.as_deref())).transpose()? {
                            Some(Stands::Sliver) => {}
                            Some(Stands::Past(most, p)) => {
                                out.findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(SLIVER_LEFT_NOTE, &[most, z]) });
                            }
                            Some(Stands::Whole) | None => out.findings.push(f),
                        }
                    }
                    out.cut = true;
                    out.coarse = k + 1 == slacks.len();
                    out.done = true;
                    // Where stock is left standing here (a pocket too small to get into), the
                    // step-up levels above may not come down as into cut floor: a 3/8 cutter went
                    // straight down .107 into the solid block over one (George's part 9,
                    // 2026-12-24). Refused, none of the level counts as cut.
                    let cleared = if uncut.is_empty() { Some(full) } else { crate::remaining::combine(kernel, &full, &uncut, BoolOp::Cut).ok() };
                    out.went = match (cleared, &clear_of_fixtures) {
                        (Some(cleared), Some(clear)) => crate::remaining::meet(kernel, &cleared, clear).ok(),
                        (cleared, _) => cleared,
                    };
                    out.uncut = uncut;
                    out.unreached = unreached;
                    break;
                }
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(e @ ToolpathError::Parameter { .. }) if !e.at_one_spot() => return Err(e.into()),
                // Too tight to get into: named there, not where the level's outline happens to start.
                Err(ToolpathError::NoEntry { x, y, .. }) => {
                    tight = Some([x, y]);
                    if tight_area.is_empty() {
                        tight_area.clone_from(&area);
                    }
                    sums.lap(&mut t, "no room for the entry: coarser outline tried");
                }
                // A kernel refusal or a piece too small: try a coarser outline.
                Err(_) => {
                    refused = seed.is_none();
                    sums.lap(&mut t, "clearing refused: coarser outline tried");
                }
            }
        }
        // A level no outline could clear is left and named; the levels below still come down
        // from the last one cleared. A step-up level is only a finer pass over steps the levels
        // already left within a stepdown: one that can't be made is left quietly, and the next
        // one up starts from the same cleared area.
        if !out.done && seed.is_some() {
            out.done = true;
            out.missed = unsafe_at.or(tight.or(left_at).map(|p| [p[0], p[1], z]));
        } else if !out.done {
            if let Some(p) = unsafe_at {
                out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
            } else if let Some(p) = tight.or(left_at) {
                match self.stands_past(&tight_area, material.as_deref(), closer.as_deref())? {
                    Stands::Sliver => out.quiet = Some(Quiet::NoMaterial),
                    Stands::Past(most, p) => out.findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::note(SLIVER_LEFT_NOTE, &[most, z]) }),
                    Stands::Whole => out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached }),
                }
            }
        }
        Ok(out)
    }

    /// The level `z` cut by [`crate::steer`] (the trial switch). Where it can't, today's passes cut it.
    #[allow(clippy::too_many_arguments)]
    fn steered(
        &self,
        area: &[Region2],
        material: Option<&[Region2]>,
        z: f64,
        entry: &Entry,
        stop: Stop,
        progress: &(dyn Fn(f64) + Sync),
        air: Option<&[Region2]>,
    ) -> Result<Cleared, ToolpathError> {
        let down = [entry.ramp_angle, entry.helix_diameter];
        let got = self.kept.steered.get(
            |((a, m, b), d)| a == area && m.as_deref() == material && b.as_deref() == air && *d == down,
            || ((area.to_vec(), material.map(<[Region2]>::to_vec), air.map(<[Region2]>::to_vec)), down),
            || {
                // Not known, stock stands wherever the tool reaches.
                let everywhere = match material {
                    Some(_) => Vec::new(),
                    None => crate::adaptive::grow(self.kernel, area, self.cutter.radius, stop)?,
                };
                let material = material.unwrap_or(&everywhere);
                crate::steer::laid(self.kernel, area, material, self.cutter, self.s.ae, self.feeds, entry, stop, air.unwrap_or(&[]), progress)
            },
        );
        got.map(|laid| laid.at(z, self.feeds, entry).0)
    }

    /// The rest roughing's area at the level `z`, its band read up to `band_top`: where the
    /// cutter could touch the material left, or why there is nothing to cut.
    fn rest_at(
        &self,
        r: &dyn Remaining,
        z: f64,
        band_top: Option<f64>,
        t: &mut Option<std::time::Instant>,
        stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<RestAt, Rough3dError> {
        let alone = self.rest_alone(r, z, band_top, t)?;
        let Some(taken) = self.ways.zs.iter().position(|&at| at == z).and_then(|i| self.skin_taken(r, i, stop)) else { return Ok(alone) };
        Ok(match (alone, &taken.section) {
            (RestAt::Rest { section, closer, skinned, .. }, _) => RestAt::Rest { rest: taken.rest.clone(), section, closer, skinned },
            (RestAt::Nothing { .. }, Some(section)) => {
                RestAt::Rest { rest: taken.rest.clone(), section: section.clone(), closer: None, skinned: None }
            }
            (nothing, None) => nothing,
        })
    }

    /// [`Job::rest_at`] by the stock alone.
    fn rest_alone(&self, r: &dyn Remaining, z: f64, band_top: Option<f64>, t: &mut Option<std::time::Instant>) -> Result<RestAt, Rough3dError> {
        // Worked out once for a height and band, whichever thread asks first (the guess about
        // the levels below asks it before the level does).
        let key = (z.to_bits(), band_top.map(f64::to_bits));
        if let Some(kept) = self.rests.0.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return Ok(kept);
        }
        let got = self.rest_at_new(r, z, band_top, t)?;
        if let Ok(mut m) = self.rests.0.lock() {
            m.insert(key, got.clone());
        }
        Ok(got)
    }

    fn rest_at_new(&self, r: &dyn Remaining, z: f64, band_top: Option<f64>, t: &mut Option<std::time::Instant>) -> Result<RestAt, Rough3dError> {
        let (kernel, boundary, s, cutter, sums) = (self.kernel, self.boundary, self.s, self.cutter, self.sums);
        let Some(top) = r.top() else {
            return Ok(RestAt::Nothing { done: false, quiet: Quiet::NoMaterial });
        };
        if z > top + s.tolerance {
            return Ok(RestAt::Nothing { done: true, quiet: Quiet::NoMaterial });
        }
        let high = band_top.unwrap_or(s.top.max(top)).max(z);
        // A floor cut at this height before shows as a skin up to `floor_skin` above it,
        // so the band is read from there. The skin only decides which band is read: the
        // area, the engagement, every rapid and every stay-down still come from that
        // section alone, so it can only make the level cut less. It never leaves more
        // than MAX_SKIN or a quarter of the stepdown as a floor layer (a coarser stock
        // grid gets no skin and clears its floors again in the air, which is safe).
        let skin = r.floor_skin();
        if !(skin.is_finite() && skin >= 0.0) {
            return Err(ToolpathError::Parameter { name: "stock floor skin", value: skin }.into());
        }
        let skin = skin_allowed(skin).min(0.25 * s.stepdown);
        let section = section_of(r, (z + skin).min(high), high, s.tolerance)?;
        sums.lap(t, "rest: stock section");
        // A wall an earlier tool cut shows a skin beside it too, joined to the part's own
        // body in the section. So the cutter counts as reaching material only where it
        // overlaps the section by more than that skin: the area to clear is the section
        // grown by the radius less the skin. Only what is cleared is chosen this way; the
        // engagement, the air beside the stock, every link and every entry still read
        // the whole section and stock. It can only make the level cut less, and leaves at
        // most the skin on a wall. A cutter hardly wider than the skin keeps its radius.
        let cut = r.closer();
        let closer = match cut {
            Some(c) => {
                let skin = skin_allowed(c.floor_skin().max(0.0)).min(0.25 * s.stepdown);
                let near = section_of(c, (z + skin).min(high), high, s.tolerance)?;
                sums.lap(t, "rest: stock section, read closer");
                Some(near)
            }
            None => None,
        };
        let shown = closer.as_deref().unwrap_or(&section);
        let read_by = cut.unwrap_or(r);
        let (wall, spread) = (read_by.wall_skin(), read_by.section_spread(s.tolerance));
        for (name, value) in [("stock wall skin", wall), ("stock section spread", spread)] {
            if !(value.is_finite() && value >= 0.0) {
                return Err(ToolpathError::Parameter { name, value }.into());
            }
        }
        let wall = wall_skin_allowed(wall, spread);
        let reach = if wall > 0.0 && cutter.radius > wall + MIN_OVER_WALL_SKIN { cutter.radius - wall } else { cutter.radius };
        let rest = smoothed(to_clear(kernel, boundary, shown, reach)?, s.tolerance);
        // A small piece whose material is all thinner than that skin is the stock's skin
        // alone, not material to cut (Sam, 2026-12-10: a 26 mm2 sliver on his plate's top
        // level ran the air step in full and ended "no room for an entry helix", an
        // Unreached on a level with nothing real to cut). Left out quietly, as the skin
        // on a wall is.
        let rest = thick_enough(kernel, rest, shown, cutter.radius, wall);
        // What the whole radius would have reached, for the note below.
        let mut skinned = None;
        if reach < cutter.radius {
            skinned =
                Some((wall, crate::remaining::grown_quick(shown, cutter.radius).and_then(|g| crate::remaining::meet(kernel, boundary, &g).ok())));
        }
        sums.lap(t, "rest: area to clear");
        if rest.is_empty() {
            return Ok(RestAt::Nothing { done: true, quiet: Quiet::NoMaterial });
        }
        Ok(RestAt::Rest { rest, section, closer, skinned })
    }

    /// Whether the part slopes under `piece`, a band between what the tool's center cleared at the
    /// lower of `heights` (`seed`) and what it may take at the upper one: along most of it the
    /// tool, moved in toward the part, comes to rest at a height between the two. Beside an upright
    /// wall it goes from under the lower one to over the upper one at once. The outlines stand off the
    /// part by a few tolerances, so it is looked for that much past the band.
    fn on_a_slope(&self, piece: &Region2, seed: &[Region2], [low, high]: [f64; 2], stop: solidcraft_cam_surface::Stop<'_>) -> bool {
        let tolerance = self.s.tolerance;
        let edges = || seed.iter().flat_map(Region2::loops).flat_map(|lp| lp.segs.iter());
        let margin = STEP_BETWEEN * (high - low);
        let (mut on, mut all) = (0.0, 0.0);
        for s in piece.loops().flat_map(|lp| lp.segs.iter()) {
            let n = (s.length() / self.cutter.radius).ceil().clamp(1.0, 1e4) as usize;
            for k in 0..n {
                let p = s.point_at((k as f64 + 0.5) / n as f64);
                let Some(q) = edges().map(|e| e.point_at(e.closest_param(p))).min_by(|a, b| a.distance(p).total_cmp(&b.distance(p))) else {
                    continue;
                };
                // The band's other edge, and its ends.
                if q.distance(p) < 0.5 * tolerance {
                    continue;
                }
                let long = s.length() / n as f64;
                all += long;
                let across = (p - q) * (1.0 + STEP_PAST * tolerance / q.distance(p));
                let (mut near, mut far) = (0.0, 1.0);
                for _ in 0..STEP_HALVES {
                    let t = 0.5 * (near + far);
                    let at = q + across * t;
                    let Some(rests) = self.part.drop(self.stack, at.x, at.y, 0.25 * tolerance, stop).ok().and_then(|d| d.z) else { break };
                    if rests > low + margin && rests < high - margin {
                        on += long;
                        break;
                    }
                    if rests < high - margin { near = t } else { far = t }
                }
            }
        }
        all > 0.0 && on >= 0.5 * all
    }

    /// What a step-up level at the height of `area` (its tool-centre area) has to cut, the level
    /// below having cleared `seed` (a tool-centre area too): the band of `area` outside the seed,
    /// where the tool reaches what the level below could not. Pieces of the band thinner than
    /// [`STEP_SLIVER`] tolerances on each side (on the average, twice their area over their
    /// edge's length) are left: they are only the two levels' fitted outlines differing on a
    /// wall, unless the part slopes there ([`Job::on_a_slope`]). Gives the area to clear (the band's pieces
    /// kept, with the seed within a tool's width of them), the air
    /// in it the tool comes down into, and the material (the band grown by the tool's radius, a
    /// superset of what is left there, inside `material` when given), and the pieces left that are
    /// not beside what is cut (an opening a hair wider than the tool, that the level below could not
    /// get into either): stock stands there; `None` when nothing is left. Few booleans, none on grown outlines, which the kernel refuses most.
    #[allow(clippy::type_complexity)]
    fn step_left(
        &self,
        area: &[Region2],
        seed: &[Region2],
        heights: [f64; 2],
        material: Option<&[Region2]>,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<Option<StepLeft>, ToolpathError> {
        let kernel = self.kernel;
        let r = self.cutter.radius;
        let w = STEP_SLIVER * self.s.tolerance;
        let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| -> Result<Vec<Region2>, ToolpathError> {
            if a.is_empty() {
                return Ok(if matches!(op, BoolOp::Union) { b.to_vec() } else { Vec::new() });
            }
            if b.is_empty() {
                return Ok(if matches!(op, BoolOp::Intersect) { Vec::new() } else { a.to_vec() });
            }
            crate::remaining::combine(kernel, a, b, op)
        };
        let band = boolean(area, seed, BoolOp::Cut)?;
        let (kept, thin): (Vec<Region2>, Vec<Region2>) = band.into_iter().partition(|piece| {
            let size: f64 = piece.loops().map(solidcraft_math::Loop2Geom::signed_area).sum::<f64>().max(0.0);
            let edge: f64 = piece.loops().map(|lp| crate::geom2::length(&lp.segs)).sum();
            let width = if edge > 0.0 { 2.0 * size / edge } else { 0.0 };
            width >= 2.0 * w || (width >= STEP_SLOPE * self.s.tolerance && self.on_a_slope(piece, seed, heights, surface_stop))
        });
        if kept.is_empty() {
            return Ok(None);
        }
        // Called cut, the level above came straight down over one into the solid block (George's
        // part 9, 2026-12-24).
        let standing: Vec<Region2> = thin.into_iter().filter(|piece| !beside_all(piece, [seed, &kept], STEP_BESIDE * w, r)).collect();
        let mut left = match crate::grow::grow_exactly(&kept, r) {
            Some(g) => g,
            None => offset_regions(kernel, &kept, r)?,
        };
        if let Some(m) = material {
            // Refused, the band grown alone: a superset all the same.
            if let Ok(l) = boolean(&left, m, BoolOp::Intersect) {
                left = l;
            }
            if left.is_empty() {
                return Ok(None);
            }
        }
        // The air the tool comes down into: the seed within a tool's width of the band, so the
        // tool comes down beside what it cuts, not wherever the seed is deepest.
        let mut air = boolean(seed, area, BoolOp::Intersect)?;
        let near = match crate::grow::grow_exactly(&kept, 2.0 * r) {
            Some(n) => Some(n),
            None => offset_regions(kernel, &kept, 2.0 * r).ok(),
        };
        if let Some(near) = near
            && let Ok(a) = boolean(&air, &near, BoolOp::Intersect)
        {
            air = a;
        }
        let zone = boolean(&kept, &air, BoolOp::Union)?;
        let air = if air.is_empty() { air } else { boolean(&air, &zone, BoolOp::Intersect)? };
        Ok(Some(StepLeft { zone, air, left, standing }))
    }

    /// Gives the pieces of `step` that the level below cleared nothing beside the way in from outside
    /// that any level has ([`Job::air`]), where they are open to it: a shallow shelf at the stock's side
    /// with nothing to cut under it.
    #[allow(clippy::too_many_arguments)]
    fn step_from_outside(
        &self,
        o: Outside<'_>,
        beside: &Beside,
        step: &mut StepLeft,
        here: &[Region2],
        z: f64,
        material: Option<&[Region2]>,
        stop: Stop<'_>,
        findings: &mut Vec<Finding>,
    ) -> Result<(), ToolpathError> {
        let entered = |p: &Region2| step.air.iter().any(|a| piece_with(std::slice::from_ref(p), a).is_some());
        let (open, closed): (Vec<Region2>, Vec<Region2>) = step.zone.iter().cloned().partition(entered);
        if closed.is_empty() {
            return Ok(());
        }
        let Some((joined, more)) = self.air(o, beside, &closed, here, z, stop, findings)? else { return Ok(()) };
        let with = |a: &[Region2], b: &[Region2]| match (a.is_empty(), b.is_empty()) {
            (true, _) => Ok(b.to_vec()),
            (_, true) => Ok(a.to_vec()),
            _ => crate::remaining::combine(self.kernel, a, b, BoolOp::Union),
        };
        // On the way in the tool meets the stock's edge past the step's own reach too.
        let reach = crate::remaining::grown(self.kernel, &joined, self.cutter.radius)?;
        let met = match material {
            Some(m) => crate::remaining::meet(self.kernel, m, &reach)?,
            None => reach,
        };
        let (zone, air, left) = (with(&open, &joined)?, with(&step.air, &more)?, with(&step.left, &met)?);
        (step.zone, step.air, step.left) = (zone, air, left);
        Ok(())
    }

    /// `o`, the level at `z` coming down from the level at `from`, or, where a way in lies over stock
    /// that level left standing, the level made again coming down from the last one that cut there
    /// ([`cleared_down_to`]): it would else start its ramp down in the stock. `band_top` and
    /// `start` as for [`Job::level`].
    #[allow(clippy::too_many_arguments)]
    fn down_from_floor(
        &self,
        o: LevelOut,
        z: f64,
        from: f64,
        band_top: Option<f64>,
        start: Option<[f64; 3]>,
        floors: &[Floor],
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<LevelOut, Rough3dError> {
        let (mut o, mut from) = (o, from);
        while o.cut {
            let clear = cleared_down_to(&o.moves, z, from, floors, self.s.top, self.cutter.radius);
            if clear <= from {
                break;
            }
            from = clear;
            o = self.level(z, from, band_top, Some(start), surface_stop, &|_| {}, None)?;
        }
        Ok(o)
    }

    /// The most stock the levels leave on the floor of a piece of one that the level under it has no room
    /// in at all, and where: from that level's height, or the flat's between the two, down to where the
    /// tool would come to rest.
    fn left_on_pocket_floors(
        &self,
        zs: &[f64],
        areas: &[(f64, Vec<Region2>)],
        (no_room, open): (&[f64], &[f64]),
        flats: &[f64],
        stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<Option<([f64; 3], f64)>, Rough3dError> {
        let area_at = |z: f64| areas.iter().find(|(a, _)| *a == z).map(|(_, r)| r.as_slice());
        let mut worst: Option<([f64; 3], f64)> = None;
        for w in zs.windows(2) {
            let &[high, low] = w else { continue };
            let under = match area_at(low) {
                Some(a) => a,
                None if no_room.contains(&low) => &[],
                None => continue,
            };
            let from = flats.iter().copied().filter(|f| *f > low && *f < high).fold(high, f64::min);
            // What stands just under it, read once it is asked for: an earlier tool may have been deeper
            // there, and its floor shows up to the skin over where it is.
            let standing =
                |r: &dyn Remaining| section_of(r, (from - POCKET_FLOOR_LEAST + skin_allowed(r.floor_skin())).min(from), from, self.s.tolerance);
            let mut stands: Option<Vec<Region2>> = None;
            let room;
            let above = match (area_at(high), self.remaining) {
                (Some(a), _) => a,
                // An earlier tool left nothing over this level: the pieces are where this one has room.
                (None, Some(r)) if open.contains(&high) => {
                    let left = standing(r)?;
                    if left.is_empty() {
                        continue;
                    }
                    stands = Some(left);
                    let level = self.outline(high, self.s.tolerance, self.looked_at(self.boundary), stop)?;
                    let here = regions_of(&level.loops, self.s.tolerance, STEPS * self.s.tolerance.max(waterline::MIN_SEGMENT));
                    // Refused, the whole room is looked over, and the places in it held to the boundary.
                    room = crate::remaining::meet(self.kernel, &here, self.boundary).unwrap_or(here);
                    &room
                }
                _ => continue,
            };
            for piece in above {
                // Refused, the piece is told by its places below.
                let over = if under.is_empty() { Ok(Vec::new()) } else { crate::remaining::meet(self.kernel, std::slice::from_ref(piece), under) };
                if over.as_ref().is_ok_and(|m| !m.is_empty()) {
                    continue;
                }
                let (lo, hi) = extent_of(std::slice::from_ref(piece)).ok_or(ToolpathError::NoGeometry)?;
                let apart = (0.5 * self.cutter.radius).max((hi[0] - lo[0]).max(hi[1] - lo[1]) / 16.0);
                let count = |a: f64, b: f64| ((b - a) / apart).ceil().clamp(1.0, 64.0) as usize;
                let (nx, ny) = (count(lo[0], hi[0]), count(lo[1], hi[1]));
                let place = |k: usize| {
                    let on = |a: f64, b: f64, i: usize, n: usize| a + (b - a) * (i as f64 + 0.5) / n as f64;
                    solidcraft_math::Vec2::new(on(lo[0], hi[0], k % nx, nx), on(lo[1], hi[1], k / nx, ny))
                };
                let within = |g: &Region2, p: solidcraft_math::Vec2| g.outer.contains(p) && !g.holes.iter().any(|h| h.contains(p));
                if over.is_err() && (0..nx * ny).map(place).any(|p| within(piece, p) && under.iter().any(|g| within(g, p))) {
                    continue;
                }
                for k in 0..nx * ny {
                    let p = place(k);
                    let inside = |g: &Region2| within(g, p);
                    if !inside(piece) || !self.boundary.iter().any(inside) {
                        continue;
                    }
                    let Some(rests) = self.part.drop(self.stack, p.x, p.y, 0.25 * self.s.tolerance, stop)?.z else { continue };
                    let left = from - rests.max(low);
                    if left <= POCKET_FLOOR_LEAST || worst.is_some_and(|w| left <= w.1) {
                        continue;
                    }
                    if let (Some(r), None) = (self.remaining, &stands) {
                        stands = Some(standing(r)?);
                    }
                    if stands.as_ref().is_none_or(|s| s.iter().any(inside)) {
                        worst = Some(([p.x, p.y, from], left));
                    }
                }
            }
        }
        Ok(worst)
    }

    /// The step-up levels in `space`, from the bottom up, each coming down into the area the one
    /// below it cleared. Where the level at the bottom cleared nothing, the lowest one the tool has
    /// room at is cut as a level is, and the ones above it go on from there: a pocket's sloping floor
    /// stood up to a stepdown high under the last level with room. `start` as for [`Job::level`].
    fn gap(
        &self,
        space: &Space<'_>,
        start: Option<Option<[f64; 3]>>,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
        progress: &(dyn Fn(f64) + Sync),
    ) -> Result<LevelOut, Rough3dError> {
        let high = space.high;
        let n = space.heights.len().max(1) as f64;
        let mut seed = space.seed.map(|a| (a.to_vec(), space.low));
        let mut at = start;
        let mut out = LevelOut { done: true, ..LevelOut::default() };
        // Where the stock left stands over the level above, wide by the tool, and the height it was read
        // from. The skin a cut wall shows is no stock (as in [`Job::rest_at`]).
        let left: Option<Floor> = match (space.open, self.remaining) {
            (Some(a), Some(r)) => {
                let read = a + skin_allowed(r.floor_skin()) + self.s.tolerance;
                let skin = wall_skin_allowed(r.wall_skin(), r.section_spread(self.s.tolerance)) + self.s.tolerance;
                if read < high && skin < self.cutter.radius {
                    let stands = section_of(r, read, high, self.s.tolerance)?;
                    crate::remaining::grown(self.kernel, &stands, self.cutter.radius - skin).ok().map(|g| (read, g))
                } else {
                    None
                }
            }
            _ => None,
        };
        for (j, &(z, flat)) in space.heights.iter().enumerate() {
            let made = |from: f64| {
                let seed = seed.as_ref().map(|(a, low)| (a.as_slice(), *low));
                self.level(z, from, Some(high), at, surface_stop, &|f| progress((j as f64 + f) / n), seed)
            };
            let mut o = match &left {
                Some(floor) => {
                    let o = made(floor.0)?;
                    let clear = cleared_down_to(&o.moves, z, floor.0, std::slice::from_ref(floor), high, self.cutter.radius);
                    if clear > floor.0 { made(high)? } else { o }
                }
                None => made(high)?,
            };
            if seed.is_none() {
                o = self.down_from_floor(o, z, high, Some(high), at.flatten(), space.floors, surface_stop)?;
            }
            if o.cut {
                at = Some(o.moves.last().map(|m| m.to));
            }
            if o.done
                && let Some(a) = o.went
            {
                seed = Some((a, z));
            }
            out.moves.extend(o.moves);
            out.findings.extend(o.findings);
            out.held_off.extend(o.held_off);
            if o.done {
                out.steps.push(z);
            }
            // A fine step that can't be made leaves less than a stepdown; a flat is named.
            if flat && let Some(p) = o.missed {
                out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
            }
            out.cut |= o.cut;
        }
        Ok(out)
    }

    /// After the levels, the step-up levels in each space between two cleared levels (the
    /// stock's top above the first), the deepest space first, joined to `out` (see
    /// [`Rough3d::fine_stepdown`]). Worked out at once where `spread` runs jobs on several
    /// threads, a space to a job, the link into each proved from where the tool really is.
    #[allow(clippy::too_many_arguments)]
    fn step_up(
        &self,
        zs: &[f64],
        areas: &[(f64, Vec<Region2>)],
        (floors, no_room, open): (&[Floor], &[f64], &[f64]),
        fine: f64,
        flats: &[f64],
        out: &mut Roughed,
        (held_off, steps): (&mut Vec<HeldOff>, &mut Vec<f64>),
        surface_stop: solidcraft_cam_surface::Stop<'_>,
        spread: Option<Spread<'_>>,
    ) -> Result<(), Rough3dError> {
        let area_at = |z: f64| areas.iter().find(|(a, _)| *a == z).map(|(_, r)| r.as_slice());
        let mut gaps: Vec<Space<'_>> = Vec::new();
        for (k, &z) in zs.iter().enumerate().rev() {
            let seed = area_at(z);
            // The space above: up to the level above, or the stock's top above the first.
            let above = k.checked_sub(1).and_then(|j| zs.get(j)).copied();
            let mut heights: Vec<(f64, bool)> = flats.iter().filter(|&&f| f > z && f < above.unwrap_or(self.s.top)).map(|&f| (f, true)).collect();
            // The fine steps where the level above was cleared, or had nothing left to cut (the tool comes
            // down to it in air); over one with no room for the tool too, where the lowest with room is cut
            // as a level is.
            if (seed.is_some() || no_room.contains(&z)) && above.is_none_or(|a| area_at(a).is_some() || open.contains(&a)) {
                heights.extend(
                    step_heights(z, above.unwrap_or(self.s.top), fine)
                        .into_iter()
                        .filter(|h| !flats.iter().any(|f| (f - h).abs() <= self.s.tolerance))
                        .map(|h| (h, false)),
                );
                for &h in &self.s.foot {
                    if h > z && h < above.unwrap_or(self.s.top) && !heights.iter().any(|(f, _)| (f - h).abs() <= self.s.tolerance) {
                        heights.push((h, false));
                    }
                }
            }
            if heights.is_empty() {
                continue;
            }
            heights.sort_by(|a, b| a.0.total_cmp(&b.0));
            // The tool comes down from the nearest cleared level above.
            let high = zs.iter().take(k).rev().copied().find(|&a| area_at(a).is_some()).unwrap_or(self.s.top);
            gaps.push(Space { high, open: above.filter(|a| open.contains(a)), low: z, seed, heights, floors });
        }
        if gaps.is_empty() {
            return Ok(());
        }
        let stop = match surface_stop.flag() {
            Some(f) => Stop::on(f),
            None => Stop::NEVER,
        };
        let flag = surface_stop.flag();
        let n = gaps.len() as f64;
        let mut shown: f64 = 0.5;
        let mut keep = |o: LevelOut, out: &mut Roughed| {
            held_off.extend(o.held_off);
            steps.extend(o.steps);
            out.moves.extend(o.moves);
            out.findings.extend(o.findings);
        };
        let Some(spread) = spread else {
            for (i, space) in gaps.iter().enumerate() {
                stop.check()?;
                surface_stop.report(0.5 + 0.5 * i as f64 / n);
                let start = out.moves.last().map(|m| m.to);
                let o = self.gap(space, Some(start), surface_stop, &|_| {})?;
                keep(o, out);
            }
            return Ok(());
        };
        let got: Vec<AtomicU64> = gaps.iter().map(|_| AtomicU64::new(0)).collect();
        let mut wait = || {
            let done: f64 = got.iter().map(|g| f64::from_bits(g.load(Ordering::Relaxed))).sum();
            shown = shown.max(0.5 + 0.5 * done / n);
            surface_stop.report(shown);
        };
        let made = spread(
            gaps.len(),
            &|i| {
                let quiet = match flag {
                    Some(f) => solidcraft_cam_surface::Stop::on(f),
                    None => solidcraft_cam_surface::Stop::NEVER,
                };
                let reached = |f: f64| {
                    if let Some(g) = got.get(i)
                        && f.is_finite()
                    {
                        g.fetch_max(f.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                    }
                };
                let Some(space) = gaps.get(i) else {
                    return LevelDone(Ok(LevelOut {
                        moves: Vec::new(),
                        findings: Vec::new(),
                        cut: false,
                        done: true,
                        nothing: false,
                        uncut: Vec::new(),
                        unreached: Vec::new(),
                        coarse: false,
                        quiet: None,
                        missed: None,
                        lanes: Vec::new(),
                        held_off: Vec::new(),
                        steps: Vec::new(),
                        went: None,
                    }));
                };
                let o = self.gap(space, None, quiet, &reached);
                reached(1.0);
                LevelDone(o)
            },
            &mut wait,
        );
        for (i, got) in made.into_iter().enumerate() {
            stop.check()?;
            let Some(space) = gaps.get(i) else { break };
            let start = out.moves.last().map(|m| m.to);
            let mut o = match got {
                Some(LevelDone(o)) => o?,
                None => self.gap(space, Some(start), surface_stop, &|_| {})?,
            };
            let first = o.moves.iter().position(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Section { .. }));
            if let (true, Some(at), Some(first)) = (o.cut, start, first) {
                match verify(self.part, self.stack, None, &o.moves[..=first], Some(at), self.s.tolerance, surface_stop) {
                    Ok(()) => {}
                    Err(SurfaceError::Unsafe { .. }) => o = self.gap(space, Some(start), surface_stop, &|_| {})?,
                    Err(e) => return Err(e.into()),
                }
            }
            keep(o, out);
        }
        Ok(())
    }

    /// The air at level `z` a tool may come straight down into from `retract`, and the area it
    /// joins: `area` united with the air within `reach` of `bounds` (only pieces that touch the
    /// area, so no piece of air alone is cleared), each piece of the air outside the stock, and
    /// every checked fixture, for every part of the tool over the height it stands at, and inside
    /// `here` (the tool clear of the part at this height). `None`: no air beside this level.
    #[allow(clippy::too_many_arguments)]
    fn air(
        &self,
        o: Outside<'_>,
        beside: &Beside,
        area: &[Region2],
        here: &[Region2],
        z: f64,
        stop: Stop<'_>,
        findings: &mut Vec<Finding>,
    ) -> Result<Option<(Vec<Region2>, Vec<Region2>)>, ToolpathError> {
        let Beside { cover, fixture_cover, near, checked, wider } = beside;
        let from = [area, here, cover.as_slice(), fixture_cover.as_slice(), near.as_slice()];
        let same = |k: &([Vec<Region2>; 5], u64)| k.1 == wider.to_bits() && k.0.iter().zip(from).all(|(a, b)| a == b);
        let got = self.kept.airs.get(same, || (from.map(<[Region2]>::to_vec), wider.to_bits()), || self.joined_air(beside, area, here, stop))?;
        let Some((_, air)) = &*got else { return Ok(None) };
        if let Some(f) = o.fixtures {
            findings.extend(crate::fixtures::unchecked_findings(f, [0.0, 0.0, z]));
        }
        if o.fixtures.is_some()
            && !checked
            && let Some(p) = air.first().and_then(|r| r.outer.segs.first()).map(|s| s.start())
        {
            findings.push(Finding {
                at: [p.x, p.y, z],
                kind: FindingKind::FixtureUnchecked {
                    fixture: NO_WORKHOLDING.to_string(),
                    reason: "it comes down beside the stock to cut in from the side, and those entries were not checked against a vise or fixture: make sure those sides are clear".to_string(),
                },
            });
        }
        Ok((*got).clone())
    }

    /// `found` ([`Job::air`]) with a way in for each piece of `area` that has none: stock standing far
    /// past the boundary closes off a level that is open there, and the tool would go down into it.
    /// The lane to the stock's edge ([`Job::ways_in`]) is cut with the piece. With where one was put.
    #[allow(clippy::type_complexity)]
    fn lanes(
        &self,
        o: Outside<'_>,
        beside: &Beside,
        found: Option<(Vec<Region2>, Vec<Region2>)>,
        area: &[Region2],
        retract: f64,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<(Option<(Vec<Region2>, Vec<Region2>)>, Vec<Lane>), ToolpathError> {
        if !self.s.lane || !o.past_boundary || area.is_empty() || beside.cover.is_empty() {
            return Ok((found, Vec::new()));
        }
        let kernel = self.kernel;
        let least = self.cutter.radius * self.cutter.radius;
        let (mut joined, mut air) = match &found {
            Some(found) => found.clone(),
            None if beside.fixture_cover.is_empty() => (area.to_vec(), Vec::new()),
            None => (crate::remaining::combine(kernel, area, &beside.fixture_cover, BoolOp::Cut)?, Vec::new()),
        };
        // Which pieces have a way in already.
        let open: Vec<usize> = air.iter().filter_map(|a| piece_with(&joined, a)).collect();
        if (0..joined.len()).all(|k| open.contains(&k)) {
            return Ok((found, Vec::new()));
        }
        let closed: Vec<Region2> = joined.iter().enumerate().filter(|(k, _)| !open.contains(k)).map(|(_, g)| g.clone()).collect();
        let mut put = Vec::new();
        for lane in self.ways_in(o, retract, surface_stop)? {
            let one = std::slice::from_ref(&lane.center);
            // A fixture there, or stock over it the holder would meet.
            if !beside.fixture_cover.is_empty() && !crate::remaining::meet(kernel, one, &beside.fixture_cover)?.is_empty() {
                continue;
            }
            let clear = crate::remaining::combine(kernel, one, &beside.cover, BoolOp::Cut)?;
            if area_of(&clear) < least || area_of(&crate::remaining::meet(kernel, &closed, one)?) < 0.1 * least {
                continue;
            }
            joined = crate::remaining::combine(kernel, &joined, one, BoolOp::Union)?;
            air = if air.is_empty() { clear } else { crate::remaining::combine(kernel, &air, &clear, BoolOp::Union)? };
            put.push(lane);
        }
        Ok(if put.is_empty() { (found, put) } else { (Some((joined, air)), put) })
    }

    /// The stock a lane is cut through, its own shape where that is known.
    fn lane_stock(&self) -> Option<&dyn Remaining> {
        self.remaining.or(self.outside.map(|o| o.standing.unwrap_or(o.stock)))
    }

    /// The stock standing higher than the `k`th level's own step over it, where the lanes `opened` down
    /// to the level above did not take it: a lane there would be cut deeper than a step.
    fn over_step(&self, k: usize, opened: &[(Lane, f64)]) -> Result<Vec<Region2>, ToolpathError> {
        let above = k.checked_sub(1).and_then(|i| self.ways.zs.get(i)).copied().unwrap_or(self.s.top);
        let Some(stock) = self.lane_stock() else { return Ok(Vec::new()) };
        let low = above + stock.floor_skin() + TOL_LINK;
        let Some(top) = stock.top().filter(|top| *top > low) else { return Ok(Vec::new()) };
        let mut stands = section_of(stock, low, top, self.s.tolerance)?;
        // Within the boundary each level cuts its own step.
        let inside = crate::remaining::grown(self.kernel, self.boundary, self.cutter.radius + TOL_LINK)?;
        stands = crate::remaining::combine(self.kernel, &stands, &inside, BoolOp::Cut)?;
        for (lane, _) in opened.iter().filter(|(_, z)| *z <= above + TOL_LINK) {
            stands = crate::remaining::combine(self.kernel, &stands, std::slice::from_ref(&lane.cut), BoolOp::Cut)?;
        }
        Ok(stands)
    }

    /// Whether the `k`th level, `o`, may be kept with the lanes it took: none is cut deeper than the
    /// level's own step. It would be where a level above had its own way in, or nothing to cut, and left
    /// the lane standing. If not, this level and those below get lanes that hold from here on, or none.
    fn lanes_hold(&self, o: &LevelOut, k: usize) -> Result<bool, ToolpathError> {
        if o.lanes.is_empty() {
            return Ok(true);
        }
        let Ok(mut known) = self.ways.got.lock() else { return Ok(true) };
        let holds = self.over_step(k, &known.opened).and_then(|stands| {
            let cut: Vec<Region2> = o.lanes.iter().map(|l| l.cut.clone()).collect();
            for one in cut.chunks(1) {
                if area_of(&crate::remaining::meet(self.kernel, &stands, one)?) >= HELD_LEAST {
                    return Ok(false);
                }
            }
            Ok(true)
        });
        match holds {
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            Ok(true) => {}
            Ok(false) | Err(_) => {
                known.again += 1;
                known.first = Some(k);
                known.lanes = (holds.is_err() || known.again > LANES_AGAIN).then(Vec::new);
                return Ok(false);
            }
        }
        if let Some(&z) = self.ways.zs.get(k).filter(|_| o.cut && o.done) {
            for lane in &o.lanes {
                let left = crate::remaining::meet(self.kernel, &o.uncut, std::slice::from_ref(&lane.cut));
                if left.is_ok_and(|l| area_of(&l) < HELD_LEAST) {
                    known.opened.retain(|(l, _)| l.at != lane.at);
                    known.opened.push((lane.clone(), z));
                }
            }
        }
        Ok(true)
    }

    /// The first level with stock to cut inside the boundary, as far as the stock tells.
    fn first_cut(&self) -> usize {
        let Some(stock) = self.lane_stock() else { return 0 };
        let least = 0.05 * area_of(self.boundary);
        let cuts = |k: usize, z: f64| {
            let above = k.checked_sub(1).and_then(|i| self.ways.zs.get(i)).copied().unwrap_or(self.s.top);
            let low = (z + stock.floor_skin() + TOL_LINK).min(above.max(z));
            section_of(stock, low, above.max(low), self.s.tolerance)
                .and_then(|there| crate::remaining::meet(self.kernel, &there, self.boundary))
                .map_or(true, |there| area_of(&there) >= least)
        };
        self.ways.zs.iter().enumerate().position(|(k, &z)| cuts(k, z)).unwrap_or(0)
    }

    /// The lanes from the boundary to the stock's edge, for the tool's center: one for each piece of
    /// the boundary, the shortest that is clear of the part and the fixtures as deep down as any is.
    /// Room at one height is room at every height above, so each level has the same lane. No stock stands
    /// over one higher than the step of the first level they are for; that each level after it cut them
    /// too is seen as the levels are kept ([`Job::lanes_hold`]).
    fn ways_in(&self, o: Outside<'_>, retract: f64, surface_stop: solidcraft_cam_surface::Stop<'_>) -> Result<Vec<Lane>, ToolpathError> {
        let Ok(mut known) = self.ways.got.lock() else { return Ok(Vec::new()) };
        if let Some(lanes) = &known.lanes {
            return Ok(lanes.clone());
        }
        let first = known.first.unwrap_or_else(|| self.first_cut());
        let mut lanes = Vec::new();
        // The levels over the first one stock is seen for may cut a little too.
        for first in if known.first.is_none() && first > 0 { vec![first, 0] } else { vec![first] } {
            let stands = self.over_step(first, &known.opened)?;
            for piece in self.boundary {
                // The lowest height (they go from the top down) with a lane.
                let (mut lo, mut hi, mut best) = (first, self.ways.zs.len(), None);
                while let Some(&z) = self.ways.zs.get((lo + hi) / 2).filter(|_| lo < hi) {
                    let mid = (lo + hi) / 2;
                    match self.way_in(o, piece, z, &stands, retract, surface_stop)? {
                        Some(way) => (best, lo) = (Some(way), mid + 1),
                        None => hi = mid,
                    }
                }
                lanes.extend(best);
            }
            if !lanes.is_empty() {
                break;
            }
        }
        known.lanes = Some(lanes.clone());
        Ok(lanes)
    }

    /// The shortest lane out of `piece` of the boundary that is clear at the height `z`: straight out
    /// from its edge, a tool radius to each side for the center. None is where `stands` is.
    fn way_in(
        &self,
        o: Outside<'_>,
        piece: &Region2,
        z: f64,
        stands: &[Region2],
        retract: f64,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<Option<Lane>, ToolpathError> {
        let (kernel, r) = (self.kernel, self.cutter.radius);
        let one = std::slice::from_ref(piece);
        let Some(Beside { cover, fixture_cover, .. }) = self.beside(o, one, z, retract, self.beside_reach(), &[])? else { return Ok(None) };
        let Some((lo, hi)) = extent_of(one) else { return Ok(None) };
        let holds = |of: &[Region2], p: solidcraft_math::Vec2| of.iter().any(|g| g.outer.contains(p) && !g.holes.iter().any(|h| h.contains(p)));
        let (most, step) = (LANE_MOST * r, 0.25 * r);
        let mut ways: Vec<(f64, solidcraft_math::Vec2, solidcraft_math::Vec2)> = Vec::new();
        for s in &piece.outer.segs {
            let n = (s.length() / (2.0 * r)).ceil().clamp(1.0, 16.0) as usize;
            for k in 0..n {
                let t = (k as f64 + 0.5) / n as f64;
                let (p, Some(along)) = (s.point_at(t), s.derivative(t).normalized()) else { continue };
                let out = solidcraft_math::Vec2::new(along.y, -along.x);
                let clear = (1..=(most / step) as usize).map(|i| i as f64 * step).find(|d| !holds(&cover, p + out * *d));
                let bare = |d: f64| stands.is_empty() || (0..=(d / step) as usize).all(|i| !holds(stands, p + out * (i as f64 * step)));
                ways.extend(clear.filter(|d| bare(*d)).map(|d| (d, p, out)));
            }
        }
        ways.sort_by(|a, b| a.0.total_cmp(&b.0));
        ways.truncate(LANES_TRIED);
        if ways.is_empty() {
            return Ok(None);
        }
        let far = most + 3.0 * r;
        let at = ([lo[0] - far, lo[1] - far], [hi[0] + far, hi[1] + far]);
        let slack = self.s.tolerance;
        let here = match self.outline(z, slack, at, surface_stop) {
            Ok(level) => regions_of(&level.loops, slack, STEPS * self.s.tolerance.max(waterline::MIN_SEGMENT)),
            Err(Rough3dError::Toolpath(ToolpathError::Cancelled) | Rough3dError::Surface(SurfaceError::Cancelled)) => {
                return Err(ToolpathError::Cancelled);
            }
            Err(_) => return Ok(None),
        };
        for (d, p, out) in ways {
            let (a, b) = (p - out * (LANE_IN * r), p + out * (d + r));
            let (center, cut) = (lane_shape(a, b, r), lane_shape(a - out * r, b, 2.0 * r));
            let one = std::slice::from_ref(&center);
            let off = |of: &[Region2]| -> Result<bool, ToolpathError> { Ok(of.is_empty() || crate::remaining::meet(kernel, one, of)?.is_empty()) };
            if off(&fixture_cover)?
                && area_of(&crate::remaining::combine(kernel, one, &here, BoolOp::Cut)?) < HELD_LEAST
                && (stands.is_empty() || area_of(&crate::remaining::meet(kernel, stands, std::slice::from_ref(&cut))?) < HELD_LEAST)
            {
                return Ok(Some(Lane { center, cut, at: p }));
            }
        }
        Ok(None)
    }

    /// The area joined to the air beside it, and that air: [`Job::air`], the same at any height.
    #[allow(clippy::type_complexity)]
    fn joined_air(
        &self,
        beside: &Beside,
        area: &[Region2],
        here: &[Region2],
        stop: Stop<'_>,
    ) -> Result<Option<(Vec<Region2>, Vec<Region2>)>, ToolpathError> {
        let kernel = self.kernel;
        let Beside { cover, fixture_cover, near, wider, .. } = beside;
        // The air within reach of the boundary, clear of the part at this height.
        let mut near = crate::remaining::meet(kernel, near, here)?;
        // Rest roughing joins the air beside what is cut, with room to come down there, not all of
        // it: round a blank close to the part, the passes went all the way round it for a little
        // stock in one place (George, 2026-12-24).
        let gaps = self.remaining.map(|r| {
            let flutes = self.stack.pieces.iter().filter(|p| p.part == solidcraft_cam_surface::Part::Flutes).map(|p| p.radius).fold(0.0, f64::max);
            // Below the height where the holder is down beside the stock too, the air starts that much
            // farther out. Not counted, area and air didn't meet: the tool found no way in from outside
            // at any level from there on, and went down on the stock's edge.
            let wider = wider.max(flutes - self.cutter.radius).max(0.0);
            let (own, spread) = (r.wall_skin(), r.section_spread(self.s.tolerance));
            // The area read closer than the air ends short of it by all this one shows too much.
            let allowed = match r.closer() {
                Some(c) => wall_skin_allowed(c.wall_skin(), c.section_spread(self.s.tolerance)) + own + spread,
                None => wall_skin_allowed(own, spread),
            };
            (allowed + wider + TOL_LINK + self.s.tolerance + ENTRY_JOIN, own + spread, allowed)
        });
        if let Some((gap, skin, _)) = gaps {
            let by = (gap + skin + self.cutter.radius).max(AIR_BESIDE * self.cutter.radius);
            near = crate::remaining::meet(kernel, &near, &crate::remaining::grown(kernel, area, by)?)?;
        }
        let air = if cover.is_empty() { near.clone() } else { crate::remaining::combine(kernel, &near, cover, BoolOp::Cut)? };
        if air.is_empty() {
            return Ok(None);
        }
        stop.check()?;
        // The tool cuts in from the air through the band between it and the area (the stock's
        // edge, where the tool centre stands outside the boundary but the tool is in the stock),
        // so the whole reach joins the area, less any fixture. Rest roughing keeps to the air
        // beside its area: elsewhere the band was cut by the earlier roughing, and the conservative
        // stock's skin there (a superset) would only be cut over again.
        let open = if let Some((gap, skin, allowed)) = gaps {
            // The rest area ends the wall skin short of the stock's reach, the air starts a link's
            // tolerance outside it: the strip between them, along the area alone, joins the two.
            // Without it no rest level was ever entered from the side, and a thin ring of stock
            // was cleared from a helix, end on (George's 1.0 bar, 2026-12-22: it never finished).
            // The air stands off the stock by the flutes grown by the stock to leave, the area by the
            // tool alone: without that much more a plate faced first was never entered from the side
            // once it had .02 in to leave, and was cleared in short arcs from a helix in one corner
            // (George's part 6, 2026-12-23: 1,309 in for 232).
            let mut strip = crate::remaining::meet(kernel, &crate::remaining::grown(kernel, area, gap)?, &near)?;
            stop.check()?;
            // Past the boundary the area ends there, not a skin short of the stock's reach, and the
            // stock reads up to that skin wider than it is, whether or not it is allowed for: .007 in
            // was left between strip and air there, an island as long as the wall, and the stock inside
            // it was cut as a slot, in little circles with a lift for each (an 8 x 5 in plate in a
            // blank with rounded corners, 2026-12-24: 2,083 fast moves for 17).
            if allowed < skin {
                let wide = crate::remaining::meet(kernel, &crate::remaining::grown(kernel, area, gap + skin)?, &near)?;
                let past = crate::remaining::combine(kernel, &wide, self.boundary, BoolOp::Cut)?;
                strip = crate::remaining::combine(kernel, &strip, &past, BoolOp::Union)?;
                stop.check()?;
            }
            let strip = if fixture_cover.is_empty() { strip } else { crate::remaining::combine(kernel, &strip, fixture_cover, BoolOp::Cut)? };
            crate::remaining::combine(kernel, &air, &strip, BoolOp::Union)?
        } else if fixture_cover.is_empty() {
            near
        } else {
            crate::remaining::combine(kernel, &near, fixture_cover, BoolOp::Cut)?
        };
        stop.check()?;
        let joined = crate::remaining::combine(kernel, area, &open, BoolOp::Union)?;
        stop.check()?;
        // The level's own area keeps clear of the fixtures too (a jaw reaching over the stock's
        // edge, a clamp on top): never cut into them, wherever the tool comes from.
        let joined = if fixture_cover.is_empty() { joined } else { crate::remaining::combine(kernel, &joined, fixture_cover, BoolOp::Cut)? };
        // Keep the pieces that hold some of the area: a piece of air alone has nothing to cut. Each
        // region of the area, and of the air, went whole into one piece, so one point of it tells
        // which. (On a 40 in bar with a stepped stock the shared shape itself took minutes a level.)
        let mut holds = vec![false; joined.len()];
        if fixture_cover.is_empty() {
            for k in area.iter().filter_map(|a| piece_with(&joined, a)) {
                holds[k] = true;
            }
        } else {
            for (held, piece) in holds.iter_mut().zip(&joined) {
                stop.check()?;
                *held = !crate::remaining::meet(kernel, std::slice::from_ref(piece), area)?.is_empty();
            }
        }
        let air: Vec<Region2> = air.into_iter().filter(|a| piece_with(&joined, a).is_some_and(|k| holds[k])).collect();
        let kept: Vec<Region2> = joined.into_iter().zip(holds).filter_map(|(piece, held)| held.then_some(piece)).collect();
        if air.is_empty() || kept.is_empty() {
            return Ok(None);
        }
        Ok(Some((kept, air)))
    }

    /// `bounds` grown by `reach`, where the tool's center may go past them at `z`: there it may only
    /// touch stock the cutter clears from inside the bounds anyway. The whole reach was let in here,
    /// so a boundary well inside a plate was cut a cutter diameter past its edge at every depth, and
    /// nothing said so (row 215 of the SurfCAM comparison, 2026-12-23).
    fn past(&self, o: Outside<'_>, bounds: &[Region2], z: f64, top: f64, reach: f64) -> Result<Vec<Region2>, ToolpathError> {
        let tol = self.s.tolerance;
        let stock = section_of(o.stock, z, top, tol)?;
        let work = || self.past_stock(&stock, bounds, reach);
        Ok(self.kept.reaches.get(|[k, b]| *k == stock && b == bounds, || [stock.clone(), bounds.to_vec()], work)?.to_vec())
    }

    /// [`Job::past`] with `kept` the stock standing at the level.
    fn past_stock(&self, kept: &[Region2], bounds: &[Region2], reach: f64) -> Result<Vec<Region2>, ToolpathError> {
        let (kernel, tol, r) = (self.kernel, self.s.tolerance, self.cutter.radius);
        let near = crate::remaining::grown(kernel, bounds, reach)?;
        if kept.is_empty() {
            return Ok(near);
        }
        let cleared = crate::remaining::grown(kernel, bounds, r + tol + TOL_LINK)?;
        let kept = crate::remaining::combine(kernel, kept, &cleared, BoolOp::Cut)?;
        if kept.is_empty() {
            return Ok(near);
        }
        let off_limits = crate::remaining::combine(kernel, &crate::remaining::grown(kernel, &kept, r)?, bounds, BoolOp::Cut)?;
        if off_limits.is_empty() { Ok(near) } else { crate::remaining::combine(kernel, &near, &off_limits, BoolOp::Cut) }
    }

    /// Where the tool's center would come nearer a fixture than its avoid distance with the tip at `z`.
    fn fixtures_at(&self, f: &dyn crate::fixtures::Fixtures, z: f64, retract: f64) -> Result<Vec<Region2>, ToolpathError> {
        let mut cover: Vec<Region2> = Vec::new();
        let Some(ftop) = f.top().filter(|t| t.is_finite()) else { return Ok(cover) };
        let avoid = avoid_of(f);
        for p in &self.stack.pieces {
            let low = z + p.lift - avoid.axial;
            if low < ftop {
                for (_, region) in f.section(low, ftop.max(retract), FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)? {
                    let grown = offset_regions(self.kernel, &[region], p.radius + avoid.radial)?;
                    if !grown.is_empty() {
                        cover = if cover.is_empty() { grown } else { crate::remaining::combine(self.kernel, &cover, &grown, BoolOp::Union)? };
                    }
                }
            }
        }
        Ok(cover)
    }

    /// A line for each fixture that keeps the tool off some of `area` with its tip at `z`. What can't
    /// be worked out names nothing: the level is still counted as under a fixture.
    fn in_the_way(&self, f: &dyn crate::fixtures::Fixtures, area: &[Region2], z: f64, retract: f64, why: &str) -> Vec<Finding> {
        let avoid = avoid_of(f);
        let Some(top) = f.top().filter(|t| t.is_finite()) else { return Vec::new() };
        let mut named: std::collections::BTreeMap<String, [f64; 3]> = std::collections::BTreeMap::new();
        for p in &self.stack.pieces {
            let low = z + p.lift - avoid.axial;
            if low >= top {
                continue;
            }
            for (name, region) in f.section(low, top.max(retract), FIXTURE_SECTION_TOL).unwrap_or_default() {
                let Some(c) = region.outer.segs.first().map(|s| s.start()) else { continue };
                let near =
                    offset_regions(self.kernel, &[region], p.radius + avoid.radial).and_then(|g| crate::remaining::meet(self.kernel, area, &g));
                if near.is_ok_and(|n| !n.is_empty()) {
                    named.entry(name).or_insert([c.x, c.y, z]);
                }
            }
        }
        // A name's own braces would be read as places for lengths.
        let line = |name: String| FindingKind::note(format!("{}{why}", name.replace(['{', '}'], "")), &[z, z]);
        named.into_iter().map(|(name, at)| Finding { at, kind: line(name) }).collect()
    }

    /// How much of `material` stays past what was asked where the tool's center can't get to `area`:
    /// how far the cutter would reach into it from there, less the skin the stock is read with.
    /// `closer`: the stock read closer ([`Remaining::closer`]), where nothing stands outside it.
    fn stands_past(&self, area: &[Region2], material: Option<&[Region2]>, closer: Option<&[Region2]>) -> Result<Stands, Rough3dError> {
        let r = self.cutter.radius;
        let read_by = self.stock().map(|s| s.closer().filter(|_| closer.is_some()).unwrap_or(s));
        let skin = read_by.map_or(0.0, |s| wall_skin_allowed(s.wall_skin(), s.section_spread(self.s.tolerance)));
        let least = SLIVER_STANDS + skin;
        let both = match (material, closer) {
            (Some(m), Some(c)) => match crate::remaining::meet(self.kernel, m, c) {
                Ok(both) => Some(both),
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(_) => None,
            },
            _ => None,
        };
        let Some(material) = both.as_deref().or(material).filter(|_| !area.is_empty() && least.is_finite() && least < r) else {
            return Ok(Stands::Whole);
        };
        // Where the center would have the cutter more than `deep` into it.
        let near = match crate::remaining::grown(self.kernel, area, r).and_then(|g| crate::remaining::meet(self.kernel, material, &g)) {
            Ok(near) => near,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
            Err(_) => return Ok(Stands::Whole),
        };
        let over = |deep: f64| crate::remaining::grown(self.kernel, &near, r - deep).and_then(|g| crate::remaining::meet(self.kernel, area, &g));
        let refused = |e: ToolpathError| match e {
            ToolpathError::Cancelled => Err(ToolpathError::Cancelled.into()),
            _ => Ok(Stands::Whole),
        };
        let mut found = match over(least) {
            Ok(f) if f.is_empty() => return Ok(Stands::Sliver),
            Ok(f) => f,
            Err(e) => return refused(e),
        };
        let (mut low, mut high) = (least, r);
        while high - low > SLIVER_STANDS / 8.0 {
            let mid = 0.5 * (low + high);
            match over(mid) {
                Ok(f) if f.is_empty() => high = mid,
                Ok(f) => (low, found) = (mid, f),
                Err(e) => return refused(e),
            }
        }
        let at = found.first().and_then(|g| g.outer.segs.first()).map(|s| s.start());
        Ok(match at {
            Some(at) if high < r => Stands::Past(high - skin, at),
            _ => Stands::Whole,
        })
    }

    /// What [`Job::air`] works from that is the same for every outline tried at a level: what the
    /// tool must stay out of on its way down beside the stock, the fixtures alone, and the reach
    /// round the level's bounds. `None`: the stock has no top (no air beside this level).
    fn beside(
        &self,
        o: Outside<'_>,
        bounds: &[Region2],
        z: f64,
        retract: f64,
        reach: f64,
        hold_off: &[Region2],
    ) -> Result<Option<Beside>, ToolpathError> {
        let kernel = self.kernel;
        let tol = self.s.tolerance;
        let Some(top) = o.stock.top() else { return Ok(None) };
        // The fixtures alone: the tool may cut in beside the stock but never into them.
        let mut fixture_cover: Vec<Region2> = Vec::new();
        let add = |grown: Vec<Region2>, cover: &mut Vec<Region2>| -> Result<(), ToolpathError> {
            if grown.is_empty() {
                return Ok(());
            }
            *cover = if cover.is_empty() { grown } else { crate::remaining::combine(kernel, cover, &grown, BoolOp::Union)? };
            Ok(())
        };
        let mut parts: Vec<(Vec<Region2>, f64)> = Vec::new();
        let mut wider = 0.0f64;
        for p in &self.stack.pieces {
            // The end of the cutter may come down onto a floor cut before at this very height.
            let onto = if p.part == solidcraft_cam_surface::Part::Flutes { tol } else { 0.0 };
            let low = z + p.lift + onto;
            if low < top {
                let section = section_of(o.stock, low, top, tol)?;
                if !section.is_empty() {
                    wider = wider.max(p.radius - self.cutter.radius);
                }
                parts.push((section, p.radius + TOL_LINK + 2.0 * SMOOTH_SAG));
            }
        }
        // What the tool must stay out of on its way down: each part grown by its own radius.
        let mut cover = self
            .kept
            .covers
            .get(
                |k| *k == parts,
                || parts.clone(),
                || {
                    let mut cover = Vec::new();
                    for (sec, by) in &parts {
                        // (Its outline's stair steps are fitted, a hair of growth more than making up for it.)
                        let grown = crate::remaining::grown(kernel, sec, *by)?;
                        add(smoothed(grown, tol), &mut cover)?;
                    }
                    Ok::<_, ToolpathError>(cover)
                },
            )?
            .to_vec();
        let checked = o.fixtures.is_some_and(|f| !f.names().is_empty());
        if let Some(f) = o.fixtures.filter(|_| checked) {
            fixture_cover = self.fixtures_at(f, z, retract)?;
            add(fixture_cover.clone(), &mut cover)?;
        }
        // The holder stays off the stock standing above on every pass, not only on the way down.
        add(hold_off.to_vec(), &mut fixture_cover)?;
        let near = if o.past_boundary {
            self.past(o, bounds, (z + tol).min(top), top, reach)?
        } else if self.remaining.is_some() {
            // `bounds` is what is left to cut: a drilled hole in it is not in it, though the tool
            // may come down there. Not past the drawn boundary.
            crate::remaining::meet(kernel, &crate::remaining::grown(kernel, bounds, reach)?, self.boundary)?
        } else {
            bounds.to_vec()
        };
        Ok(Some(Beside { cover, fixture_cover, near, checked, wider }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_in_the_new_passes_is_not_told_as_a_place_they_dont_get_to() {
        let cant = [ToolpathError::NoGeometry, ToolpathError::NoEntry { x: 0.0, y: 0.0, helix_diameter: 1.0 }];
        assert!(cant.iter().all(|e| steered_note(e) == STEERED_LEVELS_NOTE));
        let fault = [ToolpathError::Kernel("refused".into()), ToolpathError::Parameter { name: "tool radius", value: f64::NAN }];
        assert!(fault.iter().all(|e| steered_note(e) == STEERED_FAULT_NOTE));
        // Both are said once each, however many levels they are met on.
        let at = |note: &str, z: f64| Finding { at: [0.0, 0.0, z], kind: FindingKind::note(note, &[z]) };
        let found =
            said_once(vec![at(STEERED_LEVELS_NOTE, 3.0), at(STEERED_FAULT_NOTE, 2.0), at(STEERED_LEVELS_NOTE, 1.0), at(STEERED_FAULT_NOTE, 0.0)]);
        assert_eq!(found.len(), 2);
    }

    /// Air and area are matched to the piece they went into by one point of theirs, an edge they
    /// share with it included; a region in a piece's hole belongs to the piece in that hole.
    #[test]
    fn a_region_is_found_in_the_piece_that_holds_it() {
        let square = |a: f64, b: f64| block([a, a], [b, b]);
        let ring = Region2 { holes: vec![square(-10.0, 10.0).outer], ..square(-30.0, 30.0) };
        let pieces = [ring, square(-5.0, 5.0), square(40.0, 60.0)];
        assert_eq!(piece_with(&pieces, &square(-30.0, -20.0)), Some(0));
        assert_eq!(piece_with(&pieces, &square(-5.0, 5.0)), Some(1));
        assert_eq!(piece_with(&pieces, &square(-1.0, 1.0)), Some(1));
        assert_eq!(piece_with(&pieces, &square(40.0 - 1e-7, 50.0)), Some(2));
        assert_eq!(piece_with(&[], &square(0.0, 1.0)), None);
    }

    /// Beside a wall with a foot of stock on it a fast move is slowed, also an arc that only comes near
    /// it in its middle (Vera, 2026-12-25).
    #[test]
    fn an_arc_that_dips_to_a_wall_in_its_middle_is_slowed() {
        let mv = |kind, to| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 5000.0, role: Default::default() };
        let area = [block([0.0, 0.0], [50.0, 50.0])];
        let feeds = Feeds {
            spindle_rpm: 5000.0,
            cutting: 1000.0,
            plunge: 500.0,
            ramp: 500.0,
            coolant: solidcraft_cam_model::Coolant::Off,
            feed_plane: None,
            light_cuts: 1.0,
            both_ways: false,
            link: None,
        };
        // Half round about 25, `y`, 8 out, its lowest point 8 under that.
        let feed = |y: f64| {
            let dips = MoveKind::Arc { center: [25.0, y, 0.0], normal: [0.0, 0.0, 1.0], ccw: true };
            let moves = vec![mv(MoveKind::Rapid, [17.0, y, 0.0]), mv(dips, [33.0, y, 0.0])];
            slowed_by_walls(moves, &area, 0.0, 2.0, &feeds).last().map(|m| m.feed)
        };
        assert_eq!(feed(9.0), Some(1000.0), "1 off the wall in the middle, 9 at both ends");
        assert_eq!(feed(11.0), Some(5000.0), "3 off it");
    }

    /// A way in ramps down from the last level that cut there, not from one that left it standing.
    #[test]
    fn a_ramp_starts_from_the_last_level_that_cut_there() {
        let mv = |kind, to| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 100.0, role: Default::default() };
        // Down to -10 and a turn of a helix about 0, 0 (its far side at X -3) on the way to -15.
        let arc = |to| mv(MoveKind::Arc { center: [0.0, 0.0, -10.0], normal: [0.0, 0.0, 1.0], ccw: true }, to);
        let moves = [mv(MoveKind::Rapid, [3.0, 0.0, 5.0]), mv(MoveKind::Linear, [3.0, 0.0, -10.0]), arc([3.0, 0.0, -12.0]), arc([3.0, 0.0, -15.0])];
        let from = |floors: &[Floor]| cleared_down_to(&moves, -15.0, -10.0, floors, 0.0, 5.0);
        let there = || vec![block([-4.0, -1.0], [-2.0, 1.0])];
        let elsewhere = || vec![block([10.0, 10.0], [20.0, 20.0])];
        assert_eq!(from(&[(-5.0, Vec::new()), (-10.0, Vec::new())]), -10.0);
        assert_eq!(from(&[(-5.0, there()), (-10.0, elsewhere())]), -10.0);
        assert_eq!(from(&[(-5.0, elsewhere()), (-10.0, there())]), -5.0);
        assert_eq!(from(&[(-5.0, there()), (-10.0, there())]), 0.0);

        // One feed that ends on the floor over the place, one that only crosses a thin post on the
        // way, and a plunge from over the stock: each is a way in. A pass on the floor is not.
        let left = [(-5.0, elsewhere()), (-10.0, there())];
        let down = |a: [f64; 3], b| cleared_down_to(&[mv(MoveKind::Rapid, a), mv(MoveKind::Linear, b)], -15.0, -10.0, &left, 0.0, 5.0);
        assert_eq!(down([9.0, 0.0, -10.0], [-3.0, 0.0, -15.0]), -5.0);
        assert_eq!(down([-3.0, 0.0, 5.0], [-3.0, 0.0, -15.0]), -5.0);
        assert_eq!(down([9.0, 0.0, -15.0], [-3.0, 0.0, -15.0]), -10.0);
        let thin = [(-5.0, elsewhere()), (-10.0, vec![block([1.0, -1.0], [1.6, 1.0])])];
        let across = [mv(MoveKind::Rapid, [9.0, 0.0, -10.0]), mv(MoveKind::Linear, [-9.0, 0.0, -15.0])];
        assert_eq!(cleared_down_to(&across, -15.0, -10.0, &thin, 0.0, 5.0), -5.0);
    }

    use solidcraft_kernel_api::record::Vec2;

    fn block(lo: [f64; 2], hi: [f64; 2]) -> Region2 {
        let c = [[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]].map(|p| Vec2::new(p[0], p[1]));
        Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: Vec::new() }
    }

    /// Of the coarse-cells notes of several levels, the largest sizes are the ones said, once.
    #[test]
    fn the_coarsest_level_is_the_one_said() {
        let note = |text: &str, more: f64| Finding { at: [0.0; 3], kind: FindingKind::note(text, &[more, 2.0 * more]) };
        let found =
            vec![note(COARSE_NOTE, 0.2), note(WALL_SKIN_NOTE, 0.1), note(COARSE_NOTE, 0.5), note(WALL_SKIN_NOTE, 0.1), note(COARSE_NOTE, 0.3)];
        assert_eq!(said_once(found), vec![note(COARSE_NOTE, 0.5), note(WALL_SKIN_NOTE, 0.1)]);
    }

    /// Big grids are read a few at a time however many levels ask at once, one over the bound on
    /// its own, and a reading that panics gives its room back.
    #[test]
    fn big_grids_wait_for_room() {
        use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
        let outlines = Outlines::new();
        let (now, most) = (AtomicU64::new(0), AtomicU64::new(0));
        let read = |cells: f64| {
            outlines.read(cells, || {
                let all = now.fetch_add(cells as u64, SeqCst) + cells as u64;
                most.fetch_max(all, SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(3));
                now.fetch_sub(cells as u64, SeqCst);
                all
            })
        };
        std::thread::scope(|sc| {
            for k in 0..12 {
                sc.spawn(move || read([15.0e6, 24.0e6, 3.0e6][k % 3]));
            }
        });
        assert!(most.load(SeqCst) <= CELLS_AT_ONCE as u64, "{most:?}");
        assert_eq!(read(3.0 * CELLS_AT_ONCE), 3 * CELLS_AT_ONCE as u64);
        let fell = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| outlines.read(CELLS_AT_ONCE, || panic!("a reading that fails"))));
        assert!(fell.is_err());
        assert_eq!(read(CELLS_AT_ONCE), CELLS_AT_ONCE as u64);
        read(f64::NAN);
    }

    /// An outline stands for the heights between it and another with the same cells, for the
    /// same slack and area only, and one whose cells are not known stands for none.
    #[test]
    fn an_outline_stands_for_the_heights_between_two_with_the_same_cells() {
        let outlines = Outlines::new();
        let key = |z: f64, slack: f64| [z, slack, 0.0, 0.0, 9.0, 9.0].map(f64::to_bits);
        let level = |cells: Option<u64>| waterline::Level { cells, ..waterline::Level::default() };
        for (z, cells) in [(-10.0, Some(7)), (-4.0, Some(7)), (-2.0, Some(8)), (1.0, None), (3.0, None)] {
            outlines.keep(key(z, 0.1), level(cells));
        }
        let stands = |z: f64, slack: f64| outlines.between(key(z, slack)).and_then(|l| l.cells);
        assert_eq!(stands(-7.0, 0.1), Some(7));
        assert_eq!(stands(-4.0, 0.1), Some(7));
        assert_eq!(stands(-3.0, 0.1), None, "its neighbours differ");
        assert!(outlines.between(key(2.0, 0.1)).is_none(), "not known");
        assert_eq!(stands(-7.0, 0.2), None, "another slack");
        assert_eq!(stands(-11.0, 0.1), None, "past the lowest read");
    }

    use solidcraft_cam_model::{Coolant, Tool, ToolKind};
    use solidcraft_kernel_api::record::Vec3;

    fn flat_tool(d: f64) -> Tool {
        Tool {
            id: "t".into(),
            number: 1,
            length_offset: 1,
            diameter_offset: 1,
            kind: ToolKind::FlatEndMill,
            description: String::new(),
            vendor: None,
            product_id: None,
            diameter: d,
            corner_radius: 0.0,
            tip_angle: None,
            flute_length: 25.0,
            shoulder_length: 30.0,
            body_length: 40.0,
            overall_length: 75.0,
            shaft_diameter: d,
            neck_diameter: None,
            taper_angle: None,
            flutes: 3,
            centre_cutting: None,
            thread_teeth: None,
            profile_angle: None,
            tip_diameter: None,
            thread_pitch: None,
            material: None,
            coolant: Coolant::Flood,
            shaft: Vec::new(),
            source: None,
            manual_tool_change: false,
            holder: None,
            presets: vec![],
            extra: Default::default(),
        }
    }
    /// Stock 50 x 40 up to 20.
    struct Bar;
    impl Remaining for Bar {
        fn section(&self, low: f64, _: f64, _: f64) -> Result<Vec<Region2>, String> {
            Ok(if low > 20.0 { Vec::new() } else { vec![block([-25.0, -20.0], [25.0, 20.0])] })
        }
        fn top(&self) -> Option<f64> {
            Some(20.0)
        }
    }

    fn feeds() -> Feeds {
        Feeds {
            spindle_rpm: 8000.0,
            cutting: 1000.0,
            plunge: 300.0,
            ramp: 500.0,
            coolant: Coolant::Flood,
            feed_plane: None,
            light_cuts: 1.5,
            both_ways: false,
            link: None,
        }
    }

    /// Three levels in the bar.
    fn bar_settings() -> Rough3d {
        Rough3d {
            top: 20.0,
            bottom: 8.0,
            stepdown: 4.0,
            ae: 3.0,
            tolerance: 0.1,
            ramp_angle: None,
            helix_diameter: None,
            retract_height: 25.0,
            clearance_height: 30.0,
            style: FrontStyle::Sharp,
            fine_stepdown: None,
            flats: Vec::new(),
            foot: Vec::new(),
            floors: Vec::new(),
            body_over: None,
            foot_cut: None,
            flutes: f64::INFINITY,
            steered: false,
            between: BetweenPasses::StayDown,
            lane: true,
        }
    }

    /// An outline from passes round a strip, with tips as sharp as a needle where they came back on themselves, that
    /// nothing grows as it is: with its arcs as short sides it grows by the distance.
    #[test]
    fn an_outline_with_needle_tips_grows_with_its_arcs_as_short_sides() {
        let line = |a: [f64; 2], b: [f64; 2]| Seg2::Line { a: Vec2::new(a[0], a[1]), b: Vec2::new(b[0], b[1]) };
        let arc = |c: [f64; 2], radius, start, sweep| Seg2::Arc { center: Vec2::new(c[0], c[1]), radius, start, sweep };
        let segs = vec![
            arc([48.818537127405335, 32.69969687335639], 0.6556202025585041, 0.15559482797699906, -1.3494818844438485),
            arc([43.50332338938832, 36.952939045880754], 7.383906751555987, -0.7189209797670337, -2.117117131024222),
            line([36.461437127407464, 34.7316968733567], [36.25823712740748, 35.54449687335671]),
            line([36.25823712740748, 35.54449687335671], [36.25823712740748, 38.0923124775795]),
            arc([29.961778079954776, 39.53723912172396], 6.460124576446465, -0.22557675446234993, -0.011712898512038468),
            arc([39.587123777616355, 37.06584996980709], 3.4792516637645097, 2.8641927512895484, 0.3790652382353592),
            arc([39.440176829492465, 36.73812160480297], 3.3144368906451667, -3.1339345937390735, 0.27116495838112975),
            arc([31.491566137741426, 39.07327593084112], 5.764002991941855, -0.5984803763534093, -0.04645470233212623),
            arc([35.995914730809844, 31.530334170798056], 4.079203891197462, 1.5458158605982208, 0.2965195931348734),
            arc([33.88194631485506, 41.09812712601646], 5.7295535891456675, -1.3918415902144796, -0.16758767899035476),
            arc([34.073679950867565, 32.54713969680333], 2.8246428234708176, 1.615633607878036, 0.22418640541330137),
            arc([31.638829936699732, 25.853514452965243], 9.566074798769204, 1.393826156761999, 0.1655313293342815),
            arc([30.764820466504634, 32.535637632373124], 3.046425090751178, 1.2420940475465947, 0.3968932297773258),
            arc([29.8064799508657, 32.85193969681695], 2.8246428234573377, 1.3017726402974616, 0.21349028855844265),
            arc([34.572188577207186, 53.13470419144494], 18.060461828159077, -1.8288449961591995, -0.1254696581121455),
            arc([26.38317276826408, 32.758640652359716], 3.899688460305913, 1.195051079190187, 0.19122314382092198),
            arc([24.37466919263702, 31.947563535742773], 5.3844394742766974, 1.0403674612089533, 0.12984980689717673),
            arc([23.590989316769267, 31.914826389266256], 5.763938539926678, 1.0469207644873713, 0.11928701846342404),
            arc([3.7598014500948134, -2.2394861513738578], 45.22107684996964, 1.0601828639109336, 0.013814749613729527),
            arc([20.745968430762332, 31.83636295012116], 7.287118458456582, 0.8934886100963347, 0.23673247137524556),
            arc([21.780079950865964, 36.5095396968121], 2.8246428234611223, 0.7464655783095668, 0.2650033255556483),
            arc([-11.172204711109298, 4.700352327805695], 48.546360812848214, 0.7817903012130937, 0.015331321244279605),
            arc([19.9512799508652, 39.04953969681907], 2.8246428234592087, 0.13434707679492877, 0.012705389811303841),
            line([22.745437127407566, 39.463414983465185], [22.745437127407484, 22.94609687335671]),
            line([22.745437127407484, 22.94609687335671], [49.567837127407486, 22.94609687335671]),
            line([49.567837127407486, 22.94609687335671], [49.46623712740749, 32.801296873356705]),
        ];
        let (of, d) = (vec![Region2 { outer: Loop2 { segs }, holes: Vec::new() }], 3.2766);
        assert!(crate::offset::grown_unasked(&of, d).is_none(), "it grows as it is now: this test no longer shows anything");
        let sag = GROWN_CHORDS[0];
        let grown = crate::offset::grown_unasked(&chorded(&of, sag), d).expect("it grows");
        assert_eq!((grown.len(), grown[0].holes.len()), (1, 0));
        for seg in &grown[0].outer.segs {
            for k in 0..4 {
                let q = seg.point_at(f64::from(k) / 4.0);
                let off = of[0].outer.segs.iter().map(|s| s.distance_to(q)).fold(f64::INFINITY, f64::min);
                assert!((off - d).abs() <= sag + 1e-6 && !of[0].outer.contains(q), "{q:?} is {off} away");
            }
        }
    }

    /// Heights that share one set of passes make, move for move and note for note, what each makes
    /// on its own, also where a jaw beside the stock reaches only the lower ones: their air is
    /// another, so they share only among themselves (asked by Vera, 2026-12-23).
    #[test]
    fn heights_that_share_passes_cut_as_each_does_alone_beside_a_jaw() {
        /// A jaw against one side of it, up to `0`.
        struct Jaw(f64);
        impl Fixtures for Jaw {
            fn section(&self, low: f64, _: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
                Ok(if low > self.0 { Vec::new() } else { vec![("jaw".into(), block([-10.0 - tol, 20.0 - tol], [10.0 + tol, 30.0 + tol]))] })
            }
            fn top(&self) -> Option<f64> {
                Some(self.0)
            }
            fn unchecked(&self) -> Vec<(String, String)> {
                Vec::new()
            }
            fn names(&self) -> Vec<String> {
                vec!["jaw".into()]
            }
        }
        let body = solidcraft_kernel::box_solid(Vec3::new(-14.0, -9.0, -5.0), Vec3::new(14.0, 9.0, 20.0)).unwrap();
        let part = solidcraft_cam_surface::Part3d::read(&[body.record()], &solidcraft_cam_surface::Frame::IDENTITY).unwrap();
        let tool = flat_tool(10.0);
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let area = [block([-31.0, -26.0], [31.0, 26.0])];
        let kernel = solidcraft_kernel::backend::Solidcore;
        let made = |steered: bool, jaw: f64, kept: &Kept| {
            let s = Rough3d { steered, ..bar_settings() };
            let jaw = Jaw(jaw);
            let outside = Outside { stock: &Bar, standing: None, fixtures: Some(&jaw), past_boundary: true };
            let stop = solidcraft_cam_surface::Stop::NEVER;
            rough_with(&kernel, &part, &stack, cutter, &area, &s, &feeds(), None, stop, None, None, Some(outside), kept).unwrap()
        };
        // Under every level, up to between two of them, and over them all.
        for (steered, jaw, sets) in [false, true].into_iter().flat_map(|on| [(on, -10.0, [1, 1]), (on, 10.0, [2, 2]), (on, 18.0, [1, 1])]) {
            let kept = Kept::default();
            let (shared, alone) = (made(steered, jaw, &kept), made(steered, jaw, &Kept::alone()));
            assert!(shared.moves.len() > 60);
            assert_eq!(shared.moves, alone.moves, "trial {steered}, jaw up to {jaw}");
            assert_eq!(shared.findings, alone.findings, "trial {steered}, jaw up to {jaw}");
            assert_eq!(kept.sets(), sets, "trial {steered}, jaw up to {jaw}");
        }
    }

    /// A lump the fronts could not get over at one level (refused here, at the first of three) is named
    /// in red and the levels below keep off it, whether any stock is handed over or not (Vera, 2026-12-24).
    #[test]
    fn a_lump_left_at_one_level_is_kept_off_by_the_levels_below() {
        let body = solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, 0.0)).unwrap();
        let part = solidcraft_cam_surface::Part3d::read(&[body.record()], &solidcraft_cam_surface::Frame::IDENTITY).unwrap();
        let tool = flat_tool(10.0);
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let (s, area) = (bar_settings(), [block([-31.0, -26.0], [31.0, 26.0])]);
        let kernel = solidcraft_kernel::backend::Solidcore;
        // With no stock to come in from beside, the first fronts grow round the way in without asking: a corner.
        for (stock, lump) in [(true, Vec2::new(16.0, 10.0)), (false, Vec2::new(31.0, 26.0))] {
            let made = |radius: Option<f64>| {
                let refused = &crate::adaptive::REFUSED_ROUND;
                refused.set(radius.map(|r| (lump, r)));
                // From the second level on nothing is refused.
                let below = |share: f64| {
                    if share > 0.3 {
                        refused.set(None);
                    }
                };
                let stop = solidcraft_cam_surface::Stop::NEVER.with_progress(&below);
                let outside = stock.then_some(Outside { stock: &Bar, standing: None, fixtures: None, past_boundary: true });
                let got = rough_with(&kernel, &part, &stack, cutter, &area, &s, &feeds(), None, stop, None, None, outside, &Kept::alone()).unwrap();
                refused.set(None);
                // How near the cutting comes to the lump's middle at each level.
                let near = [16.0, 12.0, 8.0].map(|z| {
                    let mut on = Vec::new();
                    for w in got.moves.windows(2).filter(|w| w.iter().all(|m| (m.to[2] - z).abs() < 1e-6)) {
                        crate::landing::feed_along(&w[1].kind, w[0].to, w[1].to, cutter.radius, &mut on);
                    }
                    on.iter().map(|&(a, ..)| Vec2::new(a[0], a[1]).dist(lump)).fold(f64::INFINITY, f64::min)
                });
                let red: Vec<f64> = got
                    .findings
                    .iter()
                    .filter_map(|f| match &f.kind {
                        FindingKind::LeftUncut { why, lengths } if why == LUMP_LEFT => lengths.first().copied(),
                        _ => None,
                    })
                    .collect();
                (near, red)
            };
            let (near, red) = made(None);
            assert!(near.iter().all(|&d| d < 5.0) && red.is_empty(), "stock {stock}: cut everywhere: {near:?} {red:?}");
            let (near, red) = made(Some(7.0));
            assert_eq!(red, [16.0], "stock {stock}: named once, where it was left: {near:?}");
            assert!(near.iter().all(|&d| d > 6.0), "stock {stock}: all three keep off it: {near:?}");
        }
    }

    /// A level that can't be worked out is named in red, and the ones over and under it are still cut.
    /// It was the whole toolpath: nothing was cut at all.
    #[test]
    fn a_level_that_cannot_be_worked_out_costs_only_that_level() {
        let body = solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, 0.0)).unwrap();
        let part = solidcraft_cam_surface::Part3d::read(&[body.record()], &solidcraft_cam_surface::Frame::IDENTITY).unwrap();
        let tool = flat_tool(10.0);
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let (s, area) = (bar_settings(), [block([-31.0, -26.0], [31.0, 26.0])]);
        let kernel = solidcraft_kernel::backend::Solidcore;
        let made = |refused: Option<f64>| {
            LEVEL_REFUSED.set(refused);
            let stop = solidcraft_cam_surface::Stop::NEVER;
            let outside = Outside { stock: &Bar, standing: None, fixtures: None, past_boundary: true };
            let got = rough_with(&kernel, &part, &stack, cutter, &area, &s, &feeds(), None, stop, None, None, Some(outside), &Kept::alone()).unwrap();
            LEVEL_REFUSED.set(None);
            let cut = [16.0, 12.0, 8.0]
                .map(|z| got.moves.iter().filter(|m| m.role == solidcraft_cam_model::MoveRole::Cut && (m.to[2] - z).abs() < 1e-6).count() > 5);
            let red: Vec<f64> = got.findings.iter().filter(|f| f.kind == FindingKind::Unreached).map(|f| f.at[2]).collect();
            let why = |f: &&Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with(LEVEL_NOT_WORKED_OUT));
            (cut, red, got.findings.iter().filter(why).count())
        };
        assert_eq!(made(None), ([true; 3], vec![], 0));
        assert_eq!(made(Some(12.0)), ([true, false, true], vec![12.0], 1));
    }

    /// A level that only the coarsest outline clears leaves a tolerance more on the walls. Said where the shank of a
    /// level under it goes by, and not where the flutes of one between took it.
    #[test]
    fn a_level_cut_coarser_is_said_where_a_shank_goes_by_it() {
        let solid = |a: [f64; 3], b: [f64; 3]| solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])).unwrap();
        let body = [solid([-50.0, -50.0, -5.0], [50.0, 50.0, 0.0]), solid([-10.0, -10.0, -5.0], [10.0, 10.0, 20.0])];
        let records: Vec<_> = body.iter().map(|b| b.record()).collect();
        let part = solidcraft_cam_surface::Part3d::read(&records, &solidcraft_cam_surface::Frame::IDENTITY).unwrap();
        let area = [block([-31.0, -26.0], [31.0, 26.0])];
        let kernel = solidcraft_kernel::backend::Solidcore;
        let made = |only: Option<f64>, flutes: f64| {
            let tool = Tool { flute_length: flutes, shoulder_length: flutes, ..flat_tool(10.0) };
            let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
            let s = Rough3d { flutes, ..bar_settings() };
            ONLY_COARSE.set(only);
            let stop = solidcraft_cam_surface::Stop::NEVER;
            let outside = Outside { stock: &Bar, standing: None, fixtures: None, past_boundary: true };
            let got = rough_with(&kernel, &part, &stack, cutter, &area, &s, &feeds(), None, stop, None, None, Some(outside), &Kept::alone()).unwrap();
            ONLY_COARSE.set(None);
            let said = got.findings.iter().filter_map(|f| match &f.kind {
                FindingKind::Note { text, lengths } if text == MAY_RUB_NOTE => lengths.first().copied(),
                _ => None,
            });
            said.collect::<Vec<f64>>()
        };
        // Levels at 16, 12 and 8 in stock 20 high.
        assert!(made(None, 6.0).is_empty());
        assert_eq!(made(Some(16.0), 6.0), [12.0], "the shank starts at 18 there, and 16 to 20 stands thicker");
        assert!(made(Some(16.0), 9.0).is_empty(), "the flutes at 12 took it");
        assert!(made(Some(8.0), 6.0).is_empty(), "nothing goes by it");
    }
}
