//! 3D adaptive roughing (George, 2026-12-05: "3D adaptive roughing first"): the part is sliced at
//! levels a stepdown apart, and each level is cleared with the 2D adaptive clearing
//! ([`crate::adaptive::clear_level`]) inside the region where the whole tool, holder included,
//! may stand at that height ([`waterline::level`]), held off the part by its stock to leave.
//!
//! Every level's area is proved on the exact faces with the tool grown by a margin, so each move
//! the clearing makes in it stands at least that margin off the part; a level's area lies inside
//! the one above it, so its entry from the level above is clear too. Links rise above the whole
//! part. A level open to the side is entered from the air beside the stock ([`Outside`]). Every
//! level's moves, with the link into it, are proved again ([`verify`]) before they are
//! kept: an avoided face is a hard rule (George, 2026-12-06). A level that can't be cleared, or
//! whose moves fail that proof, is left out and named as a finding; the rest is still made.

use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind};
use solidcraft_cam_surface::{Stack, SurfaceError, search::Surface, verify::verify, waterline};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;

use crate::adaptive::{Area, Cleared, Entry, FrontStyle, Kept, clear_level_kept, spreader};
use crate::link::TOL_LINK;
use solidcraft_math::prelude::*;

use crate::fixtures::{FIXTURE_SECTION_TOL, Fixtures, avoid_of};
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
fn wall_skin_allowed(own: f64, spread: f64) -> f64 {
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
    let n = ((top - bottom) / stepdown).ceil();
    if !(n <= MAX_LEVELS as f64) {
        return Err(ToolpathError::TooManyPasses.into());
    }
    let n = (n as usize).max(1);
    // Within a micron of the bottom, the last level is the bottom itself.
    Ok((1..=n).map(|k| if k == n { bottom } else { top - stepdown * k as f64 }).filter(|z| *z >= bottom).collect())
}

/// Material a step-up level leaves when thinner than this many tolerances on each side: two
/// levels' fitted outlines of one wall differ by up to about three tolerances, and a lap round
/// every wall at every step-up level would cut nothing.
const STEP_SLIVER: f64 = 2.0;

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
    if why.is_empty() {
        why.push("no level between the top and the bottom had anything to cut".to_string());
    }
    format!("Nothing was cut between {{}} and {{}}: {}. Check the boundary, the stock to leave and the top and bottom heights.", why.join("; "))
}

/// How far above a flat (its stock to leave included) its level stands, in tolerances: a level's
/// area is worked out for the tool widened by half a tolerance and the fit's slack (one more),
/// lowered as much, so at this height the tool may stand over the whole flat.
const FLAT_ABOVE: f64 = 2.0;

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

/// The note where flats are off and the levels leave stock standing on a flat face.
pub const FLOOR_LEFT_NOTE: &str =
    "Find flats is off: up to {} of stock stays on the flat face at height {}, between two levels. Turn Find flats on, or set a level there";

/// The flat face the levels `zs` (top down) leave the most stock on, over what was asked and
/// what a level just off it leaves, and how much: the lowest level above it is the last that can
/// cut over it. `None` where no floor under the top is left with any.
fn left_on_floors(zs: &[f64], s: &Rough3d) -> Option<(f64, f64)> {
    let mut worst: Option<(f64, f64)> = None;
    for &[floor, asked] in &s.floors {
        if !(floor < s.top && floor >= s.bottom - 1e-6) {
            continue;
        }
        let lowest = zs.iter().copied().filter(|z| *z >= floor - 1e-6).fold(s.top, f64::min);
        let left = lowest - asked;
        if left > (FLAT_ABOVE + 1.0) * s.tolerance && worst.is_none_or(|w| left > w.1) {
            worst = Some((floor, left));
        }
    }
    worst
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

/// Why a level cut nothing without a finding of its own: said once for the toolpath when no level
/// cut anything (George's go-through rule: an empty toolpath must say why).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quiet {
    /// Rest roughing: the earlier operations left nothing this tool can reach here.
    NoMaterial,
    /// The tool, with its stock to leave, has no room to stand at this height.
    NoRoom,
    /// Where the tool has room is outside the boundary.
    OutsideBoundary,
    /// Everything there was to cut stands within a fixture's avoid distance.
    UnderFixture,
}

/// A level that was cut, and the stock it left standing within its reach ([`Cleared::uncut`]).
type Floor = (f64, Vec<Region2>);

/// Less of the foot than this, mm (.002 in), is not worth a line.
const SHANK_ON_FOOT_LEAST: f64 = 0.05;

/// Said where the shank runs through what the tool's rounded corner leaves at the foot of the level
/// above.
pub const SHANK_ON_FOOT_NOTE: &str = "The corner radius leaves a foot of stock along the walls at each depth, and the shank just over the flutes rubs up to {} of it at the next depth, moves between cuts along a wall too, so those run at the cutting feed. A stepdown of {} or less keeps the shank over it";

/// The note for levels whose stepdown is about as deep as `tool`'s flutes are long, so its body runs
/// through that foot at the next level: how much of its height, and
/// [`solidcraft_cam_model::Tool::stepdown_over_foot`]. `None` where it
/// stays clear, or there is no level below another.
pub fn shank_on_foot(tool: &solidcraft_cam_model::Tool, levels: &[f64]) -> Option<FindingKind> {
    let step = levels.windows(2).filter_map(|w| Some(w.first()? - w.last()?)).fold(0.0, f64::max);
    let most = tool.stepdown_over_foot()?;
    (step > most + SHANK_ON_FOOT_LEAST).then(|| FindingKind::note(SHANK_ON_FOOT_NOTE, &[step - most, most]))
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
        let light = if matches!(m.role, solidcraft_cam_model::MoveRole::Cut) { crate::adaptive::FEED_UP_MAX } else { 1.0 };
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

/// The XY box of the regions (arcs by their whole circle).
pub(crate) fn extent_of(regions: &[Region2]) -> Option<([f64; 2], [f64; 2])> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut add = |x: f64, y: f64, r: f64| {
        lo = [lo[0].min(x - r), lo[1].min(y - r)];
        hi = [hi[0].max(x + r), hi[1].max(y + r)];
    };
    for reg in regions {
        for lp in reg.loops() {
            for s in &lp.segs {
                match s {
                    Seg2::Line { a, b } => {
                        add(a.x, a.y, 0.0);
                        add(b.x, b.y, 0.0);
                    }
                    Seg2::Arc { center, radius, .. } => add(center.x, center.y, *radius),
                    _ => return None,
                }
            }
        }
    }
    (lo[0] <= hi[0] && lo[1] <= hi[1] && lo.iter().chain(&hi).all(|v| v.is_finite())).then_some((lo, hi))
}

