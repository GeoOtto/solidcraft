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

use solidcraft_cam_model::{Finding, FindingKind, Move};
use solidcraft_cam_surface::{Part3d, Stack, SurfaceError, verify::verify, waterline};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;

use crate::adaptive::{Area, Entry, FrontStyle, clear_level};
use solidcraft_math::Seg2Geom;

use crate::fixtures::{FIXTURE_SECTION_TOL, Fixtures, avoid_of};
use crate::offset::offset_regions;
use crate::outline::regions_of;
use crate::remaining::{Remaining, section_of, to_clear};
use crate::{Cutter, Feeds, Region2, Seg2, Stop, ToolpathError};

/// How far a level's outline stands in from the exact one, in cells: it is traced along the cells
/// and straightened inside them ([`waterline::level`]), so it steps in and out by up to a cell's
/// diagonal. The fit may leave out that much more.
const STEPS: f64 = 1.5;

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

/// The XY box of the regions (arcs by their whole circle).
fn extent_of(regions: &[Region2]) -> Option<([f64; 2], [f64; 2])> {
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
    part: &Part3d,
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
    part: &Part3d,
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

/// [`rough_spread`] among the setup's `fixtures`: every level's area, and the column the tool
/// comes down through into it, keeps each tool part its radius plus the fixtures' radial avoid
/// distance off every fixture from the axial avoid distance under its tip up to the retract
/// height (George, 2026-12-16: fixtures avoided by default by the setup's avoid distances). The
/// links cross at `s.retract_height`, which the caller raises over the fixtures.
#[allow(clippy::too_many_arguments)]
pub fn rough_among<K: Regions + Sync>(
    kernel: &K,
    part: &Part3d,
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
    if !(s.tolerance.is_finite() && s.tolerance > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: s.tolerance }.into());
    }
    for (name, v) in [("retract height", s.retract_height), ("clearance height", s.clearance_height)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    let zs = levels(s.top, s.bottom, s.stepdown)?;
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
    let outlines = Outlines::default();
    let rests = Rests::default();
    let job = Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, fixtures, extent, outlines: &outlines, rests: &rests };
    // Rest roughing worked out at once: whether each level has anything to cut, read with its
    // band up to the level above (as it is when every level above is done), so the guess about
    // where each level's entry comes down from follows the levels that will cut. Only a guess:
    // a level it can't tell (or that fails) is left to the level itself.
    let will_cut: Vec<Option<bool>> = match (remaining, spread.filter(|_| zs.len() > 1)) {
        (Some(r), Some(spread)) => spread(zs.len(), &|j| {
            if stop.check().is_err() {
                return LevelDone(Ok(LevelOut::default()));
            }
            let band = j.checked_sub(1).and_then(|i| zs.get(i)).copied();
            let cut = match zs.get(j).map(|&z| job.rest_at(r, z, band)) {
                Some(Ok(RestAt::Rest { .. })) => Some(true),
                Some(Ok(RestAt::Nothing { done: true })) => Some(false),
                _ => None,
            };
            LevelDone(Ok(LevelOut { cut: cut == Some(true), done: cut.is_some(), ..LevelOut::default() }))
        })
        .into_iter()
        .map(|d| match d {
            Some(LevelDone(Ok(o))) => o.done.then_some(o.cut),
            _ => None,
        })
        .collect(),
        _ => Vec::new(),
    };

    let mut out = Roughed::default();
    let mut from = s.top;
    // The last level done (cleared, or with nothing to cut): a level reads the material left from
    // its height up to there, so a ledge left between two levels is cleared, and measured, at the
    // lower one, and so is what a level that could not be cleared left.
    let mut done_at: Option<f64> = None;
    let count = zs.len().max(1);
    let keep = |o: LevelOut, z: f64, out: &mut Roughed, from: &mut f64, done_at: &mut Option<f64>| {
        out.moves.extend(o.moves);
        out.findings.extend(o.findings);
        if o.cut {
            *from = z;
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
            let o = job.level(z, from, done_at, Some(start), surface_stop)?;
            keep(o, z, &mut out, &mut from, &mut done_at);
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
            (k0..zs.len()).map(|j| (j, guess(j))).filter(|(j, g)| held.get(*j).is_none_or(|h| h.iter().all(|(on, _)| on != g))).collect();
        let made = spread(jobs.len(), &|i| {
            let Some(&(j, (from, done_at))) = jobs.get(i) else {
                return LevelDone(Err(ToolpathError::NoGeometry.into()));
            };
            let quiet = match flag {
                Some(f) => solidcraft_cam_surface::Stop::on(f),
                None => solidcraft_cam_surface::Stop::NEVER,
            };
            LevelDone(job.level(zs[j], from, done_at, None, quiet))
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
                None => job.level(z, from, done_at, Some(out.moves.last().map(|m| m.to)), surface_stop)?,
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
                    Err(SurfaceError::Unsafe { .. }) => o = job.level(z, from, done_at, Some(start), surface_stop)?,
                    Err(e) => return Err(e.into()),
                }
            }
            last = if o.cut {
                Went::Cut
            } else if o.done {
                Went::NothingToCut
            } else {
                Went::Left
            };
            keep(o, z, &mut out, &mut from, &mut done_at);
            k = j + 1;
            surface_stop.report(k as f64 / count as f64);
        }
    }
    surface_stop.report(1.0);
    // One FixtureBlocked per fixture, the first level's (levels may be made at once), and the
    // wall-skin note once for the toolpath, the highest level's.
    let mut named: Vec<String> = Vec::new();
    let mut skin_said = false;
    out.findings.retain(|f| match &f.kind {
        FindingKind::FixtureBlocked { fixture, .. } if named.contains(fixture) => false,
        FindingKind::FixtureBlocked { fixture, .. } => {
            named.push(fixture.clone());
            true
        }
        FindingKind::Note { text, .. } if text == WALL_SKIN_NOTE => !std::mem::replace(&mut skin_said, true),
        _ => true,
    });
    Ok(out)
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
#[derive(Default)]
struct Outlines(std::sync::Mutex<std::collections::HashMap<[u64; 6], std::sync::Arc<waterline::Level>>>);

