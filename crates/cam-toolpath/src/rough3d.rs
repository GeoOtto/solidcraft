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
use solidcraft_cam_surface::{Stack, SurfaceError, search::Surface, verify::verify, waterline};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::Seg2Geom;

use std::sync::atomic::{AtomicU64, Ordering};

use crate::adaptive::{Area, Entry, FrontStyle, clear_level_air};
use crate::fixtures::{FIXTURE_CLEARANCE, FIXTURE_SECTION_TOL, Fixtures};
use crate::link::TOL_LINK;
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions};
use crate::outline::regions_of;
use crate::remaining::{Remaining, section_of, to_clear};
use crate::{Cutter, Feeds, Region2, Seg2, Stop, ToolpathError};

/// How far a level's outline stands in from the exact one, in cells: it is traced along the cells
/// and straightened inside them ([`waterline::level`]), so it steps in and out by up to a cell's
/// diagonal. The fit may leave out that much more.
const STEPS: f64 = 1.5;

/// Most levels one operation may make.
pub const MAX_LEVELS: usize = 2000;

/// Most material a rest level may leave on a floor an earlier operation cut, mm (Verify Vera,
/// 2026-12-06: at most this or a quarter of the stepdown, so the finisher's load stays small).
pub const MAX_FLOOR_SKIN: f64 = 0.25;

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
    /// The setup's fixtures, kept out of the same way ([`FIXTURE_CLEARANCE`] past each part).
    /// `None`, or none checked: entered from outside anyway, with one red warning (George's card,
    /// 2026-12-09: "Yes, with a red warning").
    pub fixtures: Option<&'a (dyn Fixtures + Sync)>,
}

/// The name the red warning gives when no fixture was checked.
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
    let mut got = rough_with(kernel, part, stack, cutter, boundary, s, feeds, remaining, surface_stop, spread, pieces, outside)?;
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
    pieces: Option<crate::adaptive::Spread<'_>>,
) -> Result<Roughed, Rough3dError> {
    rough_with(kernel, part, stack, cutter, boundary, s, feeds, remaining, surface_stop, spread, pieces, None)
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
    let job = Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, extent, pieces, outside };

    let mut out = Roughed::default();
    let mut from = s.top;
    // The last level done (cleared, or with nothing to cut): a level reads the material left from
    // its height up to there, so a ledge left between two levels is cleared, and measured, at the
    // lower one, and so is what a level that could not be cleared left.
    let mut done_at: Option<f64> = None;
    let count = zs.len().max(1);
    // The share last shown: never shown going back when levels are worked out again.
    let mut shown: f64 = 0.0;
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
        shown = shown.max(k as f64 / count as f64);
        surface_stop.report(shown);
        let Some(spread) = spread else {
            // One after another, each from where the tool is.
            let z = zs[k];
            let start = out.moves.last().map(|m| m.to);
            let o = job.level(z, from, done_at, Some(start), surface_stop, &|_| {})?;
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
        // How far each level has got (0 to 1, as the bits of an f64: for numbers of one sign
        // their order is the numbers' order, so the largest wins and the share never goes back).
        let got: Vec<AtomicU64> = jobs.iter().map(|_| AtomicU64::new(0)).collect();
        let mut wait = || {
            let levels: f64 = got.iter().map(|g| f64::from_bits(g.load(Ordering::Relaxed))).sum();
            shown = shown.max((k0 as f64 + levels) / count as f64).min(1.0);
            surface_stop.report(shown);
        };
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
                let level = job.level(zs[j], from, done_at, None, quiet, &reached);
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
        for j in k0..zs.len() {
            let z = zs[j];
            let Some(at) = held.get(j).and_then(|h| h.iter().position(|(on, _)| *on == (from, done_at))) else {
                break;
            };
            stop.check()?;
            let mut o = match held[j].swap_remove(at).1 {
                Some(LevelDone(o)) => o?,
                // A job that was lost is done here.
                None => job.level(z, from, done_at, Some(out.moves.last().map(|m| m.to)), surface_stop, &|_| {})?,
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
                    Err(SurfaceError::Unsafe { .. }) => o = job.level(z, from, done_at, Some(start), surface_stop, &|_| {})?,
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
            shown = shown.max(k as f64 / count as f64);
            surface_stop.report(shown);
        }
    }
    surface_stop.report(1.0);
    // A corner or note met again on every level is listed once (Theo's `across_levels`).
    out.findings = crate::adaptive::across_levels(std::mem::take(&mut out.findings));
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
}