/// One level's answer, for [`rough_spread`]'s spreader to carry between threads.
pub struct LevelDone(Result<LevelOut, Rough3dError>);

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
    /// Why the level cut nothing, when it did not and nothing went wrong.
    quiet: Option<Quiet>,
    /// A step-up level no outline could clear: a point of it, for a flat to be named by.
    missed: Option<[f64; 3]>,
    /// Where the tool's center really went: air from above down to the level's height, which a
    /// step-up level above it comes down into. What is not in it stands. `None`: not known.
    went: Option<Vec<Region2>>,
}

/// A space between two levels, with the step-up levels to cut in it ([`Job::gap`]).
struct Space<'a> {
    /// The height the tool comes down from: the nearest cleared level above, or the stock's top.
    high: f64,
    /// The area the level at the bottom of the space cleared, if it cleared any.
    seed: Option<&'a [Region2]>,
    /// The heights from the bottom up, and whether each stands just above a flat.
    heights: Vec<(f64, bool)>,
    /// The levels cut, and the stock each left standing.
    floors: &'a [Floor],
}

/// Runs `job(0..n)` and gives the answers in order (`None` for a job that was lost), perhaps on
/// several threads at once. The jobs call the kernel, so the threads must be the kernel's own
/// (`solidcraft_kernel::map_on_threads`), never plain ones.
pub type Spread<'a> = &'a dyn Fn(usize, &(dyn Fn(usize) -> LevelDone + Sync)) -> Vec<Option<LevelDone>>;

/// 3D adaptive roughing of `part` with `stack` (the tool and its stock to leave, groups included)
/// inside `boundary` (regions the tool's centre may be in, in the toolpath frame's XY).
///
/// `remaining`: the material the operations before left (rest roughing), or `None` to clear
/// everything inside the stock. With it, each level clears only where the cutter could touch
/// that material ([`crate::remaining::to_clear`]) and measures engagement against it; levels
/// above its top are skipped. It never turns a feed into a rapid or keeps the tool down.
///
/// `surface_stop` ends it at the next level or search once its flag is set, and is told the
/// fraction of the levels done.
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
    rough_spread(kernel, part, stack, cutter, boundary, s, feeds, remaining, surface_stop, None)
}

/// [`rough`], with the levels worked out at the same time where `spread` runs its jobs on
/// several threads (George, 2026-12-07: a 10 x 8 in plate took minutes, one level after another
/// on one core). The answer is the same moves and findings as [`rough`] gives.
///
/// A level needs two things from the levels above it: the height its entry comes down from, and
/// (rest roughing) the height its band is read up to. Both are almost always the level above, so
/// every level is worked out at once on that guess, each proved on its own; they are then joined
/// in order, the link into each proved from where the tool really is. From the first level whose
/// guess was wrong (a level above it was skipped or left), the rest are worked out again from
/// what is now known.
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
) -> Result<Roughed, Rough3dError> {
    rough_among(kernel, part, stack, cutter, boundary, s, feeds, remaining, None, surface_stop, spread)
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
    /// Whether the tool's center may go past the boundary to come in from beside the stock. Not
    /// past a region the person drew: it holds the tool's center, and a level comes in from the
    /// side only where the region itself reaches the air.
    pub past_boundary: bool,
}

/// How far beside what a rest level cuts the open air is joined to it, in cutter radii: room to
/// come down and to end a pass in. (At 2 the passes over a round blank's corners ended short and left
/// strips for a second lap.)
const AIR_BESIDE: f64 = 2.5;

/// The name the red warning gives when none of the setup's fixtures was checked.
pub const NO_WORKHOLDING: &str = "workholding";

/// [`rough_spread`] among the setup's `fixtures`: every level's area, and the column the tool
/// comes down through into it, keeps each tool part its radius plus the fixtures' radial avoid
/// distance off every fixture from the axial avoid distance under its tip up to the retract
/// height (George, 2026-12-16: fixtures avoided by default by the setup's avoid distances). The
/// links cross at `s.retract_height`, which the caller raises over the fixtures.
#[allow(clippy::too_many_arguments)]
pub fn rough_among<K: Regions + Sync>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    fixtures: Option<&(dyn Fixtures + Sync)>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
    spread: Option<Spread<'_>>,
) -> Result<Roughed, Rough3dError> {
    rough_outside(kernel, part, stack, cutter, boundary, s, feeds, remaining, fixtures, surface_stop, spread, None)
}