impl Outlines {
    fn get(&self, key: [u64; 6]) -> Option<std::sync::Arc<waterline::Level>> {
        self.0.lock().ok()?.get(&key).cloned()
    }
    fn keep(&self, key: [u64; 6], level: waterline::Level) -> std::sync::Arc<waterline::Level> {
        let level = std::sync::Arc::new(level);
        if let Ok(mut held) = self.0.lock() {
            held.insert(key, level.clone());
        }
        level
    }
}

/// The area of `regions` (mm2).
fn area_of(regions: &[Region2]) -> f64 {
    use solidcraft_math::Region2Geom;
    regions.iter().map(|r| r.area()).sum()
}

/// The rest levels' areas worked out so far in one roughing, by height and band.
#[derive(Default)]
struct Rests(std::sync::Mutex<std::collections::HashMap<(u64, Option<u64>), RestAt>>);

/// A rest level's area ([`Job::rest_at`]).
#[derive(Clone)]
enum RestAt {
    /// Nothing to cut: `done`, else no material left at all.
    Nothing { done: bool },
    /// The area to clear, the section it was read from, and the wall skin that shortened the
    /// reach with the area the whole radius would reach.
    Rest { rest: Vec<Region2>, section: Vec<Region2>, skinned: Option<(f64, Option<Vec<Region2>>)> },
}

/// What every level of one roughing shares.
struct Job<'a, K: Regions + Sync> {
    kernel: &'a K,
    part: &'a Part3d,
    stack: &'a Stack,
    cutter: Cutter,
    boundary: &'a [Region2],
    s: &'a Rough3d,
    feeds: &'a Feeds,
    remaining: Option<&'a dyn Remaining>,
    fixtures: Option<&'a (dyn Fixtures + Sync)>,
    extent: ([f64; 2], [f64; 2]),
    outlines: &'a Outlines,
    rests: &'a Rests,
}