impl<K: Regions + Sync> Job<'_, K> {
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
    ) -> Result<LevelOut, Rough3dError> {
        let Job { kernel, part, stack, cutter, boundary, s, feeds, remaining, extent: (lo, hi), pieces, outside } = *self;
        let stop = match surface_stop.flag() {
            Some(f) => Stop::on(f),
            None => Stop::NEVER,
        };
        stop.check()?;
        let mut out = LevelOut { moves: Vec::new(), findings: Vec::new(), cut: false, done: false, nothing: false };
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
        let (rest, material) = match remaining {
            None => (None, None),
            Some(r) => {
                let Some(top) = r.top() else {
                    out.nothing = true;
                    return Ok(out);
                };
                if z > top + s.tolerance {
                    out.done = true;
                    return Ok(out);
                }
                let high = band_top.unwrap_or(s.top.max(top)).max(z);
                // A floor cut at this height before shows as a skin up to `floor_skin` above it,
                // so the band is read from there. The skin only decides which band is read: the
                // area, the engagement, every rapid and every stay-down still come from that
                // section alone, so it can only make the level cut less. Capped, so it never
                // leaves more than MAX_FLOOR_SKIN or a quarter of the stepdown as a floor layer
                // (a coarser stock grid then clears its skin again in the air, which is safe).
                let skin = r.floor_skin();
                if !(skin.is_finite() && skin >= 0.0) {
                    return Err(ToolpathError::Parameter { name: "stock floor skin", value: skin }.into());
                }
                let skin = skin.min(MAX_FLOOR_SKIN).min(0.25 * s.stepdown);
                let section = section_of(r, (z + skin).min(high), high, s.tolerance)?;
                let rest = to_clear(kernel, boundary, &section, cutter.radius)?;
                if rest.is_empty() {
                    out.done = true;
                    return Ok(out);
                }
                (Some(rest), Some(section))
            }
        };
        // Entered from outside, the engagement is measured against the stock's band too (a
        // superset of the material), so the first cuts in from the air are not taken as full
        // width.
        let material = match (material, outside) {
            (None, Some(o)) if o.stock.top().is_some() => section_of(o.stock, z, from.max(z), s.tolerance).ok(),
            (m, _) => m,
        };
        let bounds = rest.as_deref().unwrap_or(boundary);
        // Room beside the area for the tool to come down outside the stock: the extent reaches
        // that far too, so the level's outline covers it.
        let reach = if outside.is_some() { 2.0 * cutter.radius + 2.0 * TOL_LINK } else { 0.0 };
        let (at_lo, at_hi) = extent_of(bounds).unwrap_or((lo, hi));
        let (at_lo, at_hi) = ([at_lo[0] - reach, at_lo[1] - reach], [at_hi[0] + reach, at_hi[1] + reach]);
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
            let level = waterline::level(part, &grown, z - margin - slack, at_lo, at_hi, cell, s.tolerance, surface_stop)?;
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
            let Ok(area) = kernel.region_boolean(&here, bounds, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE) else { continue };
            if area.is_empty() {
                out.done = true;
                break;
            }
            // From outside: the air beside the stock (and any fixture), joined to the area where it
            // touches it. Anything the kernel refuses here leaves the helix entry, as before.
            let (area, air) = match outside {
                Some(o) => match self.air(o, &area, bounds, &here, z, retract, reach, &mut out.findings) {
                    Ok(Some((joined, air))) => (joined, Some(air)),
                    _ => (area, None),
                },
                None => (area, None),
            };
            // A coarser outline tried after a failed one starts the clearing's share over; the
            // share shown holds still until it passes where the first got to.
            let clearing = |f: f64| progress(LEVEL_OUTLINE_SHARE + (1.0 - LEVEL_OUTLINE_SHARE) * f);
            progress(LEVEL_OUTLINE_SHARE);
            match clear_level_air(
                kernel,
                Area::ToolCentre(&area),
                material.as_deref(),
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
            ) {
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

    /// The air at level `z` a tool may come straight down into from `retract`, and the area it
    /// joins: `area` united with the air within `reach` of `bounds` (only pieces that touch the
    /// area, so no piece of air alone is cleared), each piece of the air outside the stock, and
    /// every checked fixture, for every part of the tool over the height it stands at, and inside
    /// `here` (the tool clear of the part at this height). `None`: no air beside this level.
    #[allow(clippy::too_many_arguments)]
    fn air(
        &self,
        o: Outside<'_>,
        area: &[Region2],
        bounds: &[Region2],
        here: &[Region2],
        z: f64,
        retract: f64,
        reach: f64,
        findings: &mut Vec<Finding>,
    ) -> Result<Option<(Vec<Region2>, Vec<Region2>)>, ToolpathError> {
        let kernel = self.kernel;
        let tol = self.s.tolerance;
        let Some(top) = o.stock.top() else { return Ok(None) };
        // What the tool must stay out of on its way down: each part grown by its own radius.
        let mut cover: Vec<Region2> = Vec::new();
        // The fixtures alone: the tool may cut in beside the stock but never into them.
        let mut fixture_cover: Vec<Region2> = Vec::new();
        let add = |grown: Vec<Region2>, cover: &mut Vec<Region2>| -> Result<(), ToolpathError> {
            if grown.is_empty() {
                return Ok(());
            }
            *cover = if cover.is_empty() {
                grown
            } else {
                kernel.region_boolean(cover, &grown, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?
            };
            Ok(())
        };
        for p in &self.stack.pieces {
            let low = z + p.lift;
            if low < top {
                let sec = section_of(o.stock, low, top, tol)?;
                add(crate::remaining::grown(kernel, &sec, p.radius + TOL_LINK)?, &mut cover)?;
            }
        }
        let checked = match o.fixtures {
            Some(f) if !f.names().is_empty() => {
                if let Some(ftop) = f.top().filter(|t| t.is_finite()) {
                    for p in &self.stack.pieces {
                        let low = z + p.lift - FIXTURE_CLEARANCE;
                        if low < ftop {
                            for (_, region) in f.section(low, ftop.max(retract), FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)? {
                                let grown = offset_regions(kernel, &[region], p.radius + FIXTURE_CLEARANCE)?;
                                add(grown.clone(), &mut fixture_cover)?;
                                add(grown, &mut cover)?;
                            }
                        }
                    }
                }
                true
            }
            _ => false,
        };
        // The air within reach of the boundary, clear of the part at this height.
        let near = crate::remaining::grown(kernel, bounds, reach)?;
        let near = kernel.region_boolean(&near, here, BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
        let air = if cover.is_empty() {
            near.clone()
        } else {
            kernel.region_boolean(&near, &cover, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?
        };
        if air.is_empty() {
            return Ok(None);
        }
        // The tool cuts in from the air through the band between it and the area (the stock's
        // edge, where the tool centre stands outside the boundary but the tool is in the stock),
        // so the whole reach joins the area, less any fixture. Rest roughing keeps to the air
        // that meets its area: the band was cut by the earlier roughing, and the conservative
        // stock's skin there (a superset) would only be cut over again.
        let open = if self.remaining.is_some() {
            air.clone()
        } else if fixture_cover.is_empty() {
            near
        } else {
            kernel.region_boolean(&near, &fixture_cover, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?
        };
        let joined = kernel.region_boolean(area, &open, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
        // Keep the pieces that hold some of the area: a piece of air alone has nothing to cut.
        let mut kept = Vec::new();
        for piece in joined {
            let shared =
                kernel.region_boolean(std::slice::from_ref(&piece), area, BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
            if !shared.is_empty() {
                kept.push(piece);
            }
        }
        let air = kernel.region_boolean(&air, &kept, BoolOp::Intersect, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
        if air.is_empty() || kept.is_empty() {
            return Ok(None);
        }
        if let Some(f) = o.fixtures {
            findings.extend(crate::fixtures::unchecked_findings(f, [0.0, 0.0, z]));
        }
        if !checked && let Some(p) = air.first().and_then(|r| r.outer.segs.first()).map(|s| s.start()) {
            findings.push(Finding {
                at: [p.x, p.y, z],
                kind: FindingKind::FixtureUnchecked {
                    fixture: NO_WORKHOLDING.to_string(),
                    reason: "it comes down beside the stock to cut in from the side, and those entries were not checked against a vise or fixture: make sure those sides are clear".to_string(),
                },
            });
        }
        Ok(Some((kept, air)))
    }
}