/// [`rough_among`], entering each level from outside the stock where it is open to the side (see
/// [`Outside`]); a level or piece with no air beside it is entered by the helix as before. The
/// setup's `fixtures` are kept out of on the way down too. None of them checked: entered from
/// outside anyway, with one red warning. No vise or fixture in the setup: nothing is said (George's
/// card, 2026-12-25: "No line at all").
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
    fixtures: Option<&(dyn Fixtures + Sync)>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
    spread: Option<Spread<'_>>,
    outside: Option<Outside<'_>>,
) -> Result<Roughed, Rough3dError> {
    let mut got = rough_with(kernel, part, stack, cutter, boundary, s, feeds, remaining, fixtures, surface_stop, spread, outside, &Kept::default())?;
    // Down through what the levels above really cut, at the link feed.
    let stop = match surface_stop.flag() {
        Some(f) => Stop::on(f),
        None => Stop::NEVER,
    };
    let corner = stack.pieces.iter().filter(|p| p.part == solidcraft_cam_surface::Part::Flutes).map(|p| p.radius - p.flat).fold(0.0, f64::max);
    crate::landing::land_fast(&mut got.moves, cutter.radius, corner, feeds.plunge, feeds.link, stop)?;
    // Entered by a ramp or a helix, the tool never comes straight down into stock on purpose.
    if s.ramp_angle.is_some() {
        let known = remaining.or(outside.map(|o| o.standing.unwrap_or(o.stock)));
        let top = known.and_then(Remaining::top).unwrap_or(s.top);
        let standing = |z: f64| known.and_then(|r| section_of(r, z.min(top), top, s.tolerance).ok());
        let skin = known.map_or(0.0, Remaining::floor_skin);
        if let Some(hit) = crate::landing::into_stock(&got.moves, cutter.radius, top, skin, &standing, stop)? {
            got.findings.insert(0, Finding { at: hit.at, kind: FindingKind::StraightIntoStock { depth: hit.depth } });
        }
    }
    Ok(got)
}

/// [`rough_outside`], with where the levels share their passes.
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
    fixtures: Option<&(dyn Fixtures + Sync)>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
    spread: Option<Spread<'_>>,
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
    let zs = off_floors(levels(s.top, s.bottom, s.stepdown)?, &s.floors, s);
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
    let job = Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, fixtures, outside, extent, outlines: &outlines, kept };
    if let (None, Some(spread)) = (remaining, spread) {
        job.read_ahead(&zs, spread, flag);
    }

    let mut out = Roughed::default();
    let mut from = s.top;
    // The last level done (cleared, or with nothing to cut): a level reads the material left from
    // its height up to there, so a ledge left between two levels is cleared, and measured, at the
    // lower one, and so is what a level that could not be cleared left.
    let mut done_at: Option<f64> = None;
    // What each level cleared, for the step-up levels above it.
    let mut areas: Vec<(f64, Vec<Region2>)> = Vec::new();
    // The levels cut, from the top down, and the stock each left standing.
    let mut floors: Vec<Floor> = Vec::new();
    // Why levels cut nothing, for the note when none cut anything.
    let mut quiet: Vec<Quiet> = Vec::new();
    // With step-up levels, the levels take the first half of the bar.
    let count = if fine.is_some() || !flats.is_empty() { 2 * zs.len().max(1) } else { zs.len().max(1) };
    let mut keep = |o: LevelOut, z: f64, out: &mut Roughed, from: &mut f64, done_at: &mut Option<f64>, floors: &mut Vec<Floor>| {
        quiet.extend(o.quiet);
        if o.cut
            && let Some(went) = o.went
        {
            areas.push((z, went));
        }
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
    let mut k = 0;
    while k < zs.len() {
        stop.check()?;
        surface_stop.report(k as f64 / count as f64);
        let Some(spread) = spread.filter(|_| zs.len() - k > 1) else {
            // One after another, each from where the tool is.
            let z = zs[k];
            let start = out.moves.last().map(|m| m.to);
            let o = job.level(z, from, done_at, Some(start), surface_stop, None)?;
            let o = job.down_from_floor(o, z, from, done_at, start, &floors, surface_stop)?;
            keep(o, z, &mut out, &mut from, &mut done_at, &mut floors);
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
        let real = (from, done_at);
        let guess = move |j: usize| -> (f64, Option<f64>) {
            if j == k0 {
                return real;
            }
            match last {
                Went::Cut => (zs[j - 1], Some(zs[j - 1])),
                Went::NothingToCut => (real.0, Some(zs[j - 1])),
                Went::Left => real,
            }
        };
        let jobs: Vec<(usize, (f64, Option<f64>))> =
            (k0..zs.len()).map(|j| (j, guess(j))).filter(|(j, g)| held.get(*j).is_none_or(|h| h.iter().all(|(on, _)| on != g))).collect();
        let made = spread(jobs.len(), &|i| {
            let Some(&(j, (from, done_at))) = jobs.get(i) else {
                return LevelDone(Err(ToolpathError::NoGeometry.into()));
            };
            let quiet = match flag {
                Some(f) => solidcraft_cam_surface::Stop::on(f),
                None => solidcraft_cam_surface::Stop::NEVER,
            };
            LevelDone(job.level(zs[j], from, done_at, None, quiet, None))
        });
        for (&(j, on), got) in jobs.iter().zip(made) {
            if let Some(h) = held.get_mut(j) {
                h.push((on, got));
            }
        }
        for j in k0..zs.len() {
            let z = zs[j];
            let Some(at) = held.get(j).and_then(|h| h.iter().position(|(on, _)| *on == (from, done_at))) else {
                break;
            };
            stop.check()?;
            let mut o = match held[j].swap_remove(at).1 {
                Some(LevelDone(o)) => o?,
                // A job that was lost is done here.
                None => job.level(z, from, done_at, Some(out.moves.last().map(|m| m.to)), surface_stop, None)?,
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
                    Err(SurfaceError::Unsafe { .. }) => o = job.level(z, from, done_at, Some(start), surface_stop, None)?,
                    Err(e) => return Err(e.into()),
                }
            }
            o = job.down_from_floor(o, z, from, done_at, start, &floors, surface_stop)?;
            last = if o.cut {
                Went::Cut
            } else if o.done {
                Went::NothingToCut
            } else {
                Went::Left
            };
            keep(o, z, &mut out, &mut from, &mut done_at, &mut floors);
            k = j + 1;
            surface_stop.report(k as f64 / count as f64);
        }
    }
    if fine.is_some() || !flats.is_empty() {
        job.step_up(&zs, &areas, &floors, fine.unwrap_or(f64::INFINITY), &flats, &mut out, surface_stop, spread)?;
    }
    surface_stop.report(1.0);
    if !out.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }))
        && !out.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached))
    {
        out.findings.push(Finding { at: [0.0, 0.0, s.bottom], kind: FindingKind::note(nothing_cut(&quiet, zs.len()), &[s.top, s.bottom]) });
    }
    if s.flats.is_empty()
        && let Some((floor, left)) = left_on_floors(&zs, s)
    {
        out.findings.push(Finding { at: [0.0, 0.0, floor], kind: FindingKind::note(FLOOR_LEFT_NOTE, &[left, floor]) });
    }
    // One FixtureBlocked and one FixtureUnchecked per fixture, the first level's (levels may be made at once), and the
    // wall-skin note once for the toolpath, the highest level's. So is the coarse-cells note, with the
    // sizes of the coarsest level.
    let mut named: Vec<String> = Vec::new();
    let mut unchecked: Vec<String> = Vec::new();
    let mut skin_said = false;
    let mut coarsest = coarsest_said(&out.findings);
    out.findings.retain_mut(|f| match &mut f.kind {
        FindingKind::FixtureBlocked { fixture, .. } if named.contains(fixture) => false,
        FindingKind::FixtureBlocked { fixture, .. } => {
            named.push(fixture.clone());
            true
        }
        FindingKind::FixtureUnchecked { fixture, .. } if unchecked.contains(fixture) => false,
        FindingKind::FixtureUnchecked { fixture, .. } => {
            unchecked.push(fixture.clone());
            true
        }
        FindingKind::Note { text, .. } if text == WALL_SKIN_NOTE => !std::mem::replace(&mut skin_said, true),
        FindingKind::Note { text, lengths } if text == COARSE_NOTE => coarsest.take().map(|most| *lengths = most).is_some(),
        _ => true,
    });
    Ok(out)
}