impl<K: Regions + Sync> Job<'_, K> {
    /// The rest roughing's area at the level `z`, its band read up to `band_top`: where the
    /// cutter could touch the material left, or that there is nothing to cut. Worked out once for
    /// a height and band, whichever thread asks first (the guess about the levels asks before
    /// the levels do).
    fn rest_at(&self, r: &dyn Remaining, z: f64, band_top: Option<f64>) -> Result<RestAt, Rough3dError> {
        let key = (z.to_bits(), band_top.map(f64::to_bits));
        if let Some(kept) = self.rests.0.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return Ok(kept);
        }
        let got = self.rest_at_new(r, z, band_top)?;
        if let Ok(mut m) = self.rests.0.lock() {
            m.insert(key, got.clone());
        }
        Ok(got)
    }

    fn rest_at_new(&self, r: &dyn Remaining, z: f64, band_top: Option<f64>) -> Result<RestAt, Rough3dError> {
        let (kernel, boundary, s, cutter) = (self.kernel, self.boundary, self.s, self.cutter);
        let Some(top) = r.top() else {
            return Ok(RestAt::Nothing { done: false });
        };
        if z > top + s.tolerance {
            return Ok(RestAt::Nothing { done: true });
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
        let mut skinned = None;
        if reach < cutter.radius {
            skinned =
                Some((wall, crate::remaining::grown_quick(&section, cutter.radius).and_then(|g| crate::remaining::meet(kernel, boundary, &g).ok())));
        }
        if rest.is_empty() {
            return Ok(RestAt::Nothing { done: true });
        }
        Ok(RestAt::Rest { rest, section, skinned })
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
    ) -> Result<LevelOut, Rough3dError> {
        let Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, fixtures, extent: (lo, hi), outlines, .. } = *self;
        let stop = match surface_stop.flag() {
            Some(f) => Stop::on(f),
            None => Stop::NEVER,
        };
        stop.check()?;
        let mut out = LevelOut::default();
        // Every move in a level's area stands at least `margin` off the part, so the last check, which
        // resolves to a quarter of the tolerance, can prove it.
        let margin = 0.5 * s.tolerance;
        // The level's outline is fitted with lines and arcs that may take in up to `slack` past it,
        // so it is worked out for the tool widened by that as well: any point within `slack` of a
        // proved one is still `margin` off the part. The kernel's fronts refuse some outlines; a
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
            Some(r) => match self.rest_at(r, z, band_top)? {
                RestAt::Rest { rest, section, skinned: sk } => {
                    skinned = sk;
                    (Some(rest), Some(section))
                }
                RestAt::Nothing { done } => {
                    out.nothing = !done;
                    out.done = done;
                    return Ok(out);
                }
            },
        };
        let bounds = rest.as_deref().unwrap_or(boundary);
        let (at_lo, at_hi) = extent_of(bounds).unwrap_or((lo, hi));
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
        for (k, &slack) in slacks.iter().enumerate() {
            let grown = stack.widened(margin + slack);
            // The outline depends only on the height, the slack and the area looked at, not on
            // what the levels above did: one worked out for a guess serves the level again.
            let key = [z, slack, at_lo[0], at_lo[1], at_hi[0], at_hi[1]].map(f64::to_bits);
            let level = match outlines.get(key) {
                Some(level) => level,
                None => outlines.keep(key, waterline::level(part, &grown, z - margin - slack, at_lo, at_hi, cell, s.tolerance, surface_stop)?),
            };
            if k == 0
                && let Some(&p) = level.unsettled.first()
            {
                out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
            }
            let Some(first) = level.loops.iter().find(|lp| !lp.is_empty()).map(|lp| lp[0]) else {
                // No room for the tool at this height: nothing to cut here.
                out.done = true;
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
                        .map(|near| kernel.region_boolean(&all, &near, BoolOp::Cut, crate::offset::BOOLEAN_TOLERANCE))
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
            // Never into a fixture, wherever the tool comes from (a jaw reaching over the
            // stock's edge, a clamp on top).
            let area = match fixtures {
                Some(f) => keep_off_fixtures(kernel, f, stack, area, z, retract, &mut out.findings)?,
                None => area,
            };
            if area.is_empty() {
                out.done = true;
                break;
            }
            match clear_level(kernel, Area::ToolCentre(&area), material.as_deref(), cutter, z, s.ae, feeds, &entry, s.style, stop) {
                Ok((moves, findings)) => {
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
                    out.moves = moves;
                    out.findings.extend(findings);
                    out.cut = true;
                    out.done = true;
                    break;
                }
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(e @ ToolpathError::Parameter { .. }) => return Err(e.into()),
                // A kernel refusal or a piece too small: try a coarser outline.
                Err(_) => {}
            }
        }
        // A level no outline could clear is left and named; the levels below still come down
        // from the last one cleared.
        if !out.done {
            if let Some(p) = unsafe_at {
                out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
            } else if let Some(p) = left_at {
                out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
            }
        }
        Ok(out)
    }
}