/// The lengths of the [`COARSE_NOTE`] with the largest ones, `None` where none was said.
fn coarsest_said(findings: &[Finding]) -> Option<Vec<f64>> {
    let said = findings.iter().filter_map(|f| match &f.kind {
        FindingKind::Note { text, lengths } if text == COARSE_NOTE => Some(lengths),
        _ => None,
    });
    said.max_by(|a, b| a.iter().sum::<f64>().total_cmp(&b.iter().sum())).cloned()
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

/// `area` (tool centres at `z`) less every fixture's cover: for each tool part, the fixtures from
/// the axial avoid distance under it up to `retract` (and their own top), grown by its radius
/// plus the radial avoid distance. A point outside is clear for the whole column from `z` up to
/// the retract height. No fixture named, or none standing that low: `area` as it is. Each fixture
/// that takes some of the area away is named by a [`FindingKind::FixtureBlocked`] at a point it
/// took (length 0: an area, not a path); the roughing keeps one per fixture.
fn keep_off_fixtures<K: Regions>(
    kernel: &K,
    fixtures: &(dyn Fixtures + Sync),
    stack: &Stack,
    area: Vec<Region2>,
    z: f64,
    retract: f64,
    findings: &mut Vec<Finding>,
) -> Result<Vec<Region2>, ToolpathError> {
    if fixtures.names().is_empty() || area.is_empty() {
        return Ok(area);
    }
    let Some(ftop) = fixtures.top().filter(|t| t.is_finite()) else { return Ok(area) };
    let avoid = avoid_of(fixtures);
    // One cover per fixture, so a finding can name the one that took the area.
    let mut covers: Vec<(String, Vec<Region2>)> = Vec::new();
    for p in &stack.pieces {
        let low = z + p.lift - avoid.axial;
        if low >= ftop {
            continue;
        }
        for (name, region) in fixtures.section(low, ftop.max(retract), FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)? {
            let grown = offset_regions(kernel, &[region], p.radius + avoid.radial)?;
            match covers.iter_mut().find(|(n, _)| *n == name) {
                Some((_, c)) => {
                    *c = kernel.region_boolean(c, &grown, BoolOp::Union, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?
                }
                None => covers.push((name, grown)),
            }
        }
    }
    let mut area = area;
    for (name, cover) in covers {
        if area.is_empty() {
            break;
        }
        let taken = kernel.region_boolean(&area, &cover, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
        if taken.is_empty() {
            continue;
        }
        if let Some(q) = taken.first().and_then(|r| r.outer.segs.first()).map(|g| g.start()) {
            findings.push(Finding { at: [q.x, q.y, z], kind: FindingKind::FixtureBlocked { fixture: name, length: 0.0 } });
        }
        area = kernel.region_boolean(&area, &cover, BoolOp::Cut, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    }
    Ok(area)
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

/// The area of `regions` (mm2).
fn area_of(regions: &[Region2]) -> f64 {
    use solidcraft_math::Region2Geom;
    regions.iter().map(|r| r.area()).sum()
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

/// What is said when a level comes in from the side and none of the setup's fixtures was checked.
fn sides_unchecked() -> FindingKind {
    let reason = "it comes down beside the stock to cut in from the side, and those entries were not checked against a vise or fixture: make sure those sides are clear";
    FindingKind::FixtureUnchecked { fixture: NO_WORKHOLDING.to_string(), reason: reason.to_string() }
}

/// What [`Job::air`] needs that does not change with the outline tried ([`Job::beside`]).
struct Beside {
    /// What the tool must stay out of on its way down: the stock grown by each part's own radius.
    cover: Vec<Region2>,
    /// The level's bounds grown by the reach, clear of the fixtures, less where the tool would
    /// cut stock the bounds keep.
    near: Vec<Region2>,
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
    fixtures: Option<&'a (dyn Fixtures + Sync)>,
    outside: Option<Outside<'a>>,
    extent: ([f64; 2], [f64; 2]),
    outlines: &'a Outlines,
    kept: &'a Kept,
}

impl<K: Regions + Sync> Job<'_, K> {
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
        let zs = levels(s.top, s.bottom, s.stepdown).map(|zs| off_floors(zs, &s.floors, s)).unwrap_or_default();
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
        // Every move in a level's area stands at least `margin` off the part, so the last check, which
        // resolves to a quarter of the tolerance, can prove it.
        let margin = 0.5 * self.s.tolerance;
        let cell = waterline::cell_for(lo, hi, self.s.tolerance.max(waterline::MIN_SEGMENT));
        let grown = self.stack.widened(margin + slack);
        let cells = (hi[0] - lo[0]) / cell * ((hi[1] - lo[1]) / cell);
        let read = || waterline::level_quick(self.part, &grown, z - margin - slack, lo, hi, cell, self.s.tolerance, surface_stop);
        Ok(self.outlines.keep(key, self.outlines.read(cells, read)?))
    }

    /// Reads the outlines at `zs` (from the top down) ahead, only as many as it takes to know
    /// them all: the two ends, then the middle of every stretch whose ends differ. Beside
    /// straight walls most heights have the outline of the one above (George's 30 in part,
    /// 2026-12-23: 218 heights, a handful of outlines). What fails here fails again, and is
    /// said, at its own level; the answers handed back by `spread` are not read.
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
            spread(ends.len(), &|i| {
                if let (Some(&k), Some(slot)) = (ends.get(i), got.get(i))
                    && let Ok(mut slot) = slot.lock()
                {
                    *slot = read(k);
                }
                LevelDone(Err(ToolpathError::NoGeometry.into()))
            });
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

    /// What [`Job::air`] works from that is the same for every outline tried at a level: what the
    /// tool must stay out of on its way down beside the stock, and the reach round the level's
    /// bounds. `None`: the stock has no top (no air beside this level).
    fn beside(&self, o: Outside<'_>, bounds: &[Region2], z: f64, retract: f64) -> Result<Option<Beside>, ToolpathError> {
        let (kernel, tol, reach) = (self.kernel, self.s.tolerance, self.beside_reach());
        let Some(top) = o.stock.top() else { return Ok(None) };
        let mut cover: Vec<Region2> = Vec::new();
        for p in &self.stack.pieces {
            let low = z + p.lift;
            if low >= top {
                continue;
            }
            let section = section_of(o.stock, low, top, tol)?;
            // (Its outline's stair steps are fitted, a hair of growth more than making up for it.)
            let grown = smoothed(crate::remaining::grown(kernel, &section, p.radius + TOL_LINK + 2.0 * SMOOTH_SAG)?, tol);
            if !grown.is_empty() {
                cover = if cover.is_empty() { grown } else { crate::remaining::combine(kernel, &cover, &grown, BoolOp::Union)? };
            }
        }
        let near = if o.past_boundary {
            self.past(&section_of(o.stock, z.min(top), top, tol)?, bounds, reach)?
        } else if self.remaining.is_some() {
            // `bounds` is what is left to cut: a drilled hole in it is not in it, though the tool
            // may come down there. Not past the drawn boundary.
            crate::remaining::meet(kernel, &crate::remaining::grown(kernel, bounds, reach)?, self.boundary)?
        } else {
            bounds.to_vec()
        };
        // Never into a fixture, on the way down or cutting in: named only where one takes some of
        // the level's own area.
        let near = match self.fixtures {
            Some(f) => keep_off_fixtures(kernel, f, self.stack, near, z, retract, &mut Vec::new())?,
            None => near,
        };
        Ok(Some(Beside { cover, near }))
    }

    /// The air at level `z` the tool may come straight down into from the retract height, and the
    /// area it joins: `area` united with the air within reach of the level's bounds (only pieces
    /// that touch the area, so no piece of air alone is cleared), each piece of the air outside
    /// the stock, and every checked fixture, for every part of the tool over the height it stands
    /// at, and inside `here` (the tool clear of the part at this height). `None`: no air beside
    /// this level.
    #[allow(clippy::type_complexity)]
    fn air(
        &self,
        beside: &Beside,
        area: &[Region2],
        here: &[Region2],
        stop: Stop<'_>,
    ) -> Result<Option<(Vec<Region2>, Vec<Region2>)>, ToolpathError> {
        let kernel = self.kernel;
        let Beside { cover, near } = beside;
        // The air within reach of the boundary, clear of the part at this height.
        let mut near = crate::remaining::meet(kernel, near, here)?;
        // Rest roughing joins the air beside what is cut, with room to come down there, not all of
        // it: round a blank close to the part, the passes went all the way round it for a little
        // stock in one place (George, 2026-12-24).
        let gaps = self.remaining.map(|r| {
            let flutes = self.stack.pieces.iter().filter(|p| p.part == solidcraft_cam_surface::Part::Flutes).map(|p| p.radius).fold(0.0, f64::max);
            let (own, spread) = (r.wall_skin(), r.section_spread(self.s.tolerance));
            let allowed = wall_skin_allowed(own, spread);
            (allowed + (flutes - self.cutter.radius).max(0.0) + TOL_LINK + self.s.tolerance + ENTRY_JOIN, own + spread, allowed)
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
            crate::remaining::combine(kernel, &air, &strip, BoolOp::Union)?
        } else {
            near
        };
        stop.check()?;
        let joined = crate::remaining::combine(kernel, area, &open, BoolOp::Union)?;
        stop.check()?;
        // Keep the pieces that hold some of the area: a piece of air alone has nothing to cut. Each
        // region of the area, and of the air, went whole into one piece, so one point of it tells
        // which. (On a 40 in bar with a stepped stock the shared shape itself took minutes a level.)
        let mut holds = vec![false; joined.len()];
        for k in area.iter().filter_map(|a| piece_with(&joined, a)) {
            holds[k] = true;
        }
        let air: Vec<Region2> = air.into_iter().filter(|a| piece_with(&joined, a).is_some_and(|k| holds[k])).collect();
        let kept: Vec<Region2> = joined.into_iter().zip(holds).filter_map(|(piece, held)| held.then_some(piece)).collect();
        if air.is_empty() || kept.is_empty() {
            return Ok(None);
        }
        Ok(Some((kept, air)))
    }

    /// `bounds` grown by `reach`, where the tool's center may go past them with `kept` the stock
    /// standing at the level: there it may only touch stock the cutter clears from inside the
    /// bounds anyway. (The whole reach let in cut a boundary well inside a plate a cutter diameter
    /// past its edge at every depth: row 215 of the SurfCAM comparison, 2026-12-23.)
    fn past(&self, kept: &[Region2], bounds: &[Region2], reach: f64) -> Result<Vec<Region2>, ToolpathError> {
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

    /// The level at `z`, its entry coming down from `from`, its rest band read up to `band_top`.
    /// `start`: where the tool is before it (`Some(None)`: nowhere yet), the link from there
    /// proved with the level; `None` when that is not known yet, and the link is proved later.
    /// `seed`: a step-up level, coming down into what the level below cleared.
    #[allow(clippy::too_many_arguments)]
    fn level(
        &self,
        z: f64,
        from: f64,
        band_top: Option<f64>,
        start: Option<Option<[f64; 3]>>,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
        seed: Option<&[Region2]>,
    ) -> Result<LevelOut, Rough3dError> {
        let Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, fixtures, outside, kept, .. } = *self;
        let stop = match surface_stop.flag() {
            Some(f) => Stop::on(f),
            None => Stop::NEVER,
        };
        stop.check()?;
        let mut out = LevelOut::default();
        // The level's outline is fitted with lines and arcs that may take in up to `slack` past it,
        // so it is worked out for the tool widened by that as well: any point within `slack` of a
        // proved one is still half the tolerance off the part. The kernel's fronts refuse some outlines; a
        // coarser fit, on an outline worked out for a tool widened by more, is then tried.
        let slacks = [s.tolerance, 2.0 * s.tolerance];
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
        let (rest, material) = match remaining {
            None => (None, None),
            Some(r) => {
                let Some(top) = r.top() else {
                    out.nothing = true;
                    out.quiet = Some(Quiet::NoMaterial);
                    return Ok(out);
                };
                if z > top + s.tolerance {
                    out.done = true;
                    out.quiet = Some(Quiet::NoMaterial);
                    return Ok(out);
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
                // A wall an earlier tool cut shows a skin beside it too, joined to the part's own
                // body in the section. So the cutter counts as reaching material only where it
                // overlaps the section by more than that skin: the area to clear is the section
                // grown by the radius less the skin. Only what is cleared is chosen this way; the
                // engagement, the air beside the stock, every link and every entry still read
                // the whole section and stock. It can only make the level cut less, and leaves at
                // most the skin on a wall. A cutter hardly wider than the skin keeps its radius.
                let (wall, spread) = (r.wall_skin(), r.section_spread(s.tolerance));
                for (name, value) in [("stock wall skin", wall), ("stock section spread", spread)] {
                    if !(value.is_finite() && value >= 0.0) {
                        return Err(ToolpathError::Parameter { name, value }.into());
                    }
                }
                let wall = wall_skin_allowed(wall, spread);
                let reach = if wall > 0.0 && cutter.radius > wall + MIN_OVER_WALL_SKIN { cutter.radius - wall } else { cutter.radius };
                let rest = to_clear(kernel, boundary, &section, reach)?;
                // What the whole radius would have reached, for the note below.
                if reach < cutter.radius {
                    skinned = Some((
                        wall,
                        crate::remaining::grown_quick(&section, cutter.radius).and_then(|g| crate::remaining::meet(kernel, boundary, &g).ok()),
                    ));
                }
                if rest.is_empty() {
                    out.done = true;
                    out.quiet = Some(Quiet::NoMaterial);
                    return Ok(out);
                }
                (Some(rest), Some(section))
            }
        };
        let bounds = rest.as_deref().unwrap_or(boundary);
        // From outside, the room beside them too.
        let (at_lo, at_hi) = self.looked_at(bounds);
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
        // Worked out at the first outline that needs it, the same for the next.
        let mut beside: Option<Option<Beside>> = None;
        let mut left_at = None;
        let mut unsafe_at = None;
        // Where a piece was too tight to get into.
        let mut tight: Option<[f64; 2]> = None;
        for (k, &slack) in slacks.iter().enumerate() {
            let level = self.outline(z, slack, (at_lo, at_hi), surface_stop)?;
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
            let Ok(area) = crate::remaining::meet(kernel, &here, bounds) else { continue };
            // Said once (the levels' notes are joined) where the shortened reach left out a place
            // the whole radius would have had the tool cut: a place of the whole reach's area
            // farther than the skin from what is cleared here.
            if let Some((wall, whole)) = skinned.take() {
                let left_out = match whole.map(|w| crate::remaining::meet(kernel, &here, &w)) {
                    Some(Ok(all)) if area.is_empty() => area_of(&all) > WALL_SKIN_NOTE_AREA,
                    Some(Ok(all)) => match crate::remaining::grown_quick(&area, wall + WALL_SKIN_NOTE_EDGE)
                        .map(|near| crate::remaining::combine(kernel, &all, &near, BoolOp::Cut))
                    {
                        Some(Ok(left)) => area_of(&left) > WALL_SKIN_NOTE_AREA,
                        _ => area_of(&all) - area_of(&area) > WALL_SKIN_NOTE_AREA,
                    },
                    _ => true,
                };
                if left_out {
                    out.findings.push(Finding { at: [first[0], first[1], z], kind: FindingKind::note(WALL_SKIN_NOTE, &[wall]) });
                }
            }
            let outside_all = area.is_empty();
            // Never into a fixture, wherever the tool comes from (a jaw reaching over the
            // stock's edge, a clamp on top).
            let area = match fixtures {
                Some(f) => keep_off_fixtures(kernel, f, stack, area, z, retract, &mut out.findings)?,
                None => area,
            };
            if area.is_empty() {
                out.done = true;
                out.quiet = Some(if outside_all { Quiet::OutsideBoundary } else { Quiet::UnderFixture });
                break;
            }
            let full = area.clone();
            let mut standing = Vec::new();
            // A step-up level: it comes down into what the level below cleared (`seed`) and cuts only
            // what is left between them, out of reach of the one below (it cleared everything
            // within its own reach, from its height up).
            // From outside: the air beside the stock (clear of any fixture), joined to the area
            // where it touches it. Anything the kernel refuses here leaves the helix entry.
            let (area, air, material_here) = if let Some(seed) = seed {
                match self.step_left(&area, seed, material.as_deref()) {
                    Ok(Some(step)) => {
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
                    Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                    // A refused boolean: the coarser outline.
                    Err(_) => continue,
                }
            } else {
                let from_air = match outside {
                    Some(o) => {
                        let known = beside.get_or_insert_with(|| self.beside(o, bounds, z, retract).ok().flatten());
                        known.as_ref().and_then(|b| self.air(b, &area, &here, stop).ok().flatten())
                    }
                    None => None,
                };
                match from_air {
                    Some((joined, air)) => {
                        if let Some(f) = fixtures {
                            out.findings.extend(crate::fixtures::unchecked_findings(f, [first[0], first[1], z]));
                            if f.names().is_empty() && !f.unchecked().is_empty() {
                                out.findings.push(Finding { at: [first[0], first[1], z], kind: sides_unchecked() });
                            }
                        }
                        (joined, Some(air), material.clone())
                    }
                    None => (area, None, material.clone()),
                }
            };
            stop.check()?;
            match clear_level_kept(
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
                &|_| {},
                spreader(),
                air.as_deref(),
                kept,
            ) {
                Ok(Cleared { moves, findings, mut uncut, .. }) => {
                    uncut.append(&mut standing);
                    let moves = self.off_the_feet(moves, z, &here, &area, material_here.as_deref());
                    // Every move of the level is proved before it is kept (George: avoided faces
                    // are never touched). A level that fails is tried again with the coarser
                    // outline, then left and named, so the rest of the toolpath is still made.
                    match verify(part, stack, None, &moves, start.flatten(), s.tolerance, surface_stop) {
                        Ok(()) => {}
                        Err(SurfaceError::Unsafe { x, y, z: uz, .. }) => {
                            unsafe_at = Some([x, y, uz]);
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    }
                    out.moves = if self.foot_over(z) { slowed_by_walls(moves, &here, z, cutter.corner, feeds) } else { moves };
                    out.findings.extend(findings);
                    out.cut = true;
                    out.done = true;
                    // Where stock is left standing here (a pocket too small to get into), the
                    // step-up levels above may not come down as into cut floor: a 3/8 cutter went
                    // straight down .107 into the solid block over one (George's part 9,
                    // 2026-12-24). Refused, none of the level counts as cut.
                    out.went = if uncut.is_empty() { Some(full) } else { crate::remaining::combine(kernel, &full, &uncut, BoolOp::Cut).ok() };
                    out.uncut = uncut;
                    break;
                }
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(e @ ToolpathError::Parameter { .. }) => return Err(e.into()),
                // Too tight to get into: named there, not where the level's outline happens to start.
                Err(ToolpathError::NoEntry { x, y, .. }) => tight = Some([x, y]),
                // A kernel refusal or a piece too small: try a coarser outline.
                Err(_) => {}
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
                out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
            }
        }
        Ok(out)
    }

    /// What a step-up level at the height of `area` (its tool-centre area) has to cut, the level
    /// below having cleared `seed` (a tool-centre area too): the band of `area` outside the seed,
    /// where the tool reaches what the level below could not. Pieces of the band thinner than
    /// [`STEP_SLIVER`] tolerances on each side (on the average, twice their area over their
    /// edge's length) are left: they are only the two levels' fitted outlines differing on a
    /// wall. Gives the area to clear (the band's pieces kept, with the seed within a tool's width
    /// of them), the air
    /// in it the tool comes down into, and the material (the band grown by the tool's radius, a
    /// superset of what is left there, inside `material` when given), and the pieces left that are
    /// not beside what is cut (an opening a hair wider than the tool, that the level below could not
    /// get into either): stock stands there; `None` when nothing is left. Few booleans, none on grown outlines, which the kernel refuses most.
    #[allow(clippy::type_complexity)]
    fn step_left(&self, area: &[Region2], seed: &[Region2], material: Option<&[Region2]>) -> Result<Option<StepLeft>, ToolpathError> {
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
            edge > 0.0 && 2.0 * size / edge >= 2.0 * w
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
            o = self.level(z, from, band_top, Some(start), surface_stop, None)?;
        }
        Ok(o)
    }

    /// The step-up levels in `space`, from the bottom up, each coming down into the area the one
    /// below it cleared. Where the level at the bottom cleared nothing, a flat in the space is cut
    /// as a level is, and the ones above it go on from there. `start` as for [`Job::level`].
    fn gap(
        &self,
        space: &Space<'_>,
        start: Option<Option<[f64; 3]>>,
        surface_stop: solidcraft_cam_surface::Stop<'_>,
    ) -> Result<LevelOut, Rough3dError> {
        let high = space.high;
        let mut seed = space.seed.map(<[Region2]>::to_vec);
        let mut at = start;
        let mut out = LevelOut { done: true, ..LevelOut::default() };
        for &(z, flat) in &space.heights {
            if seed.is_none() && !flat {
                continue;
            }
            let mut o = self.level(z, high, Some(high), at, surface_stop, seed.as_deref())?;
            if seed.is_none() {
                o = self.down_from_floor(o, z, high, Some(high), at.flatten(), space.floors, surface_stop)?;
            }
            if o.cut {
                at = Some(o.moves.last().map(|m| m.to));
            }
            if o.done
                && let Some(a) = o.went
            {
                seed = Some(a);
            }
            out.moves.extend(o.moves);
            out.findings.extend(o.findings);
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
        floors: &[Floor],
        fine: f64,
        flats: &[f64],
        out: &mut Roughed,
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
            // The fine steps where the level above was cleared (the tool comes down to it in air).
            if seed.is_some() && above.is_none_or(|a| area_at(a).is_some()) {
                heights.extend(
                    step_heights(z, above.unwrap_or(self.s.top), fine)
                        .into_iter()
                        .filter(|h| !flats.iter().any(|f| (f - h).abs() <= self.s.tolerance))
                        .map(|h| (h, false)),
                );
            }
            if heights.is_empty() {
                continue;
            }
            heights.sort_by(|a, b| a.0.total_cmp(&b.0));
            // The tool comes down from the nearest cleared level above.
            let high = zs.iter().take(k).rev().copied().find(|&a| area_at(a).is_some()).unwrap_or(self.s.top);
            gaps.push(Space { high, seed, heights, floors });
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
        let keep = |o: LevelOut, out: &mut Roughed| {
            out.moves.extend(o.moves);
            out.findings.extend(o.findings);
        };
        let Some(spread) = spread else {
            for (i, space) in gaps.iter().enumerate() {
                stop.check()?;
                surface_stop.report(0.5 + 0.5 * i as f64 / n);
                let start = out.moves.last().map(|m| m.to);
                let o = self.gap(space, Some(start), surface_stop)?;
                keep(o, out);
            }
            return Ok(());
        };
        surface_stop.report(0.5);
        let made = spread(gaps.len(), &|i| {
            let quiet = flag.map_or(solidcraft_cam_surface::Stop::NEVER, solidcraft_cam_surface::Stop::on);
            LevelDone(gaps.get(i).map_or_else(|| Ok(LevelOut::default()), |space| self.gap(space, None, quiet)))
        });
        for (i, got) in made.into_iter().enumerate() {
            stop.check()?;
            let Some(space) = gaps.get(i) else { break };
            let start = out.moves.last().map(|m| m.to);
            let mut o = match got {
                Some(LevelDone(o)) => o?,
                None => self.gap(space, Some(start), surface_stop)?,
            };
            let first = o.moves.iter().position(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Section { .. }));
            if let (true, Some(at), Some(first)) = (o.cut, start, first) {
                match verify(self.part, self.stack, None, &o.moves[..=first], Some(at), self.s.tolerance, surface_stop) {
                    Ok(()) => {}
                    Err(SurfaceError::Unsafe { .. }) => o = self.gap(space, Some(start), surface_stop)?,
                    Err(e) => return Err(e.into()),
                }
            }
            keep(o, out);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vec2;

    fn block(lo: [f64; 2], hi: [f64; 2]) -> Region2 {
        let c = [[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]].map(|p| Vec2::new(p[0], p[1]));
        Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: Vec::new() }
    }

    /// Of the coarse-cells notes of several levels, the largest sizes are the ones said.
    #[test]
    fn the_coarsest_level_is_the_one_said() {
        let note = |text: &str, more: f64| Finding { at: [0.0; 3], kind: FindingKind::note(text, &[more, 2.0 * more]) };
        let findings = [note(COARSE_NOTE, 0.2), note(WALL_SKIN_NOTE, 9.0), note(COARSE_NOTE, 0.5), note(COARSE_NOTE, 0.3)];
        assert_eq!(coarsest_said(&findings), Some(vec![0.5, 1.0]));
        assert_eq!(coarsest_said(&findings[1..2]), None);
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

    /// Heights that share one set of passes make, move for move and note for note, what each makes
    /// on its own, also where a jaw beside the stock reaches only the lower ones: their air is
    /// another, so they share only among themselves (asked by Vera, 2026-12-23).
    #[test]
    fn heights_that_share_passes_cut_as_each_does_alone_beside_a_jaw() {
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
        let feeds = Feeds {
            spindle_rpm: 8000.0,
            cutting: 1000.0,
            plunge: 300.0,
            ramp: 500.0,
            coolant: Coolant::Flood,
            feed_plane: None,
            link: 3000.0,
            link_gap: 0.1,
            both_ways: false,
        };
        let s = Rough3d {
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
            floors: Vec::new(),
            body_over: None,
            foot_cut: None,
        };
        let area = [block([-31.0, -26.0], [31.0, 26.0])];
        let kernel = solidcraft_kernel::backend::Solidcore;
        let made = |jaw: f64, kept: &Kept| {
            let jaw = Jaw(jaw);
            let outside = Outside { stock: &Bar, standing: None, past_boundary: true };
            let stop = solidcraft_cam_surface::Stop::NEVER;
            rough_with(&kernel, &part, &stack, cutter, &area, &s, &feeds, None, Some(&jaw), stop, None, Some(outside), kept).unwrap()
        };
        // Under every level, up to between two of them, and over them all.
        for (jaw, sets) in [(-10.0, 1), (10.0, 2), (18.0, 1)] {
            let kept = Kept::default();
            let (shared, alone) = (made(jaw, &kept), made(jaw, &Kept::alone()));
            assert!(shared.moves.len() > 60);
            assert_eq!(shared.moves, alone.moves, "jaw up to {jaw}");
            assert_eq!(shared.findings, alone.findings, "jaw up to {jaw}");
            assert_eq!(kept.sets(), sets, "jaw up to {jaw}");
        }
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
            link: 3000.0,
            link_gap: 0.1,
            both_ways: false,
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
}
