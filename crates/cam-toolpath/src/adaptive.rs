//! 2D adaptive clearing: fronts that grow from an entry helix by one radial width of cut at a
//! time, so the tool takes a light side cut instead of the offset pocket's rings
//! (`cam-plan/Plan - 2D adaptive clearing (2026-12-05).md`).
//!
//! The tool-centre region `L0` is the floor shrunk by the tool radius plus the radial stock, as
//! for a pocket; each separate piece of it is cleared on its own. In a piece:
//!
//! - **Entry.** A helix of centre-path radius `h` (half the tool radius, else a quarter) round a
//!   centre `c` accepted exactly: `c` lies in the piece shrunk by `h`, so the helix and the tool
//!   stay inside the piece. Finding `c` is a search for the deepest point (successive exact
//!   erosions); accepting it is an exact placement.
//! - **Fronts.** `F0` is the disk of radius `h` round `c`: the centres the helix has swept, whose
//!   tool discs clear `F0` grown by `r`. Each next front region is `F(k+1) = (Fk grown by ae)
//!   ∩ piece`, every boolean exact. A tool centred anywhere in `F(k+1)` is within `ae` of `Fk`,
//!   so once the boundary of `F(k+1)` has been cut, `F(k+1)` grown by `r` is cleared: the
//!   centre region after the front is `F(k+1)` itself, and along a straight stretch of front the
//!   side cut is exactly `ae` (engagement `acos(1 - ae / r)`).
//! - **What a front cuts.** The boundary of `F(k+1)` minus the parts that are also boundary of
//!   `Fk` (pieces of the piece's own wall already reached): closed loops, or open chains whose
//!   ends lie on `Fk`'s boundary, which an earlier front cut. Climb milling: loops as the region
//!   gives them (outer counter-clockwise, holes clockwise), material on the tool's right.
//! - **Links.** A link between chains stays down when its centre segment lies inside the front
//!   region `F(k+1)`: the tool then never meets more than the front's own width `ae` of uncut
//!   material, though it can meet it head-on for up to `ae` of travel (PR C measures and limits
//!   that). Otherwise the tool lifts; it comes down onto an open chain's start, which lies on cut
//!   floor, or ramps round a closed loop as the pocket does.
//! - **Depths.** Every level is cleared in full from its own helix; the second and later helixes
//!   come down from the floor of the level above.
//!
//! The fronts end at the piece's wall, so the floor the tool can reach (the piece grown by `r`)
//! is cleared, as the pocket's is, and a finish ring runs once round the piece's wall offset.
//! Each front's width is solved so a front concave towards the material holds the limit
//! `acos(1 - ae / r)`. Where a front meets a wall at a shallow angle, and in inside corners, the
//! engagement is over the limit: those places are cut and named as findings ([`findings`]); the
//! wall fix (fronts that run along a wall) is a later, separately planned step.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, Passes};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::{Path, v3};
use crate::engagement::{engagement, side_cut_angle, uncut_area, uncut_area_near};
use crate::geom2::{TOL, arc_meets_seg, check_regions, restart_loop, split_full_circles};
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions_until, segment_band, union_all};
use crate::pocket::{link_inside, stay_down_within};
use crate::{Cutter, Feeds, MAX_LEVELS, Stop, ToolpathError, check_passes, depth_levels};

/// The entry helix's centre-path radius, as fractions of the tool radius, tried in turn.
pub const HELIX_RADII: [f64; 2] = [0.5, 0.25];

/// With no ramp angle the tool plunges at the entry and cuts its ring there at the floor: rings
/// this much smaller (fractions of the tool radius) are tried after [`HELIX_RADII`], so a narrow
/// piece a plunge can enter is cut rather than left out for want of a helix it never runs.
pub const PLUNGE_RING_RADII: [f64; 2] = [0.125, 0.0625];

/// Chains of new front shorter than this (mm) are rounding where two boundaries meet, not front.
const MIN_CHAIN: f64 = 1e-3;

/// A chain no farther than this (mm) from the region it grew from is rounding where the fronts
/// meet the wall, not front.
const MIN_FRONT_WIDTH: f64 = 1e-4;

/// One cut of a front: a closed loop, or an open chain whose ends lie on cut floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    /// Lines and arcs end to end, in cutting order (no arc of more than half a turn).
    pub segs: Vec<Seg2>,
    pub closed: bool,
}

/// One front: the centre region once it is cut, and its chains in cutting order.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub region: Vec<Region2>,
    pub chains: Vec<Chain>,
    /// How far this front lies beyond the one before (mm, at most the radial width of cut).
    pub width: f64,
    /// The radius every left turn of this front is rounded to (mm): the front is its core
    /// grown by it ([`ROUNDING_MAX`]); 0 for a front of the helix's disk or of the last phase.
    pub rounding: f64,
    /// Where the links between this front's chains (and their easing arcs) may run, when that is
    /// less than `region`: in [`banded`] open stock, clear of the band's uncut stock by the tool's
    /// radius, so no link runs along the band with stock beside it (a routed link's first and last
    /// legs may cross `region`). `None`: all of `region`.
    pub links: Option<Vec<Region2>>,
    /// A post of stock this front leaves standing between it and the one before, however narrow it
    /// was made ([`leaves_post`]); named by [`findings`].
    pub post: Option<Post>,
}

/// Where a front leaves a post of stock, by a point near it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Post {
    Standing(Vec2),
    /// The kernel could not measure what is left there.
    Unmeasured(Vec2),
}

impl Front {
    /// Where the links of this front may run ([`Front::links`]).
    pub fn link_area(&self) -> &[Region2] {
        self.links.as_deref().unwrap_or(&self.region)
    }
}

/// The plan of one piece of the tool-centre region.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub region: Region2,
    /// The entry helix's centre and centre-path radius.
    pub centre: Vec2,
    pub helix: f64,
    pub fronts: Vec<Front>,
    /// The finish ring: the piece's walls once round, after the last front, where no pass ran
    /// along them already ([`ring_left`]). Empty when the fronts did not reach the whole piece.
    pub ring: Vec<Chain>,
    /// A point of floor the fronts could not reach, left uncut (none when they reached it all).
    pub unreached: Option<Vec2>,
    /// Floor where the fronts closed in from its sides: the tool's centre never went over it, its
    /// full radius cut it all (see [`reached_the_wall`]).
    pub closed_in: Vec<Region2>,
    /// The front they were left by, in `fronts`: a channel's circles ([`with_channels`]) come after it.
    pub closed_by: usize,
    /// A point of `closed_in` where the tool's rounded corner (a bull nose, a ball) leaves a ridge.
    pub ridge: Option<Vec2>,
    /// Entered from outside the stock: the air the tool comes straight down into (its centre
    /// region, a part of this piece), which the first front grows from in place of the helix's
    /// disk. `centre` is then where it comes down and `helix` is 0. `None`: entered by the helix.
    pub seed: Option<Vec<Region2>>,
    /// Where in `seed` the whole tool is clear of what stands, when a wide shank or holder makes that
    /// less of it: the tool comes down fast there, or on a pass it has run, and nowhere else.
    pub land: Option<Vec<Region2>>,
    /// The other air in this piece, which its fronts did not grow from ([`from_one_side`]): the
    /// tool cuts nothing with its center there.
    pub open: Vec<Region2>,
    /// Cut in blended passes ([`FrontStyle::Blend`]): the passes end where the floor beside them
    /// is cut already, so the links back to the next pass's start run through that cut floor
    /// with a longer reach than a lift's ([`STAY_DOWN_DIAMETERS`]).
    pub blended: bool,
    /// Asked to blend but cut in fronts: why (a Note says so).
    pub not_blended: Option<&'static str>,
}

/// A piece of the tool-centre region with no room for the entry helix: it is left uncut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoEntry {
    /// A point of the piece.
    pub at: Vec2,
    /// The hole the smallest helix tried would cut (mm).
    pub helix_diameter: f64,
}

/// The plan of every piece: those with an entry, and those left uncut for want of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub pieces: Vec<Piece>,
    pub no_entry: Vec<NoEntry>,
    /// The entry helix's centre-path radius asked for, if any: a piece entered by a smaller one
    /// (the asked one didn't fit) is named in the findings.
    pub asked_helix: Option<f64>,
}

impl Piece {
    /// Where the helix starts and ends (angle 0 of its circle).
    pub fn helix_start(&self) -> Vec2 {
        self.centre + Vec2::new(self.helix, 0.0)
    }

    /// The tool-centre region swept before the first front: the air the tool came down into, or
    /// the helix's disk.
    pub fn first_swept(&self) -> Vec<Region2> {
        match &self.seed {
            Some(seed) => seed.clone(),
            None => vec![disk(self.centre, self.helix)],
        }
    }

    fn helix_loop(&self) -> Vec<Seg2> {
        split_full_circles(vec![Seg2::Arc { center: self.centre, radius: self.helix, start: 0.0, sweep: std::f64::consts::TAU }])
    }
}

/// The fronts of every piece of `regions`' tool-centre region for `cutter`, leaving
/// `radial_stock`, at radial width of cut `ae` (mm, above 0 and at most the tool radius).
/// `helix` is the entry helix's centre-path radius (above 0, at most the tool radius), or `None`
/// to try [`HELIX_RADII`] in turn. A piece with no room for the helix is left uncut and listed in
/// [`Plan::no_entry`]; only when no piece has room is the plan refused ([`ToolpathError::NoEntry`]).
pub fn plan<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    radial_stock: f64,
    ae: f64,
    helix: Option<f64>,
    stop: Stop,
) -> Result<Plan, ToolpathError> {
    plan_with(kernel, regions, cutter, radial_stock, ae, helix, FrontStyle::default(), stop)
}

/// How the fronts meet the walls. `Sharp` (George's pick 2026-12-05: the fast path,
/// with the engagement fixed only where it needs to be, which is the next plan): each front the
/// last grown by the width, meeting a wall at a sharp turn, the engagement there up to the limit
/// plus that turn, reported as findings. `Rounded` keeps the engagement at the walls within the
/// limit everywhere, at 55 to 155% more path on the reference pockets.
///
/// `Blend` (George 2026-12-11: adaptive passes that blend from the outside to the inside
/// profiles, the load free to float a little below the width, corners rounded by the tool's
/// size, no thin stock left standing): a piece entered from outside the stock that has islands
/// is cut in whole loops from its outer edge in to its islands, each loop a level of the blend
/// from the outer edge to the islands ([`crate::blend`]), within the width of the one before
/// both ways, its corners rounded to [`BLEND_ROUND_SHARE`] of the diameter. What is left uncut is
/// always one band round the islands, never a wall between two cut areas. A piece from outside
/// with no island blends toward a small circle round its deepest point; a closed piece entered by
/// the helix with no island blends from the helix's circle out to its wall (George 2026-12-16:
/// "the blended passes should be the only way it cuts"). A closed piece with islands, or one the
/// blend can't be made for, is cut as `Sharp`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrontStyle {
    /// The default again since George 2026-12-16 ("cut like Fusion", his card): passes that grow
    /// from the entry, walls only cutting them off, each area cut to the end before the next
    /// ([`pass_order`]), narrow straight channels cut in circles walking up them.
    #[default]
    Sharp,
    Rounded,
    Blend,
    /// The trial switch: no fronts, the tool is steered by the stock left standing
    /// ([`crate::steer`]). Where that can't cut a level, it is cut as `Sharp`.
    Steered,
}

/// The corner radius of [`FrontStyle::Blend`]'s loops as a share of the tool diameter (George
/// 2026-12-11: sharp corners slow the control; radii driven by the tool diameter).
pub const BLEND_ROUND_SHARE: f64 = 0.25;

/// The loops of the air seed (where the tool meets the stock's edge): floor beyond them is air,
/// as good as cut for [`crate::blend::blend_from_edge`]'s trim.
fn air_edge(seed: Option<&[Region2]>) -> Vec<Loop2> {
    seed.unwrap_or(&[]).iter().flat_map(|g| g.loops().cloned()).collect()
}

/// [`plan`] with the fronts' style chosen.
#[allow(clippy::too_many_arguments)]
pub fn plan_with<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    radial_stock: f64,
    ae: f64,
    helix: Option<f64>,
    style: FrontStyle,
    stop: Stop,
) -> Result<Plan, ToolpathError> {
    plan_entering(kernel, regions, cutter, radial_stock, ae, helix, style, false, stop)
}

/// [`plan_with`], told whether each piece is entered by a plunge (no ramp angle), which also
/// tries the smaller rings of [`PLUNGE_RING_RADII`].
#[allow(clippy::too_many_arguments)]
fn plan_entering<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    radial_stock: f64,
    ae: f64,
    helix: Option<f64>,
    style: FrontStyle,
    plunge: bool,
    stop: Stop,
) -> Result<Plan, ToolpathError> {
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let r = cutter.radius;
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: r });
    }
    if !(ae.is_finite() && ae > 0.0 && ae <= most_load(style) * r) {
        return Err(ToolpathError::Parameter { name: "radial width of cut", value: ae });
    }
    if !(radial_stock.is_finite() && r + radial_stock > 0.0) {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: radial_stock });
    }
    if let Some(h) = helix
        && !(h.is_finite() && h > 0.0 && h <= r)
    {
        // Above the tool radius the helix leaves an uncut core round its centre.
        return Err(ToolpathError::Parameter {
            name: "helix diameter (the hole cut: above the tool diameter, at most twice it)",
            value: 2.0 * (h + r),
        });
    }
    let l0 = offset_regions_until(kernel, regions, -(r + radial_stock), stop)?;
    let mut plan =
        plan_centres(kernel, l0, cutter, ae, Ways::of(&helix_radii(helix, cutter, plunge)), style, false, stop, &|_| {}, spreader(), None)?;
    plan.asked_helix = helix;
    Ok(plan)
}

/// A set helix that doesn't fit is tried this much smaller (fractions of it), down to the largest of
/// [`HELIX_RADII`]: a wide helix is quicker down than a narrow one at the same ramp angle.
const SMALLER_HELIX: [f64; 6] = [0.95, 0.9, 0.8, 0.7, 0.6, 0.5];

/// The entry helix radii tried in turn: the one asked for, then each of [`SMALLER_HELIX`] and
/// [`HELIX_RADII`] smaller than it (a set helix that doesn't fit is made smaller, with a note, rather than the area left
/// uncut), or [`HELIX_RADII`] alone when none is asked for. A tool known not to cut at its centre
/// keeps the asked helix only (Vera: a smaller orbit can leave a post its dead centre rides down
/// onto); a piece it doesn't fit is left uncut and named ([`NoEntry`]).
///
/// Entered by a plunge (`plunge`, no ramp angle), the smaller rings of [`PLUNGE_RING_RADII`]
/// follow, for a tool not known to be unable to cut at its centre.
pub(crate) fn helix_radii(helix: Option<f64>, cutter: Cutter, plunge: bool) -> Vec<f64> {
    let smaller = HELIX_RADII.iter().map(|f| f * cutter.radius);
    let mut radii: Vec<f64> = match helix {
        Some(h) if cutter.centre_cutting == Some(false) => return vec![h],
        Some(h) => {
            let between = SMALLER_HELIX.iter().map(|f| f * h).filter(|s| *s > HELIX_RADII[0] * cutter.radius);
            std::iter::once(h).chain(between).chain(smaller.filter(|s| *s < h)).collect()
        }
        None => smaller.collect(),
    };
    if plunge && cutter.centre_cutting != Some(false) {
        radii.extend(PLUNGE_RING_RADII.iter().map(|f| f * cutter.radius));
    }
    radii
}

/// The plan of the tool-centre region `l0` (its pieces each entered and cleared on their own).
/// Runs `job(0..n)`, perhaps on several threads at once, and returns once every job has run. The
/// jobs call the kernel, so the threads must be the kernel's own (`solidcraft_kernel::map_on_threads`
/// in the engine), never plain ones; a job that panics is simply left unrun. Each job writes its
/// own answer, so which thread ran it never shows: the toolpath is the same on any core count.
pub type Spread<'a> = &'a (dyn Fn(usize, &(dyn Fn(usize) + Sync)) + Sync);

/// How the application runs jobs on the kernel's own threads ([`Spread`]), told once with
/// [`use_spreader`]; until then (and in tests that never tell it) each level's pieces are
/// planned one after another. The toolpath is the same either way.
static SPREADER: std::sync::OnceLock<fn(usize, &(dyn Fn(usize) + Sync))> = std::sync::OnceLock::new();

/// Tells this crate how to run a level's separate pieces at the same time in [`plan_with`],
/// [`adaptive_with`] (the 2D adaptive operation) and [`clear_level_reporting`] (each level of 3D
/// adaptive): `run(n, job)` runs `job(0..n)` on the kernel's
/// own threads (`solidcraft_kernel::map_on_threads` in the engine) and returns once all have run.
/// The first call wins; later ones are ignored.
pub fn use_spreader(run: fn(usize, &(dyn Fn(usize) + Sync))) {
    let _ = SPREADER.set(run);
}

/// The spreader told with [`use_spreader`], if any.
pub(crate) fn spreader() -> Option<Spread<'static>> {
    SPREADER.get().map(|run| run as Spread<'static>)
}

/// `job(i)` for each `i` in `0..n`, in order, through `spread` when given (else here, one after
/// another): the answers in order, an error for a job that was lost (it panicked).
fn spread_jobs<T: Send>(
    n: usize,
    spread: Option<Spread<'_>>,
    job: &(dyn Fn(usize) -> Result<T, ToolpathError> + Sync),
) -> Vec<Result<T, ToolpathError>> {
    match spread {
        Some(run) if n > 1 => {
            let slots: Vec<std::sync::Mutex<Option<Result<T, ToolpathError>>>> = (0..n).map(|_| std::sync::Mutex::new(None)).collect();
            run(n, &|i| {
                let made = job(i);
                if let Some(slot) = slots.get(i) {
                    *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(made);
                }
            });
            slots
                .into_iter()
                .map(|slot| {
                    slot.into_inner()
                        .unwrap_or_else(|p| p.into_inner())
                        .unwrap_or_else(|| Err(ToolpathError::Kernel("a piece of the level could not be worked out".into())))
                })
                .collect()
        }
        _ => (0..n).map(job).collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_centres<K: Regions>(
    kernel: &K,
    l0: Vec<Region2>,
    Cutter { radius: r, corner, .. }: Cutter,
    ae: f64,
    ways: Ways<'_>,
    style: FrontStyle,
    lanes: bool,
    stop: Stop,
    progress: &(dyn Fn(f64) + Sync),
    spread: Option<Spread<'_>>,
    air: Option<&[Region2]>,
) -> Result<Plan, ToolpathError> {
    if l0.is_empty() {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    let whole_pieces = l0;
    // What each piece is planned in: itself, or its corridors and what is cut before them.
    let mut l0: Vec<Region2> = Vec::with_capacity(whole_pieces.len());
    let mut cut_before: Vec<Option<Vec<Region2>>> = Vec::with_capacity(whole_pieces.len());
    let mut parts: Vec<std::ops::Range<usize>> = Vec::with_capacity(whole_pieces.len());
    for piece in &whole_pieces {
        let split = match air.filter(|a| lanes && style == FrontStyle::Sharp && !a.is_empty()) {
            Some(air) => match by_corridor(kernel, piece, r, ae, air, stop) {
                Err(ToolpathError::Kernel(_)) => None,
                found => found?,
            },
            None => None,
        };
        let from = l0.len();
        for (p, before) in split.unwrap_or_else(|| vec![(piece.clone(), None)]) {
            l0.push(p);
            cut_before.push(before);
        }
        parts.push(from..l0.len());
    }
    // Progress: the share of the pieces' area the fronts have reached. Each piece keeps its own
    // reach, so pieces worked out at the same time add up; the report never goes backwards.
    let own: Vec<f64> = l0.iter().map(area_of).collect();
    let whole: f64 = own.iter().sum::<f64>().max(TOL);
    let reached: Vec<std::sync::Mutex<f64>> = own.iter().map(|_| std::sync::Mutex::new(0.0)).collect();
    let told = std::sync::Mutex::new(0.0f64);
    let tell = |i: usize, at: f64| {
        if let Some(m) = reached.get(i) {
            *m.lock().unwrap_or_else(|p| p.into_inner()) = at.clamp(0.0, own.get(i).copied().unwrap_or(0.0));
        }
        let sum: f64 = reached.iter().map(|m| *m.lock().unwrap_or_else(|p| p.into_inner())).sum();
        let share = (sum / whole).clamp(0.0, 1.0);
        let mut last = told.lock().unwrap_or_else(|p| p.into_inner());
        if share > *last {
            *last = share;
            progress(share);
        }
    };
    let planned = |piece: Region2, at: &dyn Fn(f64), air: Option<&[Region2]>| {
        let mut p = piece_plan(kernel, piece, r, ae, ways, style, lanes, stop, at, air)?;
        p.ridge = ridge_left(kernel, &p, r, corner, ae, stop)?;
        if let Some(at) = p.seed.as_deref().and_then(|air| nearer_way_down(&p, air, r)) {
            p.centre = at;
        }
        Ok(p)
    };
    let made = spread_jobs(l0.len(), spread, &|i| {
        let piece = l0.get(i).cloned().ok_or(ToolpathError::NoGeometry)?;
        let air = cut_before.get(i).and_then(|a| a.as_deref()).or(air);
        let p = planned(piece, &|at| tell(i, at), air);
        tell(i, f64::INFINITY);
        p
    });
    // A corridor is planned with the floor cut before it as air. Where any of that is not cut (no
    // way in, floor not reached, a ridge or a post left), that floor holds stock yet: the piece is
    // planned whole instead (Verify Vera, 2026-12-23).
    let mut made: Vec<Option<Result<Piece, ToolpathError>>> = made.into_iter().map(Some).collect();
    let mut kept: Vec<Vec<Result<Piece, ToolpathError>>> = Vec::with_capacity(whole_pieces.len());
    for (piece, range) in whole_pieces.into_iter().zip(parts) {
        let of: Vec<_> = made.get_mut(range).into_iter().flatten().filter_map(Option::take).collect();
        let all_cut = |m: &Result<Piece, ToolpathError>| match m {
            Ok(p) => p.unreached.is_none() && p.ridge.is_none() && p.fronts.iter().all(|f| f.post.is_none()),
            Err(ToolpathError::Cancelled) => true,
            Err(_) => false,
        };
        if of.len() > 1 && !of.iter().all(all_cut) {
            kept.push(vec![planned(piece, &|_| {}, air)]);
        } else {
            kept.push(of);
        }
    }
    // What is come into from the air first, and only then what the tool must go down into the stock for:
    // a closed pocket or hole. Otherwise in the pieces' order, as one after another would give it.
    kept.sort_by_key(|of| !matches!(of.first(), Some(Ok(p)) if p.seed.is_some()));
    let mut plan = Plan { pieces: Vec::new(), no_entry: Vec::new(), asked_helix: None };
    let mut first_refusal = None;
    for m in kept.into_iter().flatten() {
        match m {
            Ok(p) => plan.pieces.push(p),
            Err(e @ ToolpathError::NoEntry { x, y, helix_diameter }) => {
                plan.no_entry.push(NoEntry { at: Vec2::new(x, y), helix_diameter });
                first_refusal.get_or_insert(e);
            }
            Err(e) => return Err(e),
        }
    }
    match first_refusal {
        Some(e) if plan.pieces.is_empty() => Err(e),
        _ => Ok(plan),
    }
}

/// The largest rounding of the fronts' left turns, as a multiple of the tool radius
/// (`Plan - 2D adaptive rounded fronts`).
pub const ROUNDING_MAX: f64 = 2.0;

/// How far the rounding shrinks per step in an inside corner, as a multiple of the front's
/// width. A 90 degree corner's blend moves `(sqrt 2 - 1)` of the step towards the corner, so a
/// step of 2.4 widths moves it about one width; the smaller step measured within half a degree
/// of the limit where 2.4 measured two degrees over.
const ROUNDING_STEP: f64 = 1.5;

/// Fronts to wait before trying a larger rounding again after one moved nothing.
const RISE_WAIT: usize = 5;

/// The share of the blends' width a front takes while its rounding is below the largest (in an
/// inside corner or a channel): there the blends meet the wall off the circle `concave_width`
/// assumes, and the full width measured up to two degrees over the limit on the reference parts.
const SHRUNK_WIDTH: f64 = 0.9;

/// The area of `region`: its outer loop's less its holes'.
pub(crate) fn area_of(region: &Region2) -> f64 {
    region.loops().map(|lp| lp.signed_area()).sum::<f64>().max(0.0)
}

/// The circle a piece with no island blends toward, as a share of the tool radius: inside it the
/// tool going round the circle clears the floor.
const BLEND_CENTRE_SHARE: f64 = 0.5;

/// How far from the floor cut or the air a pass of the open stock may begin, in stepovers: one, with
/// a little for the points it is measured at.
const BAND_BEGIN: f64 = 1.25;

/// The band round the walls and islands that is cut in blended passes ([`banded`]): this many
/// tool diameters...
pub const BAND_DIAMETERS: f64 = 1.0;
/// ...and this many stepovers wide.
pub const BAND_STEPOVERS: f64 = 2.0;

/// Test switch: plan blended pieces whole, as before the band (picture comparisons only).
pub static BANDED_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How near the air (mm) a loop of the piece counts as out in it ([`banded`]).
const AIR_LOOP_GAP: f64 = 0.01;

const NOT_BLENDED_NO_WALL: &str = "there is no wall to blend to";
const NOT_BLENDED_NO_ROOM: &str = "the band round the walls fills the whole area";
const NOT_BLENDED_BEHIND: &str = "the band round the walls stands between the air and the rest";

/// `lp` as a filled region (counter-clockwise).
fn filled(lp: &Loop2) -> Region2 {
    Region2 { outer: if lp.is_ccw() { lp.clone() } else { lp.reversed() }, holes: Vec::new() }
}

/// The even-odd fill of `loops`: inside an odd number of them.
fn odd_fill<K: Regions>(kernel: &K, loops: &[Loop2]) -> Result<Vec<Region2>, ToolpathError> {
    let mut acc: Vec<Region2> = Vec::new();
    for lp in loops {
        let d = vec![filled(lp)];
        if acc.is_empty() {
            acc = d;
            continue;
        }
        let both = crate::remaining::combine(kernel, &acc, &d, BoolOp::Intersect)?;
        let any = crate::remaining::combine(kernel, &acc, &d, BoolOp::Union)?;
        acc = if both.is_empty() { any } else { crate::remaining::combine(kernel, &any, &both, BoolOp::Cut)? };
    }
    Ok(acc)
}

/// Whether one of `chains` runs all of it farther than `far` from the floor `cut` and the `air`: the
/// tool would ramp down in the stock there, with its open side a few stepovers off.
fn begins_alone(chains: &[Chain], cut: &[Region2], air: &[Region2], far: f64) -> bool {
    let off = |on: &[Region2], q: Vec2| {
        let inside = on.iter().any(|g| g.outer.contains(q) && !g.holes.iter().any(|h| h.contains(q)));
        if inside { 0.0 } else { crate::link::nearest_inside(on, q).map_or(f64::INFINITY, |p| p.dist(q)) }
    };
    chains.iter().any(|c| c.segs.iter().flat_map(|s| [s.start(), s.mid()]).all(|q| off(air, q) > far && off(cut, q) > far))
}

/// The piece cut in fronts up to a band round its walls and islands ([`BAND_DIAMETERS`] tool
/// diameters and [`BAND_STEPOVERS`] stepovers wide), then the band in blended passes from the
/// cut floor's edge to the walls, the walls' ring last. A loop of the piece out in the air
/// beside the stock (`seed`) is no wall. `Err` says why the piece is not cut so.
#[allow(clippy::too_many_arguments)]
fn banded<K: Regions>(
    kernel: &K,
    piece: &Region2,
    r: f64,
    ae: f64,
    ways: Ways<'_>,
    stop: Stop,
    reached: &dyn Fn(f64),
    air: Option<&[Region2]>,
    seed: Option<&[Region2]>,
) -> Result<Result<Piece, &'static str>, ToolpathError> {
    let w = BAND_DIAMETERS * 2.0 * r + BAND_STEPOVERS * ae;
    let air_segs: Vec<Seg2> = seed.unwrap_or(&[]).iter().flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter().copied()).collect();
    let near = |q: Vec2, segs: &[Seg2], d: f64| segs.iter().any(|sg| sg.distance_to(q) <= d);
    // A loop out in the air: each of its corners in (or on) the air, or within a hair of it.
    let air_at = |q: Vec2| {
        near(q, &air_segs, AIR_LOOP_GAP)
            || seed.unwrap_or(&[]).iter().any(|g| matches!(crate::place::place_of(kernel, g, q), Ok(RegionPlace::Inside | RegionPlace::Boundary)))
    };
    let in_air = |lp: &Loop2| !air_segs.is_empty() && lp.segs.iter().all(|sg| air_at(sg.start()) && air_at(sg.point_at(0.5)));
    let walls: Vec<&Loop2> = piece.loops().filter(|lp| !in_air(lp)).collect();
    if walls.is_empty() {
        return Ok(Err(NOT_BLENDED_NO_WALL));
    }
    // What the band takes: within `w` of a wall, on the piece's side of it.
    let mut from_walls: Vec<Region2> = Vec::new();
    for lp in &walls {
        if std::ptr::eq(*lp, &piece.outer) {
            let b = lp.segs.iter().fold(None::<(Vec2, Vec2)>, |acc, sg| {
                let bb = sg.bounds();
                Some(match acc {
                    None => (bb.min, bb.max),
                    Some((lo, hi)) => (Vec2::new(lo.x.min(bb.min.x), lo.y.min(bb.min.y)), Vec2::new(hi.x.max(bb.max.x), hi.y.max(bb.max.y))),
                })
            });
            let Some((lo, hi)) = b else { continue };
            let m = 2.0 * w + 1.0;
            let frame = Loop2::polygon(&[
                Vec2::new(lo.x - m, lo.y - m),
                Vec2::new(hi.x + m, lo.y - m),
                Vec2::new(hi.x + m, hi.y + m),
                Vec2::new(lo.x - m, hi.y + m),
            ]);
            let o = filled(lp).outer;
            from_walls.push(Region2 { outer: frame, holes: vec![o.reversed()] });
        } else {
            from_walls.push(filled(lp));
        }
    }
    let grown = crate::offset::offset_regions_until(kernel, &from_walls, w, stop)?;
    let one = std::slice::from_ref(piece);
    let zone = crate::remaining::combine(kernel, one, &grown, BoolOp::Cut)?;
    let zone: Vec<Region2> = zone.into_iter().filter(|g| area_of(g) > AIR_MIN_AREA * r * r).collect();
    if zone.is_empty() {
        return Ok(Err(NOT_BLENDED_NO_ROOM));
    }
    // Clear of the band by the tool's radius: where links in the open stock may run.
    let grown_more = crate::offset::offset_regions_until(kernel, &from_walls, w + r, stop)?;
    let clear = crate::remaining::combine(kernel, one, &grown_more, BoolOp::Cut)?;
    // And the air beside the stock, where the tool touches no stock at all.
    let clear = match seed {
        Some(sd) if !sd.is_empty() => crate::remaining::combine(kernel, &clear, sd, BoolOp::Union)?,
        _ => clear,
    };
    let band = crate::remaining::combine(kernel, one, &zone, BoolOp::Cut)?;
    let band: Vec<Region2> = band.into_iter().filter(|g| area_of(g) > TOL).collect();
    let wall_segs: Vec<Seg2> = walls.iter().flat_map(|lp| lp.segs.iter().copied()).collect();
    let on_wall = |lp: &Loop2| lp.segs.iter().all(|sg| near(sg.start(), &wall_segs, 1e-5) && near(sg.point_at(0.5), &wall_segs, 1e-5));
    // The band's passes, each band's whole, before any cut.
    let round = BLEND_ROUND_SHARE * 2.0 * r;
    let mut bands: Vec<(Region2, Vec<Loop2>, Vec<Vec<Loop2>>)> = Vec::new();
    for b in &band {
        let ends = crate::blend::Ends { to_outer: on_wall(&b.outer), to_holes: b.holes.iter().map(on_wall).collect() };
        let to: Vec<Loop2> = b.loops().filter(|lp| on_wall(lp)).cloned().collect();
        if to.is_empty() {
            // A band piece with no wall (out in the air): nothing to blend.
            continue;
        }
        let Some(levels) = crate::blend::blend_band(b, &ends, r, ae, round, stop)? else { return Ok(Err(NOT_BLENDED_WIDTH)) };
        let inner: Vec<Vec<Loop2>> = levels.iter().skip(1).take(levels.len().saturating_sub(2)).map(|p| p.loops.clone()).collect();
        bands.push((b.clone(), to, inner));
    }
    // The open stock: the whole piece's fronts, as they would be cut with no band, each less
    // its stretches in the band. A front so crosses the band's edge and stops there, never runs
    // along it (along it the tool would have the band's uncut stock beside it).
    let zp = piece_plan(kernel, piece.clone(), r, ae, ways, FrontStyle::Rounded, false, stop, reached, air)?;
    let mut fronts: Vec<Front> = Vec::with_capacity(zp.fronts.len());
    for f in zp.fronts {
        stop.check()?;
        let chains = out_of_air(kernel, f.chains, &band, stop)?;
        if chains.is_empty() {
            continue;
        }
        // Air along a stretch of a wall's loop leaves the band's stock between that air and the open
        // stock: the first front there starts in the middle of it, .1 in straight down and cutting
        // two and a half stepovers (over a clamp, the stock running out to the boundary on one side
        // of it, 2026-12-24).
        if let Some(air) = seed.filter(|s| !s.is_empty()) {
            let cut = fronts.last().map_or(&[][..], |b| b.region.as_slice());
            // A floor whose edge can't be measured to counts as beside the pass.
            let off = |on: &[Region2], q: Vec2| crate::link::nearest_inside(on, q).map_or(0.0, |p| p.dist(q));
            let gap = |q: Vec2| if cut.is_empty() { off(air, q) } else { off(air, q).min(off(cut, q)) };
            let mut on = chains.iter().flat_map(|c| c.segs.iter()).flat_map(|s| [s.start(), s.mid()]);
            if on.any(|q| gap(q) > BAND_STEPOVERS * ae + TOL) {
                return Ok(Err(NOT_BLENDED_BEHIND));
            }
            if begins_alone(&chains, cut, air, BAND_BEGIN * ae) {
                return Ok(Err(NOT_BLENDED_BEHIND));
            }
        }
        let region = crate::remaining::combine(kernel, &f.region, &zone, BoolOp::Intersect)?;
        let links = crate::remaining::combine(kernel, &f.region, &clear, BoolOp::Intersect)?;
        fronts.push(Front { region, chains, links: Some(links), ..f });
    }
    let mut pos = fronts.last().and_then(|f| f.chains.last()).and_then(|c| c.segs.last()).map_or(zp.centre, |sg| sg.end());
    // Each band from the cut edge to the walls. Swept after a level: the piece less what lies
    // between that level and the walls, and less the bands still to come.
    for (j, (b, to, levels)) in bands.iter().enumerate() {
        for loops in levels {
            stop.check()?;
            let mut edges = loops.clone();
            edges.extend(to.iter().cloned());
            let high = odd_fill(kernel, &edges)?;
            let high = crate::remaining::combine(kernel, &high, std::slice::from_ref(b), BoolOp::Intersect)?;
            let mut uncut = high;
            uncut.extend(bands.iter().skip(j + 1).map(|(later, _, _)| later.clone()));
            let region = if uncut.is_empty() { vec![piece.clone()] } else { crate::remaining::combine(kernel, one, &uncut, BoolOp::Cut)? };
            // Climb (M03: the material on the tool's right): the level's higher side (the walls,
            // uncut) is on its left, so it runs the other way.
            let chains: Vec<Chain> = loops.iter().map(|lp| Chain { segs: lp.reversed().segs, closed: true }).collect();
            let chains = match seed {
                Some(sd) => out_of_air(kernel, chains, sd, stop)?,
                None => chains,
            };
            if chains.is_empty() {
                continue;
            }
            // The open stock between the bands can be scraps no front began in, with the air past a band.
            if seed.is_some_and(|air| !air.is_empty() && begins_alone(&chains, fronts.last().map_or(&[][..], |f| &f.region), air, BAND_BEGIN * ae)) {
                return Ok(Err(NOT_BLENDED_BEHIND));
            }
            let chains = order(chains, &mut pos);
            fronts.push(Front { region, chains, width: ae, rounding: 0.0, links: None, post: None });
        }
    }
    let whole = |lp: &Loop2| Chain { segs: lp.segs.clone(), closed: true };
    let ring: Vec<Chain> = piece.loops().map(whole).collect();
    let ring = match seed {
        Some(sd) => out_of_air(kernel, ring, sd, stop)?,
        None => ring,
    };
    let ring = order(ring, &mut pos);
    reached(area_of(piece));
    Ok(Ok(Piece {
        region: piece.clone(),
        centre: zp.centre,
        helix: zp.helix,
        fronts,
        ring,
        unreached: zp.unreached,
        // The band's own passes run there.
        closed_in: Vec::new(),
        closed_by: 0,
        ridge: None,
        land: None,
        seed: zp.seed,
        open: Vec::new(),
        blended: true,
        not_blended: None,
    }))
}

/// What one blended level cuts: the region swept once it is cut, and its chains.
type BlendedFront = (Vec<Region2>, Vec<Chain>);

/// Why a piece of a [`FrontStyle::Blend`] clearing was cut in fronts instead (a Note on it, so
/// the programmer reads why the passes look different there).
const NOT_BLENDED_ISLANDS: &str = "a closed area with islands is not blended yet";
const NOT_BLENDED_NO_HELIX: &str = "there is no entry helix to blend out from";
const NOT_BLENDED_WIDTH: &str = "the blended passes could not keep the width of cut here";
const NOT_BLENDED_SPLIT: &str = "the blended passes would split into separate loops here";

/// The blended passes of `piece` ([`crate::blend::blend_from_edge`]) as fronts, and the finish
/// ring's chains; `None` when the piece is cut in fronts instead.
///
/// - From outside the stock (`seed`), with islands: from the outer edge in, the islands last
///   (the ring).
/// - From outside the stock with no island: from the outer edge in toward a circle of
///   [`BLEND_CENTRE_SHARE`] of the radius round the piece's deepest point, that circle cut last.
/// - Entered by the helix (`helix` round `centre`), no island: from the helix's circle out to the
///   wall, each pass one loop round the helix (else fronts), untrimmed (the trim reads what was
///   cut from the edge in).
///
/// Every pass climbs (M03: the material on the tool's right): from the edge in a pass runs against
/// the wall's way round, from the helix out with it.
#[allow(clippy::too_many_arguments)]
fn blended_fronts<K: Regions>(
    kernel: &K,
    piece: &Region2,
    r: f64,
    ae: f64,
    centre: Vec2,
    helix: f64,
    seed: Option<&[Region2]>,
    stop: Stop,
) -> Result<Result<(Vec<BlendedFront>, Vec<Chain>), &'static str>, ToolpathError> {
    let outer_ccw = piece.outer.is_ccw();
    let round = BLEND_ROUND_SHARE * 2.0 * r;
    let as_hole = |c: Loop2| if c.is_ccw() == outer_ccw { c.reversed() } else { c };
    let rings = |loops: Vec<Chain>| -> Result<Vec<Chain>, ToolpathError> {
        match seed {
            Some(s) => out_of_air(kernel, loops, s, stop),
            None => Ok(loops),
        }
    };
    let whole = |lp: &Loop2| Chain { segs: lp.segs.clone(), closed: true };
    let Some(sd) = seed else {
        // Inside out from the helix.
        if !piece.holes.is_empty() {
            return Ok(Err(NOT_BLENDED_ISLANDS));
        }
        if !(helix > 0.0) {
            return Ok(Err(NOT_BLENDED_NO_HELIX));
        }
        let blended = Region2 { outer: piece.outer.clone(), holes: vec![as_hole(Loop2::circle(centre, helix))] };
        let Some(levels) = crate::blend::blend_from_edge(&blended, r, ae, round, &[], false, stop)? else { return Ok(Err(NOT_BLENDED_WIDTH)) };
        if levels.len() < 2 {
            return Ok(Err(NOT_BLENDED_WIDTH));
        }
        let inner = &levels[1..levels.len() - 1];
        if !inner.iter().all(|p| matches!(p.loops.as_slice(), [l] if l.is_ccw() == outer_ccw && l.contains(centre))) {
            return Ok(Err(NOT_BLENDED_SPLIT));
        }
        let fronts = inner
            .iter()
            .rev()
            .map(|p| (p.loops.iter().map(|l| Region2 { outer: l.clone(), holes: Vec::new() }).collect(), p.loops.iter().map(whole).collect()))
            .collect();
        return Ok(Ok((fronts, rings(piece.loops().map(whole).collect())?)));
    };
    // From the edge in, toward the islands or the circle round the deepest point.
    let (blended, own_centre) = if piece.holes.is_empty() {
        let Some((at, depth)) = deepest_point(piece, r, stop)?.into_iter().find(|&(_, d)| d > 0.0) else { return Ok(Err(NOT_BLENDED_WIDTH)) };
        let rho = (BLEND_CENTRE_SHARE * r).min(0.5 * depth);
        if !(rho > 0.0) {
            return Ok(Err(NOT_BLENDED_WIDTH));
        }
        (Region2 { outer: piece.outer.clone(), holes: vec![as_hole(Loop2::circle(at, rho))] }, true)
    } else {
        (piece.clone(), false)
    };
    let air_at = |q: Vec2| sd.iter().any(|g| g.outer.contains(q) && !g.holes.iter().any(|h| h.contains(q)));
    let Some(levels) = crate::blend::blend_from_edge(&blended, r, ae, round, &air_edge(Some(sd)), true, stop)? else {
        return Ok(Err(NOT_BLENDED_WIDTH));
    };
    if levels.len() < 2 {
        return Ok(Err(NOT_BLENDED_WIDTH));
    }
    // The levels between the edge and the islands; the circle round the deepest point is cut too,
    // run as the levels before it.
    let mut inner: Vec<crate::blend::Pass> = levels[1..levels.len() - 1].to_vec();
    if own_centre && let Some(last) = levels.last() {
        let mut p = last.clone();
        p.loops = p.loops.iter().map(|l| l.reversed()).collect();
        p.runs = None;
        inner.push(p);
    }
    if !inner.iter().all(|p| p.loops.iter().all(|l| l.is_ccw() == outer_ccw)) {
        return Ok(Err(NOT_BLENDED_SPLIT));
    }
    // Rings wholly in the air beside the stock cut nothing.
    let in_air = |p: &crate::blend::Pass| p.loops.iter().flat_map(|l| l.segs.iter()).all(|sg| air_at(sg.start()));
    let mut fronts = Vec::new();
    for p in &inner {
        if p.runs.is_none() && in_air(p) {
            continue;
        }
        let region = vec![Region2 { outer: piece.outer.clone(), holes: p.loops.iter().map(|l| l.reversed()).collect() }];
        let chains: Vec<Chain> = match &p.runs {
            None => p.loops.iter().map(whole).collect(),
            // A run wholly in the air beside the stock cuts nothing either.
            Some(runs) => runs
                .iter()
                .filter(|r| !r.iter().all(|sg| air_at(sg.start()) && air_at(sg.end())))
                .map(|r| Chain { segs: merge_runs(r, false), closed: false })
                .collect(),
        };
        // Nor do the stretches of a pass out in the air beside the stock (George 2026-12-16):
        // the pass starts and ends at the stock's edge.
        let chains = out_of_air(kernel, chains, sd, stop)?;
        if chains.is_empty() {
            continue;
        }
        // Climb (with M03 the material on the tool's right): the floor still to cut lies inside
        // the pass, so it runs against the wall's way round.
        let chains = chains.into_iter().map(|c| Chain { segs: Loop2 { segs: c.segs }.reversed().segs, closed: c.closed }).collect();
        fronts.push((region, chains));
    }
    Ok(Ok((fronts, rings(piece.loops().map(whole).collect())?)))
}

/// One way to plan a piece its own way ([`with_channels`], [`with_lane`]): `None` where the piece
/// is not one for it.
type Way<K> = fn(&K, &Region2, f64, f64, Ways<'_>, Stop, &dyn Fn(f64), Option<&[Region2]>) -> Result<Option<Piece>, ToolpathError>;

/// The passes for `piece`. `lanes` lets a long corridor be cut along its length ([`with_lane`]):
/// not for passes cut both ways, which have no way back to save (such lanes took a quarter to a
/// third longer there, 2026-12-24).
#[allow(clippy::too_many_arguments)]
fn piece_plan<K: Regions>(
    kernel: &K,
    piece: Region2,
    r: f64,
    ae: f64,
    ways: Ways<'_>,
    style: FrontStyle,
    lanes: bool,
    stop: Stop,
    reached: &dyn Fn(f64),
    air: Option<&[Region2]>,
) -> Result<Piece, ToolpathError> {
    let mut planned = None;
    if style == FrontStyle::Sharp {
        for way in std::iter::once(with_channels::<K> as Way<K>).chain(lanes.then_some(with_lane::<K> as Way<K>)) {
            match way(kernel, &piece, r, ae, ways, stop, reached, air) {
                Ok(Some(p)) => {
                    planned = Some(p);
                    break;
                }
                Ok(None) | Err(ToolpathError::Kernel(_)) => {}
                Err(e) => return Err(e),
            }
        }
    }
    let mut planned = match planned {
        Some(p) => p,
        None => {
            let p = piece_plan_whole(kernel, piece, r, ae, ways, style, stop, reached, air)?;
            if style == FrontStyle::Sharp { from_one_side(kernel, p, r, ae, ways, stop)? } else { p }
        }
    };
    if style == FrontStyle::Sharp {
        let walls = boundary_segs(std::slice::from_ref(&planned.region));
        for front in &mut planned.fronts {
            for chain in &mut front.chains {
                chain.segs = filleted(std::mem::take(&mut chain.segs), CORNER_ROUND * r, &walls);
                chain.segs = looped(std::mem::take(&mut chain.segs), CORNER_ROUND * r, &planned.region, &walls);
            }
        }
    }
    Ok(planned)
}

/// The passes from one patch of air are taken only at this share of the length of those from all of
/// them, or less: about as long, the ones from all have shorter ways between.
const ONE_SIDE_LEAST: f64 = 0.9;

/// Passes no longer than this many times the shortest there could be (the stock's area over the
/// side load) are not worth planning again from one patch of air: those from one came out at 1.0 to
/// 1.2 of it, and those they were better than at 1.7 to 2.1 (2026-12-24).
const ONE_SIDE_WORTH: f64 = 1.3;

/// `planned`, whose passes grow from several patches of air at once, or the passes that grow from the
/// largest of them alone where those are shorter. Growing from all, every pass is as narrow as the
/// one that must be narrowest (round a small hole, each circle wider than the last), and the
/// tool goes to and fro between them: a block faced off over a part with a hole cut before it
/// took 167 in and 9 starts for 47 in of stock (George's part 9, 2026-12-24).
fn from_one_side<K: Regions>(kernel: &K, planned: Piece, r: f64, ae: f64, ways: Ways<'_>, stop: Stop) -> Result<Piece, ToolpathError> {
    let Some(seed) = planned.seed.as_deref().filter(|s| s.len() > 1) else { return Ok(planned) };
    let stock = area_of(&planned.region) - seed.iter().map(area_of).sum::<f64>();
    let length = way_length(&planned, r, ae);
    if length <= ONE_SIDE_WORTH * stock / ae {
        return Ok(planned);
    }
    let Some(widest) = seed.iter().max_by(|a, b| area_of(a).total_cmp(&area_of(b))) else { return Ok(planned) };
    let sound = |p: &Piece| p.unreached.is_none() && p.fronts.iter().all(|f| f.post.is_none());
    let one =
        match piece_plan_whole(kernel, planned.region.clone(), r, ae, ways, FrontStyle::Sharp, stop, &|_| {}, Some(std::slice::from_ref(widest))) {
            Ok(p) if p.seed.is_some() && (sound(&p) || !sound(&planned)) => {
                Piece { open: seed.iter().filter(|s| !std::ptr::eq(*s, widest)).cloned().collect(), ..p }
            }
            Ok(_) | Err(ToolpathError::Kernel(_)) => return Ok(planned),
            Err(e) => return Err(e),
        };
    Ok(if way_length(&one, r, ae) < ONE_SIDE_LEAST * length { one } else { planned })
}

/// The length of `p`'s passes (mm), each start away from where the last pass ended as long as it
/// takes ([`RING_STRETCH`]).
fn way_length(p: &Piece, r: f64, ae: f64) -> f64 {
    let mut at = p.centre;
    let mut sum = 0.0;
    for c in p.fronts.iter().flat_map(|f| &f.chains).chain(&p.ring) {
        let (Some(a), Some(b)) = (c.segs.first(), c.segs.last()) else { continue };
        if a.start().dist(at) > BESIDE_STEPOVERS * ae {
            sum += RING_STRETCH * 2.0 * r;
        }
        sum += c.segs.iter().map(|s| s.length()).sum::<f64>();
        at = b.end();
    }
    sum
}

/// `segs` with each sharp turn towards the cleared floor (to the left: a front's region lies on
/// its left) rounded to radius `rho` where the rounding fits on both moves (George 2026-12-16,
/// "sharp corners slow the control, use radii by tool diameter"). The rounding cuts inside the
/// corner, so it never leaves the front's region; the sliver it leaves (at most `0.41 rho` deep
/// at a square corner) is the next front's. A corner on one of `walls` is left sharp.
fn filleted(segs: Vec<Seg2>, rho: f64, walls: &[Seg2]) -> Vec<Seg2> {
    if !(rho > 0.0) || segs.len() < 2 {
        return segs;
    }
    let mut out: Vec<Seg2> = Vec::with_capacity(segs.len() + 8);
    let mut it = segs.into_iter();
    let Some(mut prev) = it.next() else { return out };
    for next in it {
        // A corner on the wall is where a later pass may start (on floor this one cut there):
        // kept sharp.
        let on_wall = walls.iter().any(|w| w.distance_to(prev.end()) <= 1e-6);
        match if on_wall { None } else { fillet_left(prev, next, rho) } {
            Some((a, arc, b)) => {
                out.push(a);
                out.push(arc);
                prev = b;
            }
            None => {
                out.push(prev);
                prev = next;
            }
        }
    }
    out.push(prev);
    out
}

/// `segs` with each hairpin, where a pass stops, turns back on itself and runs round a small U to
/// carry on beside where it stopped, made one smooth loop instead (George 2026-12-17: "the rad is
/// backwards in the cut", drawn as a loop out to the side): from where the pass stopped, round
/// over the top (radius `c` plus half the step across) out past where the next pass starts,
/// down, round the bottom (radius `c`) back, and up into the next pass, crossing the top: an
/// alpha loop, never stopping to turn back. Kept as it was where the loop would leave the tool
/// centres' `region` (its edge `walls`).
fn looped(segs: Vec<Seg2>, c: f64, region: &Region2, walls: &[Seg2]) -> Vec<Seg2> {
    if !(c > 0.0) || segs.len() < 2 {
        return segs;
    }
    // In the region or on its edge (a pass along a wall runs on it).
    let inside = |p: Vec2| {
        walls.iter().any(|w| w.distance_to(p) <= 1e-6)
            || (crate::grow::winding(&region.outer, p) != 0 && region.holes.iter().all(|h| crate::grow::winding(h, p) == 0))
    };
    let mut out: Vec<Seg2> = Vec::with_capacity(segs.len() + 8);
    let mut i = 0;
    while i < segs.len() {
        let s = segs[i];
        // The U: the arcs after `s` about one centre (a feed change can split one arc).
        let mut j = i + 1;
        let mut turned = 0.0;
        let mut u_radius = f64::INFINITY;
        while let Some(Seg2::Arc { center, radius, sweep, .. }) = segs.get(j).copied() {
            let same = match segs.get(i + 1).copied() {
                Some(Seg2::Arc { center: c0, radius: r0, .. }) => center.dist(c0) < 1e-6 && (radius - r0).abs() < 1e-6,
                _ => false,
            };
            if !same {
                break;
            }
            turned += sweep;
            u_radius = radius;
            j += 1;
        }
        if j > i + 1
            && let (Some(first), Some(last)) = (segs.get(i + 1), segs.get(j - 1))
            && let (Some(h), Some(t0), Some(t1)) = (s.end_tangent().normalized(), first.start_tangent().normalized(), last.end_tangent().normalized())
            && h.dot(t0) < HAIRPIN_COS
            && h.dot(t1) > -HAIRPIN_COS
            && f64::abs(turned) > std::f64::consts::FRAC_PI_2
            && u_radius <= 2.0 * c
            && let Some(loop_segs) = alpha_loop(s.end(), last.end(), h, c)
            && loop_segs.iter().all(|l| (0..=8).all(|k| inside(l.point_at(f64::from(k) / 8.0))))
        {
            out.push(s);
            out.extend(loop_segs);
            i = j;
            continue;
        }
        out.push(s);
        i += 1;
    }
    out
}

/// How far back a pass must turn to be a hairpin for [`looped`]: the cosine of the turn (150°).
const HAIRPIN_COS: f64 = -0.866;

/// The loop of [`looped`] from `p1` (heading `h`, a unit vector) to `p2` heading `h` again, `None`
/// when `p2` is not beside `p1`.
fn alpha_loop(p1: Vec2, p2: Vec2, h: Vec2, c: f64) -> Option<Vec<Seg2>> {
    let w = p2 - p1;
    let along = w.dot(h);
    let side = w - h * along;
    let d = side.length();
    if d < TOL {
        return None;
    }
    // Out past `p2`'s side and back: `u` points across from `p1` towards `p2`.
    let u = side * (1.0 / d);
    let sense = if h.cross(u) > 0.0 { 1.0 } else { -1.0 };
    let a = c + d / 2.0;
    let pi = std::f64::consts::PI;
    let angle = |v: Vec2| v.y.det_atan2(v.x);
    // Over the top, across past `p2`.
    let top_c = p1 + u * a;
    let top = Seg2::Arc { center: top_c, radius: a, start: angle(u * -1.0), sweep: sense * pi };
    let q = p1 + u * (2.0 * a);
    // Down, as far as the bottom turn's radius.
    let down = c;
    let q2 = q - h * down;
    let mid = Seg2::Line { a: q, b: q2 };
    // Round the bottom, back towards `p2`.
    let bot_c = q2 - u * c;
    let bottom = Seg2::Arc { center: bot_c, radius: c, start: angle(u), sweep: sense * pi };
    let q3 = q2 - u * (2.0 * c);
    // Up into the next pass.
    let up_len = down + along;
    if up_len <= TOL || q3.dist(p2 - h * up_len) > 1e-6 {
        return None;
    }
    Some(vec![top, mid, bottom, Seg2::Line { a: q3, b: p2 }])
}

/// The least turn (radians) rounded by [`filleted`]; and the most (a near reversal is left).
const FILLET_TURN: (f64, f64) = (0.17, 2.9);

/// `a` ending where `b` starts, turning left there by between [`FILLET_TURN`]: `a` cut short, the
/// rounding arc of radius `rho`, and `b` cut short; `None` where the turn is outside that range,
/// either move is not a line or an arc, or the rounding does not fit on both.
fn fillet_left(a: Seg2, b: Seg2, rho: f64) -> Option<(Seg2, Seg2, Seg2)> {
    let v = a.end();
    if v.dist(b.start()) > TOL {
        return None;
    }
    let (ta, tb) = (a.end_tangent().normalized()?, b.start_tangent().normalized()?);
    let turn = ta.cross(tb).det_atan2(ta.dot(tb));
    if !(turn > FILLET_TURN.0 && turn < FILLET_TURN.1) {
        return None;
    }
    // Each move's curve moved `rho` to its left; the rounding's centre is where they cross
    // nearest the corner.
    let shifted = |s: &Seg2| -> Option<Curve> {
        match *s {
            Seg2::Line { a, b } => {
                let d = (b - a).normalized()?;
                let n = Vec2::new(-d.y, d.x) * rho;
                Some(Curve::Line(a + n, d))
            }
            Seg2::Arc { center, radius, sweep, .. } => {
                let r = if sweep > 0.0 { radius - rho } else { radius + rho };
                (r > TOL).then_some(Curve::Circle(center, r))
            }
            _ => None,
        }
    };
    let (ca, cb) = (shifted(&a)?, shifted(&b)?);
    let c = crossings(ca, cb).into_iter().min_by(|p, q| p.dist(v).total_cmp(&q.dist(v)))?;
    if c.dist(v) > 4.0 * rho {
        return None;
    }
    let (a2, ta_pt) = cut_end_at(a, c)?;
    let (b2, tb_pt) = cut_start_at(b, c)?;
    let a0 = (ta_pt - c).y.det_atan2((ta_pt - c).x);
    let a1 = (tb_pt - c).y.det_atan2((tb_pt - c).x);
    let mut sweep = a1 - a0;
    while sweep <= 0.0 {
        sweep += std::f64::consts::TAU;
    }
    // The rounding turns about as far as the corner does (the arcs' own turning between the
    // corner and the touching points adds a little either way).
    if !(sweep < std::f64::consts::PI && (sweep - turn).abs() < 0.5) {
        return None;
    }
    Some((a2, Seg2::Arc { center: c, radius: rho, start: a0, sweep }, b2))
}

#[derive(Clone, Copy)]
enum Curve {
    /// Through a point along a unit direction.
    Line(Vec2, Vec2),
    Circle(Vec2, f64),
}

/// Where two curves cross (none where they don't, or are the same).
fn crossings(a: Curve, b: Curve) -> Vec<Vec2> {
    match (a, b) {
        (Curve::Line(p, d), Curve::Line(q, e)) => {
            let den = d.cross(e);
            if den.abs() < 1e-12 {
                return Vec::new();
            }
            let t = (q - p).cross(e) / den;
            vec![p + d * t]
        }
        (Curve::Line(p, d), Curve::Circle(c, r)) | (Curve::Circle(c, r), Curve::Line(p, d)) => {
            let f = p - c;
            let bq = f.dot(d);
            let disc = bq * bq - (f.dot(f) - r * r);
            if disc < 0.0 {
                return Vec::new();
            }
            let s = disc.sqrt();
            vec![p + d * (-bq - s), p + d * (-bq + s)]
        }
        (Curve::Circle(c0, r0), Curve::Circle(c1, r1)) => {
            let dv = c1 - c0;
            let d = dv.length();
            if d < 1e-12 || d > r0 + r1 || d < (r0 - r1).abs() {
                return Vec::new();
            }
            let x = (d * d + r0 * r0 - r1 * r1) / (2.0 * d);
            let h = (r0 * r0 - x * x).max(0.0).sqrt();
            let u = dv * (1.0 / d);
            let m = c0 + u * x;
            let n = Vec2::new(-u.y, u.x) * h;
            vec![m + n, m - n]
        }
    }
}

/// The share of `s` (a line or an arc) up to the foot of `c` on it, and that foot; `None` when the
/// foot is not inside `s` or leaves less than a hair of it.
fn cut_end_at(s: Seg2, c: Vec2) -> Option<(Seg2, Vec2)> {
    match s {
        Seg2::Line { a, b } => {
            let d = b - a;
            let t = (c - a).dot(d) / d.dot(d);
            (t > 1e-3 && t < 1.0).then(|| (Seg2::Line { a, b: a + d * t }, a + d * t))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let f = arc_param(c - center, start, sweep)?;
            let p = center + Vec2::new((start + sweep * f).det_cos(), (start + sweep * f).det_sin()) * radius;
            (f > 1e-3).then_some((Seg2::Arc { center, radius, start, sweep: sweep * f }, p))
        }
        _ => None,
    }
}

/// [`cut_end_at`] from the other end: the share of `s` from the foot of `c` on.
fn cut_start_at(s: Seg2, c: Vec2) -> Option<(Seg2, Vec2)> {
    match s {
        Seg2::Line { a, b } => {
            let d = b - a;
            let t = (c - a).dot(d) / d.dot(d);
            (t > 0.0 && t < 1.0 - 1e-3).then(|| (Seg2::Line { a: a + d * t, b }, a + d * t))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let f = arc_param(c - center, start, sweep)?;
            let a0 = start + sweep * f;
            let p = center + Vec2::new(a0.det_cos(), a0.det_sin()) * radius;
            (f < 1.0 - 1e-3).then_some((Seg2::Arc { center, radius, start: a0, sweep: sweep * (1.0 - f) }, p))
        }
        _ => None,
    }
}

/// Where direction `d` (from an arc's centre) falls along the arc `start`, `sweep`, from 0 to 1.
fn arc_param(d: Vec2, start: f64, sweep: f64) -> Option<f64> {
    if sweep == 0.0 {
        return None;
    }
    let ang = d.y.det_atan2(d.x);
    let mut off = (ang - start) * sweep.signum();
    off = off.rem_euclid(std::f64::consts::TAU);
    let f = off / sweep.abs();
    (f > 0.0 && f < 1.0).then_some(f)
}

/// The widest narrow channel cut in circling passes: a tool-centre width under twice this many
/// tool radii (a slot under two diameters wide).
const CHANNEL_RADII: f64 = 1.0;

/// A narrow channel's least length, in tool diameters, for circling passes (shorter narrow bits,
/// such as a sharp corner's tip, are left to the fronts).
const CHANNEL_LENGTH: f64 = 1.0;

/// The long axis of a narrow region: a point on it, its direction, how far the region runs along
/// it either way from the point, and the farthest it reaches to the side.
struct Axis {
    mu: Vec2,
    u: Vec2,
    lo: f64,
    hi: f64,
    across: f64,
}

/// The long axis of `g`'s outline points.
fn long_axis(g: &Region2) -> Axis {
    let pts: Vec<Vec2> = g.outer.segs.iter().flat_map(|s| [s.start(), s.mid()]).collect();
    let mu = pts.iter().fold(Vec2::new(0.0, 0.0), |a, q| a + *q) * (1.0 / pts.len().max(1) as f64);
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for q in &pts {
        let d = *q - mu;
        sxx += d.x * d.x;
        sxy += d.x * d.y;
        syy += d.y * d.y;
    }
    let th = 0.5 * (2.0 * sxy).det_atan2(sxx - syy);
    let u = Vec2::new(th.det_cos(), th.det_sin());
    let across = pts.iter().map(|q| (*q - mu).cross(u).abs()).fold(0.0_f64, f64::max);
    let (lo, hi) = pts.iter().map(|q| (*q - mu).dot(u)).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
    Axis { mu, u, lo, hi, across }
}

/// How many places along a narrow region [`open_sided`] looks beside.
const SIDE_STATIONS: usize = 9;

/// The fewest of those places that can say: with only one or two in the stock it stays a slot.
const SIDE_LOOKED: usize = 3;

/// How much of a narrow region's length has air along one side of it before it is no slot.
const SIDE_OPEN: f64 = 0.8;

/// Whether the narrow region `g` is open to the air along one side, so no slot: the strip of stock
/// past a part's edge, with the air beside it, is cut in one pass along it. (A clamp's end, .1 in
/// of stock past it: 78 circles were worked out up each strip, 2026-12-23.) Looked at every tenth
/// of its length where its long axis is in the stock at all, and open only when nearly all of
/// those have air on the same side: a slot whose one wall ends part way, or whose mouth is open
/// left and right, is still a slot (Verify Vera, 2026-12-23).
fn open_sided<K: Regions>(kernel: &K, g: &Region2, axis: &Axis, air: &[Region2]) -> Result<bool, ToolpathError> {
    let outside = |region: &Region2, q: Vec2| Ok::<_, ToolpathError>(crate::place::place_of(kernel, region, q)? == RegionPlace::Outside);
    let side = Vec2::new(-axis.u.y, axis.u.x) * (0.9 * axis.across);
    let (mut looked, mut open) = (0usize, [0usize; 2]);
    for k in 1..=SIDE_STATIONS {
        let f = k as f64 / (SIDE_STATIONS + 1) as f64;
        let on = axis.mu + axis.u * (axis.lo + f * (axis.hi - axis.lo));
        if outside(g, on)? {
            continue;
        }
        looked += 1;
        for (n, way) in open.iter_mut().zip([side, side * -1.0]) {
            for a in air {
                if !outside(a, on + way)? {
                    *n += 1;
                    break;
                }
            }
        }
    }
    Ok(looked >= SIDE_LOOKED && open.iter().any(|n| *n as f64 >= SIDE_OPEN * looked as f64))
}

/// How much (mm) wider than exact the parts of a piece that are no channel may be read.
const CHANNEL_HAIR: f64 = 1e-3;

/// `piece` cut like Fusion where it has narrow straight channels (George 2026-12-16): the fronts
/// clear the rest, then each channel is cut from its mouth in passes that are circles walking up
/// it (a disk at a time, each a stepover beyond the last), not flat sweeps wall to wall, which
/// load the tool far past the limit in a slot. `None` where the piece has no such channel, or its
/// rest is not one piece, or the fronts don't reach all of it.
#[allow(clippy::too_many_arguments)]
fn with_channels<K: Regions>(
    kernel: &K,
    piece: &Region2,
    r: f64,
    ae: f64,
    ways: Ways<'_>,
    stop: Stop,
    reached: &dyn Fn(f64),
    air: Option<&[Region2]>,
) -> Result<Option<Piece>, ToolpathError> {
    let one = std::slice::from_ref(piece);
    let rc = CHANNEL_RADII * r;
    let shrunk = offset_regions_until(kernel, one, -rc, stop)?;
    if shrunk.is_empty() {
        return Ok(None);
    }
    let opened = offset_regions_until(kernel, &shrunk, rc, stop)?;
    // The opened piece runs along the piece's own walls nearly everywhere and leaves them at a
    // tangent, where nothing tells quickly which is inside: a hair wider, it crosses them.
    let narrow = match crate::dilate::combine(one, &opened, BoolOp::Cut) {
        Some(n) => n,
        None => {
            let wider = offset_regions_until(kernel, &shrunk, rc + CHANNEL_HAIR, stop)?;
            match crate::dilate::combine(one, &wider, BoolOp::Cut) {
                Some(n) => n,
                None => cut(kernel, one, &opened)?,
            }
        }
    };
    // The narrow parts long enough to be channels, straight, and walled on both sides.
    let mut chans: Vec<(Region2, Axis)> = Vec::new();
    for g in narrow {
        if area_of(&g) < 2.0 * rc * CHANNEL_LENGTH * 2.0 * r {
            continue;
        }
        let axis = long_axis(&g);
        if let Some(a) = air
            && open_sided(kernel, &g, &axis, a)?
        {
            continue;
        }
        // Straight and long: no wider than the channel anywhere.
        if axis.across > rc + ae || axis.hi - axis.lo < 2.0 * r * CHANNEL_LENGTH {
            return Ok(None);
        }
        chans.push((g, axis));
    }
    if chans.is_empty() {
        return Ok(None);
    }
    let main = cut(kernel, one, &chans.iter().map(|c| c.0.clone()).collect::<Vec<_>>())?;
    let [main] = main.as_slice() else { return Ok(None) };
    // The air beside the stock is only reached through a channel: it is the way in, not the last cut.
    if let Some(a) = air {
        let holds = |of: &Region2| -> Result<bool, ToolpathError> {
            Ok(crate::remaining::combine(kernel, a, std::slice::from_ref(of), BoolOp::Intersect)?.iter().any(|g| area_of(g) > AIR_MIN_AREA * r * r))
        };
        if !holds(main)? && holds(piece)? {
            return Ok(None);
        }
    }
    let walls: Vec<Seg2> = piece.loops().flat_map(|lp| lp.segs.iter().copied()).collect();
    let wall_distance = |q: Vec2| walls.iter().map(|s| s.distance_to(q)).fold(f64::INFINITY, f64::min);
    let main_segs: Vec<Seg2> = main.loops().flat_map(|lp| lp.segs.iter().copied()).collect();
    // Every channel's circles and the way up it, worked out before anything is cut: no fronts
    // and no booleans for a channel the circles don't fill.
    let mut circles: Vec<(Vec2, f64, Vec2)> = Vec::new();
    for (_, axis) in &chans {
        let Axis { mu, mut u, lo, hi, .. } = *axis;
        // From the mouth: the end nearer the rest of the piece.
        let near = |q: Vec2| main_segs.iter().map(|s| s.distance_to(q)).fold(f64::INFINITY, f64::min);
        let (mut s0, mut s1) = (lo, hi);
        if near(mu + u * hi) < near(mu + u * lo) {
            u = u * -1.0;
            (s0, s1) = (-hi, -lo);
        }
        let end = s1 - wall_distance(mu);
        let mut at = s0;
        let mut last = false;
        while !last {
            stop.check()?;
            if at >= end {
                at = end;
                last = true;
            }
            let c = mu + u * at;
            at += ae;
            let d = wall_distance(c);
            if d > TOL {
                // A whole circle a hair inside the walls, cut round once, its back half over
                // floor already cut (Fusion's loops up a slot).
                circles.push((c, d * (1.0 - 1e-3), u));
            }
        }
    }
    // Every wall point of every channel inside a disk (the kernel takes no boolean of the rest's
    // fitted edges with the piece here).
    for sg in chans.iter().flat_map(|(ch, _)| ch.outer.segs.iter()) {
        for i in 0..=8 {
            let q = sg.point_at(i as f64 / 8.0);
            if wall_distance(q) <= 1e-6 && !circles.iter().any(|(c, rho, _)| q.dist(*c) <= rho + ae.min(r)) {
                return Ok(None);
            }
        }
    }
    let p = piece_plan_whole(kernel, main.clone(), r, ae, ways, FrontStyle::Sharp, stop, reached, air)?;
    if p.unreached.is_some() || p.blended {
        return Ok(None);
    }
    // The fronts reached all of the rest: it is cut, and its own outline (exact booleans of the
    // piece) is what the kernel takes in a union with a disk (a front's grown edges it may not).
    if p.fronts.is_empty() {
        return Ok(None);
    }
    let mut prev = vec![main.clone()];
    let mut fronts = p.fronts;
    let mut pos = fronts.last().and_then(|f| f.chains.last()).and_then(|c| c.segs.last()).map_or(p.centre, |s| s.end());
    for &(c, rho, u) in &circles {
        stop.check()?;
        let next = crate::remaining::combine(kernel, &prev, &[disk(c, rho)], BoolOp::Union)?;
        let (next, gained) = tidy_and_chains(kernel, next, &prev)?;
        if gained.is_empty() {
            continue;
        }
        // Counter-clockwise from its back: the stock outside it on the right, a climb cut.
        let back = u.y.det_atan2(u.x) + std::f64::consts::PI;
        let circle =
            Chain { segs: split_full_circles(vec![Seg2::Arc { center: c, radius: rho, start: back, sweep: std::f64::consts::TAU }]), closed: true };
        let Some(end) = circle.segs.last().map(|s| s.end()) else { continue };
        pos = end;
        fronts.push(Front { region: next.clone(), chains: vec![circle], width: ae, rounding: 0.0, links: None, post: None });
        prev = next;
    }
    let loops: Vec<Chain> = piece.loops().map(|lp| Chain { segs: lp.segs.clone(), closed: true }).collect();
    let loops = match &p.seed {
        Some(s) => out_of_air(kernel, loops, s, stop)?,
        None => loops,
    };
    let ring = order(loops, &mut pos);
    reached(area_of(piece));
    Ok(Some(Piece {
        region: piece.clone(),
        centre: p.centre,
        helix: p.helix,
        fronts,
        ring,
        unreached: None,
        closed_in: p.closed_in,
        closed_by: p.closed_by,
        ridge: None,
        land: None,
        seed: p.seed,
        open: Vec::new(),
        blended: false,
        not_blended: p.not_blended,
    }))
}

/// The radius of the circles a lane is cut in, in tool radii ([`with_lane`]).
const LANE_RADIUS: f64 = 0.75;

/// How many times longer than it is wide a corridor must be for a lane.
const LANE_LONG: f64 = 2.0;

/// How many places along a corridor [`lane`] looks at.
const LANE_STATIONS: usize = 40;

/// The share of a corridor's length that must have walls, not air, beside it.
const LANE_WALLED: f64 = 0.8;

/// How far in from the air, in tool radii, stock is taken off before the corridors behind it: more
/// than a blank usually stands out past the part, and never through a block to the floor behind
/// it (its two sides are at least this far apart for the tool's centre).
const MOUTH: f64 = 2.0;

/// `piece`, its stock having corridors for a lane ([`with_lane`]) joined by the stock standing out
/// round the part, or by one another, in parts: first all but the corridors, then each of those by
/// itself, with the floor it opens to as its air. That floor is only air once the first parts are
/// cut: the caller sees to it. `None` for a piece that is one corridor already or has none, and
/// where the parts don't add up to the piece.
#[allow(clippy::type_complexity)]
fn by_corridor<K: Regions>(
    kernel: &K,
    piece: &Region2,
    r: f64,
    ae: f64,
    air: &[Region2],
    stop: Stop,
) -> Result<Option<Vec<(Region2, Option<Vec<Region2>>)>>, ToolpathError> {
    stop.check()?;
    let one = std::slice::from_ref(piece);
    let both = |a: &[Region2], b: &[Region2], op: BoolOp| kernel.region_boolean(a, b, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel);
    let area = |of: &[Region2]| of.iter().map(area_of).sum::<f64>();
    let lost = AIR_MIN_AREA * r * r;
    let seed = both(air, one, BoolOp::Intersect)?;
    if seed.is_empty() {
        return Ok(None);
    }
    let stock = cut(kernel, one, &seed)?;
    // Too little stock for the smallest corridor there is.
    if area(&stock) < LANE_LONG * (2.0 * (r + ae)).det_powi(2) {
        return Ok(None);
    }
    if let [s] = stock.as_slice()
        && s.holes.is_empty()
        && lane(piece, s, &seed, r, ae).is_some()
    {
        return Ok(None);
    }
    let mouths = offset_regions_until(kernel, &seed, MOUTH * r, stop)?;
    let opened = both(&mouths, one, BoolOp::Intersect)?;
    let corridors: Vec<Region2> =
        cut(kernel, &stock, &mouths)?.into_iter().filter(|s| s.holes.is_empty() && lane(piece, s, &opened, r, ae).is_some()).collect();
    if corridors.is_empty() {
        return Ok(None);
    }
    stop.check()?;
    let first = cut(kernel, one, &corridors)?;
    if (area(&first) + area(&corridors) - area_of(piece)).abs() > lost {
        return Ok(None);
    }
    // A part the air is only reached from through a corridor would be gone down into in the stock.
    for p in &first {
        if area(&both(&seed, std::slice::from_ref(p), BoolOp::Intersect)?) <= lost {
            return Ok(None);
        }
    }
    let mut out: Vec<_> = first.iter().map(|p| (p.clone(), None)).collect();
    for c in &corridors {
        // The corridor, and the floor cut by then that it opens to.
        let only = std::slice::from_ref(c);
        let before = both(&offset_regions_until(kernel, only, MOUTH * r, stop)?, &first, BoolOp::Intersect)?;
        let mut own = None;
        for part in both(&before, only, BoolOp::Union)? {
            let held = both(std::slice::from_ref(&part), only, BoolOp::Intersect)?;
            if (area(&held) - area_of(c)).abs() <= lost {
                own = Some(part);
                break;
            }
        }
        let Some(own) = own else { return Ok(None) };
        out.push((own, Some(before)));
    }
    Ok(Some(out))
}

/// `piece` cut along its length where it is a corridor: stock much longer than it is wide, walled
/// on both sides and open to the air at one end or both. Fronts from its open ends would run
/// across it, each pass followed by about as long a way back for the next (a 1.28 in wide step
/// across a clamp, .25 in tool: 4 of 10.9 min, 2026-12-23). So a lane is opened up its middle
/// first, in circles walking up it as in a slot, and the fronts then grow from the lane: long
/// passes up one side and back down the other, a climb cut both ways. `None` where the piece is no
/// such corridor or that is not quicker.
#[allow(clippy::too_many_arguments)]
fn with_lane<K: Regions>(
    kernel: &K,
    piece: &Region2,
    r: f64,
    ae: f64,
    ways: Ways<'_>,
    stop: Stop,
    reached: &dyn Fn(f64),
    air: Option<&[Region2]>,
) -> Result<Option<Piece>, ToolpathError> {
    let one = std::slice::from_ref(piece);
    let Some(air) = air.filter(|a| !a.is_empty()) else { return Ok(None) };
    let seed: Vec<Region2> = kernel
        .region_boolean(air, one, BoolOp::Intersect, BOOLEAN_TOLERANCE)
        .map_err(ToolpathError::kernel)?
        .into_iter()
        .filter(|g| area_of(g) > AIR_MIN_AREA * r * r)
        .collect();
    if seed.is_empty() {
        return Ok(None);
    }
    let left = cut(kernel, one, &seed)?;
    let [stock] = left.as_slice() else { return Ok(None) };
    if !stock.holes.is_empty() {
        return Ok(None);
    }
    let Some(lane) = lane(piece, stock, &seed, r, ae) else { return Ok(None) };
    let Some(centre) = air_entry(&seed, r, stop)? else { return Ok(None) };
    let rho = LANE_RADIUS * r;

    let mut fronts: Vec<Front> = Vec::new();
    let mut cleared = seed.clone();
    let mut at = lane.from - rho + ae;
    while at <= lane.to {
        stop.check()?;
        let Some((region, circle)) = lane.circle(at, rho, ae) else {
            at += ae;
            continue;
        };
        cleared = kernel.region_boolean(&seed, &[region], BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
        fronts.push(Front { region: cleared.clone(), chains: vec![circle], width: ae, rounding: 0.0, links: None, post: None });
        at += ae;
    }
    let p = piece_plan_whole(kernel, piece.clone(), r, ae, ways, FrontStyle::Sharp, stop, reached, Some(&cleared))?;
    if p.unreached.is_some() || p.seed.is_none() {
        return Ok(None);
    }
    let closed_by = fronts.len() + p.closed_by;
    fronts.extend(p.fronts);
    // Front by front, not one side of the lane to its end and then the other: a pass up one side
    // ends where the next one, down the other side, starts.
    for f in &mut fronts {
        f.links = Some(f.region.clone());
    }
    Ok(Some(Piece { centre, helix: 0.0, fronts, closed_by, seed: Some(seed), ..p }))
}

/// A lane up the middle of a corridor: a straight line, `u` along it from a point `on` it.
struct Lane {
    on: Vec2,
    u: Vec2,
    /// Where the stock starts along the line, from the open end the lane is cut from.
    from: f64,
    /// The last place a circle's centre can stand.
    to: f64,
    /// A place just out in the air before `from`.
    out: f64,
}

impl Lane {
    fn point(&self, along: f64, across: f64) -> Vec2 {
        self.on + self.u * along + Vec2::new(-self.u.y, self.u.x) * across
    }

    /// The circle of radius `rho` about the place `at` along the lane, and the floor cut once it
    /// is: the lane as wide as circles `step` apart leave it clear, from [`Lane::out`], and the
    /// circle's own front. `None` for a circle still out in the air.
    fn circle(&self, at: f64, rho: f64, step: f64) -> Option<(Region2, Chain)> {
        let turn = self.u.y.det_atan2(self.u.x);
        let centre = self.point(at, 0.0);
        let arc = |half: f64| Seg2::Arc { center: centre, radius: rho, start: turn - half, sweep: 2.0 * half };
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        // How far back of the centre the circle meets the edge the ones before left.
        let back = at - 0.5 * step;
        let (half, mut outline) = if back > self.out + TOL {
            let half = (-0.5 * step / rho).det_acos();
            let b = rho * half.det_sin();
            (half, vec![line(self.point(self.out, -b), self.point(back, -b))])
        } else {
            let c = (self.out - at) / rho;
            if c >= 1.0 - 1e-6 {
                return None;
            }
            (c.max(-1.0).det_acos(), Vec::new())
        };
        let front = arc(half);
        outline.extend(split_full_circles(vec![front]));
        if outline.len() > 1 && back > self.out + TOL {
            let b = rho * half.det_sin();
            outline.push(line(front.end(), self.point(self.out, b)));
            outline.push(line(self.point(self.out, b), self.point(self.out, -b)));
        } else {
            outline.push(line(front.end(), front.start()));
        }
        // A whole circle from its back, its back half over floor already cut, once there is room
        // for it; at the mouth only the part of it in the stock.
        let chain = if at - rho >= self.out {
            let whole = Seg2::Arc { center: centre, radius: rho, start: turn + std::f64::consts::PI, sweep: std::f64::consts::TAU };
            Chain { segs: split_full_circles(vec![whole]), closed: true }
        } else {
            Chain { segs: split_full_circles(vec![arc((((self.out - at) / rho).clamp(-1.0, 1.0)).det_acos())]), closed: false }
        };
        Some((Region2 { outer: Loop2 { segs: outline }, holes: Vec::new() }, chain))
    }
}

/// The lane for circles of radius `r` up the middle of `piece`, when its `stock` is a corridor open
/// to `air` where a lane is quicker than fronts across it ([`with_lane`]). None at a load past the
/// tool's radius: its circles would load the tool past it, and no time is saved (2026-12-24).
fn lane(piece: &Region2, stock: &Region2, air: &[Region2], r: f64, ae: f64) -> Option<Lane> {
    if ae > r + TOL {
        return None;
    }
    let walls = boundary_segs(std::slice::from_ref(piece));
    let places = crate::place::Places::new(piece);
    let open = boundary_segs(air);
    // Along its longest straight wall.
    let along = stock.outer.segs.iter().filter(|s| matches!(s, Seg2::Line { .. })).max_by(|a, b| a.length().total_cmp(&b.length()))?;
    let u = along.start_tangent();
    let n = Vec2::new(-u.y, u.x);
    let spread = |d: Vec2| {
        let on = stock.outer.segs.iter().flat_map(|s| [s.start(), s.mid(), s.end()]).map(|p| p.dot(d));
        on.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)))
    };
    let ((lo, hi), (low, high)) = (spread(u), spread(n));
    let (long, wide) = (hi - lo, area_of(stock) / (hi - lo).max(TOL));
    // Fronts across: every stepover of the length, a pass and the way back with its two ends. A
    // lane: every stepover, a circle for that much less pass; then twice the length and a turn at
    // each end for every two stepovers of the width. Links run about twice the cutting feed.
    let across = long * (wide + 0.5 * (wide + 1.5 * r));
    let up = long * (std::f64::consts::PI * r * 1.5 + (wide - 2.0 * r).max(0.0)) + 0.5 * (wide - 2.0 * r).max(0.0) * (wide + 4.0 * r);
    if !(long > LANE_LONG * wide && wide > 2.0 * (r + ae) && up < across) {
        return None;
    }
    let station = |k: usize| lo + long * (k as f64 + 0.5) / LANE_STATIONS as f64;
    let room = |t: f64, y: f64| depth_in(&places, &walls, u * t + n * y);
    // Where across the corridor the lane has the most room all along.
    let middle = (1..LANE_STATIONS)
        .map(|j| low + (high - low) * j as f64 / LANE_STATIONS as f64)
        .map(|y| ((0..LANE_STATIONS).map(|k| room(station(k), y).min(wide)).sum::<f64>(), y))
        .max_by(|a, b| a.0.total_cmp(&b.0))?
        .1;
    // Walls beside it, not air, away from its ends.
    let beside: Vec<Vec2> =
        (0..LANE_STATIONS).map(station).filter(|t| t - lo > 0.5 * wide && hi - t > 0.5 * wide).map(|t| u * t + n * middle).collect();
    let near = |segs: &[Seg2], p: Vec2| segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    let walled = beside.iter().filter(|&&p| near(&open, p) > near(&walls, p)).count();
    if walled == 0 || (walled as f64) < LANE_WALLED * beside.len() as f64 {
        return None;
    }
    let inside = |p: Vec2| air.iter().any(|g| depth_in(&crate::place::Places::new(g), &boundary_segs(std::slice::from_ref(g)), p) > 0.0);
    // From an open end: the whole width of the lane's mouth out in the air.
    [(u, lo, hi, middle), (u * -1.0, -hi, -lo, -middle)].into_iter().find_map(|(u, from, end, y)| {
        let mut lane = Lane { on: Vec2::new(-u.y, u.x) * y, u, from, to: end, out: from - 0.25 * r };
        if ![-r, 0.0, r].iter().all(|&y| inside(lane.point(lane.out, y))) {
            return None;
        }
        // As far as a circle has room, its stepover to the wall left for the fronts.
        let step = 0.5 * ae;
        let mut at = from + r;
        while at < end + r && depth_in(&places, &walls, lane.point(at, 0.0)) >= r + ae {
            at += step;
        }
        lane.to = at - step;
        (lane.to - from > 0.5 * long).then_some(lane)
    })
}

/// How far stock may stand off an island, in tool diameters, for it to be cut in rings round the
/// island rather than in fronts.
const RING_DIAMETERS: f64 = 1.5;

/// The share of an island's outline the stock left must wrap for rings round it (George
/// 2026-12-16: "full rings round a boss once the stock wraps it"); less, and a ring would spend
/// most of its way in the air.
const RING_WRAP: f64 = 0.6;

/// The most of the stock's far side (away from the island) that may be the piece's wall for
/// rings round the island.
const RING_WALLED: f64 = 0.1;

/// The least share of the band the rings would cut (the island grown out to the stock's farthest
/// point) that must be stock for rings round the island. Less, and the stock stands far off the
/// island in places only (a bar's corners round an oval part): the rings would run through the
/// air between them (a 2.9 x 1 in part in a 3.25 x 1.25 in bar: 131 of 205 in a level,
/// 2026-12-22), so the fronts go on following the stock in, as Fusion's do.
const RING_FILL: f64 = 0.75;

/// The rings round an island once the stock left in `piece` (outside `prev`) is one area that
/// wraps most of the island ([`RING_WRAP`] of its outline) and stands nowhere more than
/// [`RING_DIAMETERS`] off it: each ring the island's outline grown by a distance a stepover less
/// than the last, clockwise (the stock inside it, on the right: a climb cut), starting where it
/// crosses floor already cut, with the region cleared once it is cut. `None` where the stock is
/// not like that.
fn island_rings<K: Regions>(
    kernel: &K,
    piece: &Region2,
    prev: &[Region2],
    r: f64,
    ae: f64,
    stop: Stop,
) -> Result<Option<Vec<(Vec<Region2>, Vec<Chain>)>>, ToolpathError> {
    let left = cut(kernel, std::slice::from_ref(piece), prev)?;
    let [stock] = left.as_slice() else { return Ok(None) };
    let edge: Vec<Seg2> = stock.loops().flat_map(|lp| lp.segs.iter().copied()).collect();
    let near = |p: Vec2| edge.iter().map(|t| t.distance_to(p)).fold(f64::INFINITY, f64::min);
    // The piece's island the stock wraps most of.
    let mut found: Option<&Loop2> = None;
    for hole in &piece.holes {
        let total: f64 = hole.segs.iter().map(|s| s.length()).sum();
        let wrapped: f64 = hole.segs.iter().filter(|s| near(s.mid()) <= 1e-4).map(|s| s.length()).sum();
        if total > 0.0 && wrapped >= RING_WRAP * total {
            found = Some(hole);
            break;
        }
    }
    let Some(hole) = found else { return Ok(None) };
    // Each ring cuts a stepover of stock only where the stock beyond it is cut already: the
    // stock's far side must be cut floor, not the piece's wall (else the first ring slots).
    let on = |lp: &Loop2, p: Vec2| lp.segs.iter().any(|t| t.distance_to(p) <= 1e-4);
    let (mut far, mut walled) = (0.0, 0.0);
    for sg in &edge {
        let m = sg.mid();
        if on(hole, m) {
            continue;
        }
        far += sg.length();
        if on(&piece.outer, m) || piece.holes.iter().any(|h| on(h, m)) {
            walled += sg.length();
        }
    }
    if !(far > 0.0 && walled <= RING_WALLED * far) {
        return Ok(None);
    }
    let reach = edge
        .iter()
        .flat_map(|s| [s.start(), s.mid()])
        .map(|p| hole.segs.iter().map(|t| t.distance_to(p)).fold(f64::INFINITY, f64::min))
        .fold(0.0_f64, f64::max);
    if !(reach > ae && reach <= RING_DIAMETERS * 2.0 * r) {
        return Ok(None);
    }
    let island = vec![Region2 { outer: if hole.is_ccw() { hole.clone() } else { hole.reversed() }, holes: Vec::new() }];
    let one = std::slice::from_ref(piece);
    // The band the rings cover, and how much of it is stock.
    let whole = offset_regions_until(kernel, &island, reach, stop)?;
    let band = whole.iter().map(area_of).sum::<f64>() - island.iter().map(area_of).sum::<f64>();
    if area_of(stock) < RING_FILL * band {
        return Ok(None);
    }
    let mut rings = Vec::new();
    let mut d = reach - ae;
    let mut cleared = prev.to_vec();
    while d > 1e-6 {
        stop.check()?;
        let grown = offset_regions_until(kernel, &island, d, stop)?;
        let [g] = grown.as_slice() else { return Ok(None) };
        let beyond = cut(kernel, one, &grown)?;
        let lp = if g.outer.is_ccw() { g.outer.reversed() } else { g.outer.clone() };
        // Start on floor already cut where the ring crosses it, so it begins in the air.
        let mut at = None;
        for (i, sg) in lp.segs.iter().enumerate() {
            let m = sg.mid();
            if cleared.iter().any(|c| matches!(crate::place::place_of(kernel, c, m), Ok(RegionPlace::Inside))) {
                at = Some(i);
                break;
            }
        }
        let segs = match at {
            Some(i) => restart_loop(&lp, i, 0.5),
            None => lp.segs.clone(),
        };
        let region = crate::remaining::combine(kernel, &beyond, prev, BoolOp::Union)?;
        cleared = region.clone();
        // Only where it cuts: a stretch on floor already cut (or in the air beside the stock)
        // is left out.
        let chains = out_of_air(kernel, vec![Chain { segs, closed: true }], prev, stop)?;
        if !chains.is_empty() {
            rings.push((region, chains));
        }
        d -= ae;
    }
    Ok((!rings.is_empty()).then_some(rings))
}

#[allow(clippy::too_many_arguments)]
fn piece_plan_whole<K: Regions>(
    kernel: &K,
    piece: Region2,
    r: f64,
    ae: f64,
    ways: Ways<'_>,
    style: FrontStyle,
    stop: Stop,
    reached: &dyn Fn(f64),
    air: Option<&[Region2]>,
) -> Result<Piece, ToolpathError> {
    // Rounder fronts are a nicety: where the kernel refuses their shapes, today's fronts.
    match piece_plan_rounding(kernel, piece.clone(), r, ae, ways, style, stop, reached, air, true) {
        Err(ToolpathError::Kernel(_)) => piece_plan_rounding(kernel, piece, r, ae, ways, style, stop, reached, air, false),
        other => other,
    }
}

/// [`piece_plan_whole`], the fronts from the air growing rounder pass by pass when `grow_round`.
#[allow(clippy::too_many_arguments)]
fn piece_plan_rounding<K: Regions>(
    kernel: &K,
    piece: Region2,
    r: f64,
    ae: f64,
    ways: Ways<'_>,
    style: FrontStyle,
    stop: Stop,
    reached: &dyn Fn(f64),
    air: Option<&[Region2]>,
    grow_round: bool,
) -> Result<Piece, ToolpathError> {
    let one = std::slice::from_ref(&piece);
    // Entered from outside the stock where the piece has air in it (see `clear_level_air`), else
    // by the helix.
    let seed = match air {
        Some(a) if !a.is_empty() => match crate::remaining::combine(kernel, a, one, BoolOp::Intersect) {
            Ok(s) => {
                let s: Vec<Region2> = s.into_iter().filter(|g| area_of(g) > AIR_MIN_AREA * r * r).collect();
                (!s.is_empty()).then_some(s)
            }
            // A refused boolean: the helix, as without air.
            Err(_) => None,
        },
        _ => None,
    };
    let (centre, helix) = match seed.as_deref().and_then(|s| air_entry(s, r, stop).transpose()) {
        Some(at) => (at?, 0.0),
        None => entry(&piece, r, ways, stop)?,
    };
    let seed = if helix == 0.0 { seed } else { None };
    let mut prev = match &seed {
        Some(s) => s.clone(),
        None => vec![disk(centre, helix)],
    };
    let mut pos = centre + Vec2::new(helix, 0.0);
    let mut fronts: Vec<Front> = Vec::new();
    let start_arc: Vec<Seg2> = match &seed {
        // The air's edges inside the piece alone: those along the piece's own edge don't move, so
        // no front grows from them (their round corners made the first pass round George's part 9
        // half as wide as it could be, one round too many, 2026-12-24).
        Some(s) => {
            let walls: Vec<&Seg2> = piece.loops().flat_map(|lp| lp.segs.iter()).collect();
            // Only an arc can narrow the front ([`front_width`]).
            let moves = |s: &Seg2| !matches!(s, Seg2::Arc { .. }) || walls.iter().all(|w| w.distance_to(s.mid()) > ON_WALL);
            s.iter().flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter().copied()).filter(moves).collect()
        }
        None => vec![Seg2::Arc { center: centre, radius: helix, start: 0.0, sweep: std::f64::consts::TAU }],
    };
    let width_from = |fronts: &[Front]| {
        let from: Vec<Seg2> =
            fronts.last().map(|f| f.chains.iter().flat_map(|c| c.segs.iter()).copied().collect()).unwrap_or_else(|| start_arc.clone());
        front_width(&from, r, ae)
    };
    let push = |fronts: &mut Vec<Front>, pos: &mut Vec2, region: Vec<Region2>, chains: Vec<Chain>, width: f64, rounding: f64| {
        let chains = order(chains, pos);
        fronts.push(Front { region, chains, width, rounding, links: None, post: None });
    };

    // Blended (George 2026-12-16: "the blended passes should be the only way it cuts"): whole
    // loops between the outer edge and the islands, from the edge in when the tool comes from
    // outside the stock. A piece with no island blends toward a small circle at its deepest point
    // instead; a closed piece entered by the helix (no island) blends from the helix's circle out
    // to the wall.
    let mut not_blended = None;
    // George 2026-12-16 (his card: "blend only near the part"; "we should blend when we get
    // within a function of the tool diameter and stepover"): the open stock in fronts, then
    // blended passes in a band round the walls and islands.
    // A closed area with no island, entered by the helix, is blended whole: its passes from the
    // helix out are as quick as fronts there (measured 2026-12-16).
    let band_it = seed.is_some() || !piece.holes.is_empty();
    let mut open_only = false;
    if style == FrontStyle::Blend && band_it && !BANDED_OFF.load(std::sync::atomic::Ordering::Relaxed) {
        match banded(kernel, &piece, r, ae, ways, stop, reached, air, seed.as_deref())? {
            Ok(p) => return Ok(p),
            // No wall: nothing near to blend toward, so fronts as for any open stock, with no
            // Note (blended whole, a plate faced from outside took half as long again).
            Err(NOT_BLENDED_NO_WALL) => open_only = true,
            Err(why) => not_blended = Some(why),
        }
    }
    let made = match style {
        FrontStyle::Blend if not_blended.is_none() && !open_only => {
            match blended_fronts(kernel, &piece, r, ae, centre, helix, seed.as_deref(), stop)? {
                Ok(made) => Some(made),
                Err(why) => {
                    not_blended = Some(why);
                    None
                }
            }
        }
        _ => None,
    };
    if let Some(made) = made {
        let (fronts_made, ring_loops) = made;
        for (region, chains) in fronts_made {
            push(&mut fronts, &mut pos, region, chains, ae, 0.0);
        }
        let ring = order(ring_loops, &mut pos);
        reached(area_of(&piece));
        return Ok(Piece {
            region: piece,
            centre,
            helix,
            fronts,
            ring,
            unreached: None,
            closed_in: Vec::new(),
            closed_by: 0,
            ridge: None,
            land: None,
            seed,
            open: Vec::new(),
            blended: true,
            not_blended: None,
        });
    }

    // Phase 1: discs round the helix while they stay inside the piece (exact, no booleans).
    let room = piece.loops().flat_map(|lp| lp.segs.iter()).map(|s| s.distance_to(centre)).fold(f64::INFINITY, f64::min);
    let mut reach = helix;
    // From air the fronts grow from the air's own shape (phase 4 only).
    while seed.is_none() && fronts.len() < MAX_LEVELS {
        let w = width_from(&fronts);
        if reach + w > room - 1e-9 {
            break;
        }
        reach += w;
        let region = vec![disk(centre, reach)];
        let chains = vec![Chain { segs: vec![Seg2::Arc { center: centre, radius: reach, start: 0.0, sweep: std::f64::consts::TAU }], closed: true }];
        push(&mut fronts, &mut pos, region.clone(), chains, w, 0.0);
        prev = region;
        reached(std::f64::consts::PI * reach * reach);
    }

    // Phases 2 and 3: rounded fronts. Each front is a core grown by the rounding `rho`, united
    // with the last front; the core grows by `g` inside the piece shrunk by `rho` (the room). A
    // front `core ⊕ rho` has no left turn tighter than `rho`. Since growing by `a` then `b` is
    // growing by `a + b`, the rounding can change from front to front at no cost away from the
    // walls: the core grows `g = w - (rho' - rho)`, so the front still advances by `w`. The
    // rounding shrinks (towards the corner zone) where the core cannot advance at all, such as
    // into an inside corner or a channel narrower than twice it, and rises again (back to its
    // largest, a width a front) once the core is free. The front never moves more than `w` from
    // the last (`core ⊕ (g + rho') = core ⊕ (rho + w)`), and the union keeps every front inside
    // the next.
    let rho_min = corner_zone(ae);
    let mut ended_by_refusal = false;
    let rho_max = (ROUNDING_MAX * r).min(reach - ae.min(reach / 2.0));
    if seed.is_none() && style == FrontStyle::Rounded && rho_max >= rho_min && fronts.len() < MAX_LEVELS {
        let mut rho = rho_max;
        let mut core = vec![disk(centre, reach - rho)];
        let mut rooms: Vec<(f64, Vec<Region2>)> = Vec::new();
        let mut shrunk_last = false;
        // A rise that moves nothing (the core in a channel the larger rounding closes) waits
        // a few fronts before it is tried again.
        let mut rise_after = 0;
        let mut refused = false;
        'fronts: while fronts.len() < MAX_LEVELS {
            stop.check()?;
            let width = width_from(&fronts);
            let w_at = |rho: f64| {
                width.min(if rho < rho_max - 1e-9 { SHRUNK_WIDTH } else { 1.0 } * concave_width(rho, r, ae)).max(MIN_WIDTH_FRACTION * ae).min(ae)
            };
            // The roundings to try, in order: higher (when below the largest), the same, then
            // lower a step at a time down to the corner zone.
            let mut tries: Vec<f64> = Vec::new();
            let w0 = w_at(rho);
            if rho < rho_max - 1e-9 && !shrunk_last && fronts.len() >= rise_after {
                tries.push((rho + w0).min(rho_max));
            }
            tries.push(rho);
            let mut low = rho;
            while low > rho_min + 1e-9 {
                let step = (ROUNDING_STEP * w_at(low)).min(low - rho_min);
                low -= step;
                tries.push(low);
            }
            for &next_rho in &tries {
                // The width is the smaller of the two roundings' (the last front's blends stay
                // where the new front doesn't pass them).
                let w = w_at(next_rho.min(rho));
                let g = w + rho - next_rho;
                if g < -1e-12 {
                    continue;
                }
                let room = match rooms.iter().find(|(k, _)| *k == next_rho) {
                    Some((_, room)) => room.clone(),
                    None => {
                        let room = match offset_regions_until(kernel, one, -next_rho, stop) {
                            Ok(room) => room,
                            Err(ToolpathError::Kernel(_)) => {
                                refused = true;
                                continue;
                            }
                            Err(e) => return Err(e),
                        };
                        if rooms.len() > 4 {
                            rooms.remove(0);
                        }
                        rooms.push((next_rho, room.clone()));
                        room
                    }
                };
                if room.is_empty() {
                    continue;
                }
                let mut built = None;
                for shrink in [1.0, 1.0 - 1e-3, 0.97, 0.9, 0.75] {
                    // On a retry the core grows a little less: the front's ends no longer touch
                    // the last front exactly where they did (the kernel refuses some booleans of
                    // edges touching to rounding), and the front is a hair narrower, never wider.
                    let (g, band) = ((g - w * (1.0 - shrink)).max(0.0), next_rho);
                    let attempt = (|| {
                        let grown_core = if g > 0.0 { grow(kernel, &core, g, stop)? } else { core.clone() };
                        let next_core = crate::remaining::combine(kernel, &grown_core, &room, BoolOp::Intersect)?;
                        if next_core.is_empty() {
                            return Ok((next_core, prev.clone(), Vec::new()));
                        }
                        let grown = grow(kernel, &next_core, band, stop)?;
                        let grown = crate::remaining::combine(kernel, &grown, one, BoolOp::Intersect)?;
                        let next = crate::remaining::combine(kernel, &grown, &prev, BoolOp::Union)?;
                        let (next, chains) = tidy_and_chains(kernel, next, &prev)?;
                        Ok::<_, ToolpathError>((next_core, next, chains))
                    })();
                    match attempt {
                        Ok(b) => {
                            built = Some((b, w));
                            break;
                        }
                        Err(ToolpathError::Kernel(_)) => {}
                        Err(e) => return Err(e),
                    }
                }
                let Some(((next_core, next, chains), w)) = built else {
                    refused = true;
                    continue;
                };
                if chains.is_empty() {
                    if next_rho > rho {
                        rise_after = fronts.len() + RISE_WAIT;
                    }
                    continue;
                }
                refused = false;
                core = next_core;
                shrunk_last = next_rho < rho;
                rho = next_rho;
                push(&mut fronts, &mut pos, next.clone(), chains, w, rho);
                prev = next;
                reached(prev.iter().map(area_of).sum());
                continue 'fronts;
            }
            // No rounding moves the front on: the last phase takes over.
            break;
        }
        ended_by_refusal = refused;
    }

    // Phase 4: the fronts unrounded (today's rule) until they reach the wall, then the exact
    // end check. From the air each front's inside corners are rounded, and every front takes
    // the stock it would leave standing thinner than a share of the stepover (see [`settled`]).
    let air_round = if seed.is_some() { AIR_ROUND * r } else { 0.0 };
    let laid = std::cell::OnceCell::new();
    let mut walls = ThinWalls { half: thin_wall(ae, r) / 2.0, least: r, room: None, sides: None, piece_closed: None };
    // Where the first front [`settled`] changed stands, with today's front for it (see
    // `go_back` below), and whether settling is still on.
    let mut undo: Option<(usize, Vec<Region2>, Vec<Chain>, f64)> = None;
    let mut settling = true;
    // The last front as it was before [`settled`] changed it, to grow the next from.
    let mut base: Option<Vec<Region2>> = None;
    // The same, put aside while the next front is grown from the last as cut ([`Settled`]'s filled).
    let mut aside: Option<Vec<Region2>> = None;
    // Today's front is taken this time, however narrow what is left.
    let mut once = false;
    // The round the last rounder front was cut with, and the engagement it must keep within.
    let mut rounder = air_round;
    let mut met = !grow_round;
    let limit_angle = side_cut_angle(ae, r);
    // The widest the next front may be: narrower after one that would leave a post standing.
    let mut widest = f64::INFINITY;
    // What the fronts had cleared (mm²) when one last added next to nothing.
    let mut idle: Option<f64> = None;
    while fronts.len() < MAX_LEVELS {
        stop.check()?;
        let (was_rounder, was_met) = (rounder, met);
        // After rounded fronts, what is left is the corners' rests beyond the smallest blends:
        // their width keeps to the blends' (the blends' arcs are too short for `front_width`).
        // (Not when the kernel refused the rounded fronts early: then much may be left.)
        let last_rho = fronts.iter().rev().map(|f| f.rounding).find(|&x| x > 0.0).filter(|_| !ended_by_refusal);
        let w0 = match last_rho {
            Some(rho) => width_from(&fronts).min(concave_width(rho, r, ae).max(MIN_WIDTH_FRACTION * ae)),
            None => width_from(&fronts),
        }
        .min(widest);
        let mut built = None;
        let mut last_err = None;
        // What is left is narrower than the round of the fronts.
        let mut narrow = false;
        // Where two fronts close round an island they can meet at a point, and the kernel
        // refuses some booleans with edges that touch to rounding. A front a hair narrower
        // (never wider: the floor-coverage proof needs w <= ae) moves the meeting off that point.
        for shrink in [1.0, 1.0 - 1e-3, 0.97, 0.9, 0.75] {
            let w = w0 * shrink;
            // After a rounded front its region's boundary inside the piece is not all new chains
            // (a stalled core step can leave some): grow from the whole region then.
            let last = fronts.last().filter(|f| f.rounding == 0.0).map(|f| f.chains.as_slice());
            // After a front that took thin walls, the next grows from that front as it was
            // before ([`settled`]'s booleans leave edges the exact growth can't move): the walls
            // it took lie within `2 half <= w` of it, so the next front holds them all the same,
            // and it lies within `w` of the front as cut.
            let from_plain = base.as_ref().filter(|_| w >= 2.0 * walls.half);
            let grown = match from_plain {
                Some(b) => next_front(kernel, b, None, one, w, stop).and_then(|(n, _)| tidy_and_chains(kernel, n, &prev)),
                None => next_front(kernel, &prev, last, one, w, stop),
            };
            match grown {
                Ok(front) => {
                    let (front, grew, plain, filled) = if settling {
                        // Rounder pass by pass in from the outside, as Fusion's (George
                        // 2026-12-16, "fusions is rounder"): the round grows while the
                        // tool's engagement along the rounded front stays within the limit,
                        // today's round where it would not.
                        // Once a front meets the piece's walls or islands, the round shrinks back
                        // to today's a stepover a front (George 2026-12-17, "what is going on with
                        // the large and small radius": all at once was a jump), while the load
                        // allows: the stock left between rounded fronts and a wall closes as a slot.
                        if front.1.iter().any(|c| !c.closed) {
                            met = true;
                        }
                        if met && rounder > air_round {
                            let round = (rounder - ROUND_SHRINK * ae).max(air_round);
                            let tried = settled(kernel, front.clone(), &prev, one, &mut walls, round, stop)?;
                            let worst = worst_angle(measure_front(
                                kernel,
                                laid.get_or_init(|| Laid::new(one, r)),
                                &prev,
                                0,
                                &(tried.0).1,
                                r,
                                ROUND_SPACING * ae,
                                stop,
                            ))?;
                            let take = worst <= limit_angle + ANGLE_SLACK || {
                                let plain = settled(kernel, front.clone(), &prev, one, &mut walls, air_round, stop)?;
                                let plain_worst = worst_angle(measure_front(
                                    kernel,
                                    laid.get_or_init(|| Laid::new(one, r)),
                                    &prev,
                                    0,
                                    &(plain.0).1,
                                    r,
                                    ROUND_SPACING * ae,
                                    stop,
                                ))?;
                                worst.is_finite() && worst <= plain_worst + ANGLE_SLACK
                            };
                            rounder = if take { round } else { air_round };
                            if take { tried } else { settled(kernel, front, &prev, one, &mut walls, air_round, stop)? }
                        } else {
                            let round = (rounder + ROUND_GROW * ae).min(ROUND_MAX * r);
                            if air_round > 0.0 && !met && round > air_round {
                                let tried = settled(kernel, front.clone(), &prev, one, &mut walls, round, stop)?;
                                let worst = worst_angle(measure_front(
                                    kernel,
                                    laid.get_or_init(|| Laid::new(one, r)),
                                    &prev,
                                    0,
                                    &(tried.0).1,
                                    r,
                                    ROUND_SPACING * ae,
                                    stop,
                                ))?;
                                if worst <= limit_angle + ANGLE_SLACK {
                                    rounder = round;
                                    tried
                                } else {
                                    // The last round again (the corners keep the round they
                                    // have), unless that loads the tool as much somewhere else.
                                    let kept = settled(kernel, front, &prev, one, &mut walls, rounder, stop)?;
                                    let kept_worst = worst_angle(measure_front(
                                        kernel,
                                        laid.get_or_init(|| Laid::new(one, r)),
                                        &prev,
                                        0,
                                        &(kept.0).1,
                                        r,
                                        ROUND_SPACING * ae,
                                        stop,
                                    ))?;
                                    if worst.is_finite() && worst <= kept_worst + ANGLE_SLACK {
                                        rounder = round;
                                        tried
                                    } else {
                                        kept
                                    }
                                }
                            } else {
                                settled(kernel, front, &prev, one, &mut walls, air_round, stop)?
                            }
                        }
                    } else {
                        (front, 0.0, None, false)
                    };
                    narrow = filled;
                    built = Some((front, w + grew, plain.map(|(r, c)| (r, c, w))));
                    break;
                }
                Err(e @ ToolpathError::Kernel(_)) => last_err = Some(e),
                Err(e) => return Err(e),
            }
        }
        // The rounding filled all that is left, and the front is today's, grown from the last as it was
        // before its corners were rounded: a box whose corners stand out over the rounded laps already
        // cut, and so on to the middle. It is grown from the last as cut instead, whose corners go in
        // with it, and with less round. Where the kernel can't, today's.
        if narrow
            && !std::mem::take(&mut once)
            && let Some(plain) = base.take()
        {
            aside = Some(plain);
            if rounder > air_round {
                rounder = stalled_round(rounder, air_round, ae);
                met = true;
            }
            continue;
        }
        if built.is_none()
            && let Some(plain) = aside.take()
        {
            (base, once) = (Some(plain), true);
            continue;
        }
        // A rounder front that clears nothing past the last (they can reach the whole piece
        // with a sliver of chain left, or stall short of it where what is left is narrower than
        // the round: a 3.7 x 2 in face at a .015 in load left a third of the plate uncut,
        // 2026-12-22) tries again with half the round, the round no longer grown, so the loops
        // stay round to the middle as Fusion's do (George 2026-12-22: "our corners are sharp");
        // at today's round the fronts end only where nothing is left.
        if let Some(((next, _), _, _)) = &built
            && rounder > air_round
            && next.iter().map(area_of).sum::<f64>() <= prev.iter().map(area_of).sum::<f64>() + 1e-6
        {
            rounder = stalled_round(rounder, air_round, ae);
            met = true;
            base = None;
            continue;
        }
        let built = built.map(|((next, chains), w, plain)| {
            let (at, before) = (next.iter().map(area_of).sum::<f64>(), prev.iter().map(area_of).sum::<f64>());
            let more = at > before + 1e-6;
            // At today's round a front that clears next to nothing past the last is cut once and no
            // more: the same sliver of chain came back front after front, up to the most there may
            // be, and a whole face was left uncut (Bill's 30 x 12 in part, 2026-12-23).
            let again = at <= before + POST_LEAST && idle.is_some_and(|last| at <= last + POST_LEAST);
            if !again && (more || rounder <= air_round) { ((next, chains), w, plain) } else { ((prev.clone(), Vec::new()), w, None) }
        });
        // Reaching farther than the tool's radius (its load, the thin walls it took, or a gap its
        // round closed), a front can leave a post between it and the last: again, narrower where
        // its width did it, else less round.
        let mut post = None;
        if let Some(((next, chains), w, plain)) = &built
            && !chains.is_empty()
            && (*w > r + TOL || plain.is_some() && *w + rounder.max(air_round) > r + TOL)
        {
            let plain = if *w <= r + TOL { plain.as_ref().map(|p| p.1.as_slice()) } else { None };
            post = leaves_post(kernel, &piece, &prev, next, chains, plain, r, stop)?;
            if post.is_some() && *w <= r + TOL && rounder > air_round {
                rounder = stalled_round(rounder, air_round, ae);
                met = true;
                base = None;
                continue;
            }
            if post.is_some() && w0 > r / 2.0 {
                widest = w0 * POST_NARROWER;
                (rounder, met) = (was_rounder, was_met);
                continue;
            }
        }
        // Two sides of a front closing in by more than the tool's radius each meet with a rib
        // standing between them the tool never cut (a 2 in face mill at a 1.5 in load left one
        // .3 in wide the length of George's step part, 2026-12-24): again, no wider than the
        // radius, where whatever the front closes over is within the tool's reach of the last.
        if let Some(((next, chains), w, _)) = &built
            && chains.is_empty()
            && *w > r + TOL
            && widest > r
            && next.iter().map(area_of).sum::<f64>() > prev.iter().map(area_of).sum::<f64>() + POST_LEAST
            && matches!(reached_the_wall(kernel, &piece, &prev, r, stop), Ok((Some(_), _)))
        {
            widest = r;
            (rounder, met) = (was_rounder, was_met);
            continue;
        }
        widest = f64::INFINITY;
        (aside, once) = (None, false);
        // The kernel refusing every try ends the fronts here: what they left is reported as
        // unreached (George's rule: a toolpath with its problems named, not a refusal), unless
        // the kernel refuses that check too.
        let failed = built.is_none();
        let (next, chains, w, plain) = match built {
            Some(((next, chains), w, plain)) => (next, chains, w, plain),
            None if !fronts.is_empty() => (prev.clone(), Vec::new(), 0.0, None),
            None => return Err(last_err.unwrap_or(ToolpathError::NoGeometry)),
        };
        // The kernel can refuse to read back a region [`settled`] made (edges of the exact
        // growth), at once or fronts later: the fronts then go back to the first one it changed,
        // today's front in its place, and go on from there as today's (settling off).
        let mut go_back = |fronts: &mut Vec<Front>, prev: &mut Vec<Region2>, settling: &mut bool| match undo.take() {
            Some((at, region, chains, width)) => {
                fronts.truncate(at);
                let mut from = fronts.last().and_then(|f| f.chains.last()).and_then(|c| c.segs.last()).map(|s| s.end()).unwrap_or(centre);
                fronts.push(Front { region: region.clone(), chains: order(chains, &mut from), width, rounding: 0.0, links: None, post: None });
                pos = from;
                *prev = region;
                *settling = false;
                true
            }
            None => false,
        };
        if failed && go_back(&mut fronts, &mut prev, &mut settling) {
            base = None;
            idle = None;
            continue;
        }
        if chains.is_empty() {
            let (unreached, closed_in) = match reached_the_wall(kernel, &piece, &prev, r, stop) {
                Err(ToolpathError::Kernel(_)) if go_back(&mut fronts, &mut prev, &mut settling) => {
                    base = None;
                    idle = None;
                    continue;
                }
                Err(e @ ToolpathError::Kernel(_)) => return Err(last_err.unwrap_or(e)),
                other => other?,
            };
            // The ring runs only where the fronts reached everything: along unreached floor it
            // would be a full-width cut.
            let ring = match unreached {
                None => {
                    let loops: Vec<Chain> = piece.loops().map(|lp| Chain { segs: lp.segs.clone(), closed: true }).collect();
                    let loops = match &seed {
                        Some(s) => out_of_air(kernel, loops, s, stop)?,
                        None => loops,
                    };
                    order(ring_left(loops, &piece, &fronts, ae, 2.0 * r, stop)?, &mut pos)
                }
                Some(_) => Vec::new(),
            };
            let closed_by = fronts.len().saturating_sub(1);
            return Ok(Piece {
                region: piece,
                centre,
                helix,
                fronts,
                ring,
                unreached,
                closed_in,
                closed_by,
                ridge: None,
                land: None,
                seed,
                open: Vec::new(),
                blended: false,
                not_blended,
            });
        }
        base = plain.as_ref().map(|p| p.0.clone());
        // (Going back must not leave a post either: such a front is no place to go back to.)
        if undo.is_none()
            && let Some((region, chains, width)) = plain
            && (width <= r + TOL || leaves_post(kernel, &piece, &prev, &region, &chains, None, r, stop)?.is_none())
        {
            undo = Some((fronts.len(), region, chains, width));
        }
        // Only a front that is kept counts as one that added next to nothing.
        let at = next.iter().map(area_of).sum::<f64>();
        if at <= prev.iter().map(area_of).sum::<f64>() + POST_LEAST {
            idle = Some(at);
        }
        push(&mut fronts, &mut pos, next.clone(), chains, w, 0.0);
        if let Some(front) = fronts.last_mut() {
            front.post = post;
        }
        prev = next;
        reached(prev.iter().map(area_of).sum());
        // Stock left only round one island, and not far from it: whole rings round the island
        // from here (George 2026-12-16, "cut like Fusion"; the fronts would be chopped into short
        // pieces against it).
        if style == FrontStyle::Sharp && !piece.holes.is_empty() {
            match rings_whole(kernel, &piece, &prev, r, ae, stop) {
                Ok(Some(rings)) => {
                    for (region, chains) in rings {
                        push(&mut fronts, &mut pos, region, chains, ae, 0.0);
                    }
                    // What the rings leave by the island is under a stepover: the finish ring
                    // takes it.
                    prev = vec![piece.clone()];
                    base = None;
                    settling = false;
                    undo = None;
                }
                Ok(None) | Err(ToolpathError::Kernel(_)) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Err(ToolpathError::TooManyPasses)
}

/// The most side load [`plan`] takes, as a multiple of the tool radius: George's .600 in on a .75 in
/// tool. Only the [`FrontStyle::Sharp`] passes are checked for posts, so the others keep to the radius.
pub fn most_load(style: FrontStyle) -> f64 {
    if matches!(style, FrontStyle::Sharp | FrontStyle::Steered) { MOST_LOAD } else { 1.0 }
}

/// See [`most_load`].
pub const MOST_LOAD: f64 = 1.6;

/// Ridges on the floor lower than this (mm, .001 in) are not said.
pub const FLOOR_RIDGE_LEAST: f64 = 0.0254;

/// Said where passes stand wider apart than the flat of the tool's end: its length is
/// [`floor_ridge`].
pub const FLOOR_RIDGE_NOTE: &str = "The side load is wider than the flat of the tool's end: ridges up to {} high stay on the floor between passes";

/// The height (mm) of the ridge that stays on the floor midway between two straight passes `load`
/// apart, by a tool of radius `r` whose corner radius is `corner` (`r` for a ball): 0 where the flat of
/// its end covers it.
pub fn floor_ridge(r: f64, corner: f64, load: f64) -> f64 {
    let corner = corner.clamp(0.0, r.max(0.0));
    let past = (load / 2.0 - (r - corner)).clamp(0.0, corner);
    corner - (corner * corner - past * past).max(0.0).sqrt()
}

/// How much narrower a front is tried again when it would leave a post standing.
const POST_NARROWER: f64 = 0.9;

/// Said where what a pass leaves could not be measured ([`Post::Unmeasured`]).
pub const POST_UNMEASURED_NOTE: &str =
    "Stock may be left standing here: what this pass leaves could not be checked. A smaller optimal load may cut it all";

/// The least area (mm²) of stock standing between two passes that counts as a post, not rounding.
const POST_LEAST: f64 = 0.01;

/// The first post of stock found that cutting `chains`, from the front `prev` to the front `next`,
/// leaves standing between them, that no pass reaches: possible once a front reaches farther than the tool's radius
/// `r` (two passes meeting at a corner cover less of it than a straight pair). A post lies in
/// `next`, farther than `r` from `prev` and from every chain: past a chain the tool's own radius
/// covers it, and by the piece's edge the finish ring does. Exact ([`uncut_area_near`]), looked for
/// round points a radius apart along the chains and along `prev`'s edge off the walls; for a front no
/// wider than the radius only where its round closed a gap, along the chains `plain` it had there.
#[allow(clippy::too_many_arguments)]
fn leaves_post<K: Regions>(
    kernel: &K,
    piece: &Region2,
    prev: &[Region2],
    next: &[Region2],
    chains: &[Chain],
    plain: Option<&[Chain]>,
    r: f64,
    stop: Stop,
) -> Result<Option<Post>, ToolpathError> {
    let walls: Vec<Seg2> = piece.loops().flat_map(|l| l.segs.iter().copied()).collect();
    let mut swept = boundary_segs(prev);
    swept.extend(chains.iter().flat_map(|c| c.segs.iter().copied()));
    let along = plain.unwrap_or(chains).iter().map(|c| c.segs.as_slice());
    let before = prev.iter().filter(|_| plain.is_none()).flat_map(|g| g.loops()).map(|l| l.segs.as_slice());
    let mut looks: Vec<Vec2> = Vec::new();
    for path in along.chain(before) {
        // How far on the next point to look round is.
        let mut to_go = 0.0;
        for s in path {
            let len = s.length();
            while to_go <= len {
                looks.push(s.point_at(if len > TOL { to_go / len } else { 0.0 }));
                to_go += r;
            }
            to_go -= len;
        }
    }
    looks.retain(|p| walls.iter().all(|w| w.distance_to(*p) > TOL));
    if plain.is_some() {
        looks.retain(|p| chains.iter().flat_map(|c| &c.segs).all(|s| s.distance_to(*p) > TOL));
    }
    swept.extend(walls);
    let edges: Vec<Seg2> = [prev, next].into_iter().flat_map(boundary_segs).collect();
    for at in looks {
        stop.check()?;
        if plainly_cut(prev, next, &edges, &swept, at, r) {
            continue;
        }
        match uncut_area_near(kernel, next, prev, &swept, at, r, 2.0 * r) {
            Ok(area) if area <= POST_LEAST => {}
            Ok(_) => return Ok(Some(Post::Standing(at))),
            // What the kernel can't measure is taken as a post: a narrower front, never a refusal.
            Err(ToolpathError::Kernel(_)) => return Ok(Some(Post::Unmeasured(at))),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// The most times a square of [`plainly_cut`] is quartered: a side of 1/16 of the tool's radius.
const QUARTERED: u32 = 6;

/// Whether every point within `2 r` of `at` is certain to be cut or no stock, quickly: squares
/// quartered until each lies wholly within `r` of one of `swept`, or crosses none of `edges` (the
/// boundaries of `prev` and `next`) with its middle outside `next` or inside `prev`. `false` only
/// says it is not certain, for the exact measure to settle.
fn plainly_cut(prev: &[Region2], next: &[Region2], edges: &[Seg2], swept: &[Seg2], at: Vec2, r: f64) -> bool {
    let near = |segs: &[Seg2], within: f64| -> Vec<Seg2> { segs.iter().filter(|s| s.distance_to(at) < within).copied().collect() };
    let swept = near(swept, 4.0 * r);
    let edges = near(edges, 4.0 * r);
    let mut squares = vec![(at, 2.0 * r, 0)];
    while let Some((c, half, depth)) = squares.pop() {
        let corner = half * std::f64::consts::SQRT_2;
        if c.dist(at) - corner > 2.0 * r || swept.iter().any(|s| s.distance_to(c) + corner <= r) {
            continue;
        }
        let whole = edges.iter().all(|s| s.distance_to(c) > corner + TOL);
        if whole && (prev.iter().any(|g| g.contains(c)) || !next.iter().any(|g| g.contains(c))) {
            continue;
        }
        if whole && swept.iter().all(|s| s.distance_to(c) > r) || depth == QUARTERED {
            return false;
        }
        let q = half / 2.0;
        squares.extend([(q, q), (q, -q), (-q, q), (-q, -q)].map(|(x, y)| (c + Vec2::new(x, y), q, depth + 1)));
    }
    true
}

/// [`island_rings`] no wider apart than leaves no post between them.
fn rings_whole<K: Regions>(
    kernel: &K,
    piece: &Region2,
    prev: &[Region2],
    r: f64,
    ae: f64,
    stop: Stop,
) -> Result<Option<Vec<(Vec<Region2>, Vec<Chain>)>>, ToolpathError> {
    let mut width = ae;
    loop {
        let rings = island_rings(kernel, piece, prev, r, width, stop)?;
        let Some(made) = rings.as_ref().filter(|_| width > r + TOL) else { return Ok(rings) };
        let mut last = prev;
        let mut post = false;
        for (region, chains) in made {
            if leaves_post(kernel, piece, last, region, chains, None, r, stop)?.is_some() {
                post = true;
                break;
            }
            last = region;
        }
        if !post {
            return Ok(rings);
        }
        width = (width * POST_NARROWER).max(r);
    }
}

/// The radius of the arcs a pass eases out of the cut on and the next eases in on, as a multiple
/// of the tool radius (a quarter of the diameter; George 2026-12-16, "taper off the passes").
pub const TAPER: f64 = 2.0;

/// How far round (radians) an easing arc turns: a wide, flat curve (George 2026-12-16: gentler
/// ease-outs) that leaves the cut over about one and a half tool radii.
pub const EASE_SWEEP: f64 = std::f64::consts::FRAC_PI_4;

/// Whether `arc` lies in `region` exactly: its middle is inside and it crosses no boundary of the
/// region (a touch at its own start or end, where it joins the pass, is allowed), and no sampled
/// point of it is in `air`.
fn arc_fits<K: Regions>(kernel: &K, region: &[Region2], air: &[Region2], arc: &Seg2) -> Result<bool, ToolpathError> {
    let mid = arc.point_at(0.5);
    let mut inside = false;
    for r in region {
        inside |= crate::place::place_of(kernel, r, mid)? == RegionPlace::Inside;
    }
    if !inside {
        return Ok(false);
    }
    let (a, b) = (arc.start(), arc.end());
    for r in region {
        for l in std::iter::once(&r.outer).chain(r.holes.iter()) {
            for s in &l.segs {
                if arc_meets_seg(arc, s).into_iter().any(|q| q.dist(a) > 10.0 * TOL && q.dist(b) > 10.0 * TOL) {
                    return Ok(false);
                }
            }
        }
    }
    // An arc out in the air beside the stock eases nothing.
    for i in 1..8 {
        let p = arc.point_at(i as f64 / 8.0);
        for r in air {
            if crate::place::place_of(kernel, r, p)? == RegionPlace::Inside {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The arc easing out of the cut from `end` (travelling `t`) and the arc easing into the next
/// chain at `start` (travelling `t1`), each a quarter turn of radius `rho` toward the floor just
/// cleared. `None` where an arc leaves `region` on both sides or the two would meet
/// head on.
fn taper_arcs<K: Regions>(
    kernel: &K,
    region: &[Region2],
    air: &[Region2],
    end: Vec2,
    t: Vec2,
    start: Vec2,
    t1: Vec2,
    rho: f64,
) -> Result<Option<(Vec<Seg2>, Seg2)>, ToolpathError> {
    let (Some(t), Some(t1)) = (t.normalized(), t1.normalized()) else { return Ok(None) };
    if !(rho > 0.0) || end.dist(start) <= rho {
        return Ok(None);
    }
    // The cleared floor lies to the left for the fronts and to the right for blended passes
    // (which run as the wall does, the cleared band outside them): the side whose arcs both lie
    // in the region is taken.
    for turn in [1.0, -1.0] {
        let side = |d: Vec2| Vec2::new(-d.y, d.x) * turn;
        let c0 = end + side(t) * rho;
        let a0 = (end - c0).y.det_atan2((end - c0).x);
        let c1 = start + side(t1) * rho;
        let a1 = (start - c1).y.det_atan2((start - c1).x);
        // The link straight between the arcs runs along both (George 2026-12-16: no sharp turn
        // at either end of a link): both arcs turn the same way, so the link is the two circles'
        // outer tangent, and each arc sweeps round to it, up to half a turn; else a set sweep.
        let mut tries: Vec<(Seg2, Seg2)> = Vec::with_capacity(2);
        if let Some(d) = (c1 - c0).normalized() {
            let p0 = c0 - side(d) * rho;
            let p1 = c1 - side(d) * rho;
            let sweep_to = |from: f64, to: Vec2, c: Vec2| {
                let mut s = ((to - c).y.det_atan2((to - c).x) - from) * turn;
                s = s.rem_euclid(std::f64::consts::TAU);
                if s > std::f64::consts::TAU - 1e-9 { 0.0 } else { s }
            };
            let s0 = sweep_to(a0, p0, c0);
            let b1 = (p1 - c1).y.det_atan2((p1 - c1).x);
            let s1 = sweep_to(b1, start, c1);
            if s0 > 1e-6 && s1 > 1e-6 && s0 <= std::f64::consts::PI && s1 <= std::f64::consts::PI {
                tries.push((
                    Seg2::Arc { center: c0, radius: rho, start: a0, sweep: turn * s0 },
                    Seg2::Arc { center: c1, radius: rho, start: b1, sweep: turn * s1 },
                ));
            }
        }
        let mut tries: Vec<(Vec<Seg2>, Seg2)> = tries.into_iter().map(|(o, i)| (vec![o], i)).collect();
        // The next pass starting off to the cutting side (the next loop out): no straight runs
        // along both arcs, so a third arc turning the other way joins them, all three along each
        // other where they meet.
        if tries.is_empty()
            && let Some(d) = (c1 - c0).normalized()
            && c0.dist(c1) < 4.0 * rho
        {
            let half = c0.dist(c1) / 2.0;
            let h = (4.0 * rho * rho - half * half).max(0.0).sqrt();
            let m = (c0 + c1) * 0.5;
            let mut best: Option<(f64, Vec<Seg2>, Seg2)> = None;
            for sgn in [1.0, -1.0] {
                let cm = m + Vec2::new(-d.y, d.x) * (h * sgn);
                let (p0, p1) = ((c0 + cm) * 0.5, (c1 + cm) * 0.5);
                let ang = |p: Vec2, c: Vec2| (p - c).y.det_atan2((p - c).x);
                let sweep = |from: f64, to: f64, dir: f64| ((to - from) * dir).rem_euclid(std::f64::consts::TAU);
                let s0 = sweep(a0, ang(p0, c0), turn);
                let sm = sweep(ang(p0, cm), ang(p1, cm), -turn);
                let s1 = sweep(ang(p1, c1), a1, turn);
                if s0 > std::f64::consts::PI || s1 > std::f64::consts::PI || sm > 1.5 * std::f64::consts::PI {
                    continue;
                }
                let total = s0 + sm + s1;
                if best.as_ref().is_none_or(|b| total < b.0) {
                    best = Some((
                        total,
                        vec![
                            Seg2::Arc { center: c0, radius: rho, start: a0, sweep: turn * s0 },
                            Seg2::Arc { center: cm, radius: rho, start: ang(p0, cm), sweep: -turn * sm },
                        ],
                        Seg2::Arc { center: c1, radius: rho, start: ang(p1, c1), sweep: turn * s1 },
                    ));
                }
            }
            if let Some((_, outs, in_arc)) = best {
                tries.push((outs.into_iter().filter(|a| matches!(a, Seg2::Arc { sweep, .. } if sweep.abs() > 1e-9)).collect(), in_arc));
            }
        }
        tries.push((
            vec![Seg2::Arc { center: c0, radius: rho, start: a0, sweep: turn * EASE_SWEEP }],
            Seg2::Arc { center: c1, radius: rho, start: a1 - turn * EASE_SWEEP, sweep: turn * EASE_SWEEP },
        ));
        for (outs, in_arc) in tries {
            let mut fits = arc_fits(kernel, region, air, &in_arc)?;
            for a in &outs {
                fits = fits && arc_fits(kernel, region, air, a)?;
            }
            if fits && !outs.is_empty() {
                return Ok(Some((outs, in_arc)));
            }
        }
    }
    Ok(None)
}

/// The longest run along a wall left off a pass's start or end, in radial widths of cut.
const WALL_RUN: f64 = 1.5;

/// A pass without the short runs along the piece's wall at its ends.
struct OffTheWall {
    /// Without the run at its end.
    ended: Vec<Seg2>,
    /// Without either run.
    both: Vec<Seg2>,
    /// The length of the run at its start (0: none).
    at_start: f64,
}

/// `segs` (an open pass) without a run along the wall of `region` at its start and end, each no
/// longer than `most`; `None` where there is neither. A front that meets a wall starts where the
/// one before it ended there, and steps along the wall to its own line: that step went head on
/// into the uncut floor beside the wall, about 100 degrees engaged where the pass itself takes
/// under 40, slowed to a third for it, on every pass of a channel (Finn's block, 2026-12-22). Eased
/// onto the pass past that step instead, the tool never takes it; what it leaves on the wall is
/// the cusp between two passes (microns at a light load, about .046 of the radius at a load of
/// .4 of it), and the finish ring's. An island's wall is left as
/// it was: the passes go round it from one to the next along that wall.
fn off_the_wall(region: &Region2, segs: &[Seg2], most: f64) -> Option<OffTheWall> {
    let on_wall = |s: &Seg2| [s.start(), s.mid(), s.end()].iter().all(|p| region.outer.segs.iter().any(|w| w.distance_to(*p) <= 1e-6));
    let run = |it: &mut dyn Iterator<Item = &Seg2>| {
        let (mut n, mut len) = (0usize, 0.0);
        for s in it {
            if !on_wall(s) {
                return (len <= most).then_some((n, len));
            }
            n += 1;
            len += s.length();
            if len > most {
                return None;
            }
        }
        None
    };
    let (start, at_start) = run(&mut segs.iter()).unwrap_or((0, 0.0));
    let (end, _) = run(&mut segs.iter().rev()).unwrap_or((0, 0.0));
    if start + end == 0 || start + end >= segs.len() {
        return None;
    }
    let ended = segs.get(..segs.len() - end)?.to_vec();
    let both = ended.get(start..)?.to_vec();
    Some(OffTheWall { ended, both, at_start })
}

/// The slowed stretches of a pass whose first `cut` is left off. A stretch over by a sample
/// `spacing` past it was slowed for what is left off alone.
fn after_start(slowed: &[(f64, f64, f64)], cut: f64, spacing: f64) -> Vec<(f64, f64, f64)> {
    slowed
        .iter()
        .filter(|(from, to, _)| *to > cut + if *from < cut { spacing } else { 0.0 })
        .map(|&(from, to, f)| ((from - cut).max(0.0), to - cut, f))
        .collect()
}

/// How much longer than the straight distance a way round an island may be ([`round_the_island`]):
/// and at most [`HUG_SHARE`] of the island's outline.
const HUG_DETOUR: f64 = 6.0;

/// The most of an island's outline a way round it may follow.
const HUG_SHARE: f64 = 0.75;

/// How far apart a way round an island is looked at, in mm.
const HUG_LOOK: f64 = 0.5;

/// Whether every point looked at on `seg`, no more than [`HUG_LOOK`] apart, lies in `swept`.
fn seg_in<K: Regions>(kernel: &K, swept: &[Region2], seg: &Seg2) -> Result<bool, ToolpathError> {
    let n = (seg.length() / HUG_LOOK).ceil().clamp(4.0, 4096.0) as usize;
    for i in 0..=n {
        let q = seg.point_at(i as f64 / n as f64);
        let mut inside = false;
        for region in swept {
            if crate::place::place_of(kernel, region, q)? != RegionPlace::Outside {
                inside = true;
                break;
            }
        }
        if !inside {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether a way round an island lies wholly in `swept`, so it may run at the link feed.
fn hug_swept<K: Regions>(kernel: &K, swept: &[Region2], way: &[Seg2]) -> Result<bool, ToolpathError> {
    for seg in way {
        if !seg_in(kernel, swept, seg)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The way from `a` to `b` along one of `region`'s holes (an island's wall) when both lie on it,
/// the shorter way round whose every stretch lies on floor in `cleared`, no longer than `most`;
/// `None` otherwise.
fn round_the_island<K: Regions>(
    kernel: &K,
    region: &Region2,
    cleared: &[Region2],
    a: Vec2,
    b: Vec2,
    most: f64,
) -> Result<Option<Vec<Seg2>>, ToolpathError> {
    let on = |lp: &Loop2, p: Vec2| -> Option<(usize, f64)> {
        lp.segs.iter().enumerate().find(|(_, s)| s.distance_to(p) <= 1e-6).map(|(i, s)| (i, s.closest_param(p)))
    };
    for hole in &region.holes {
        if on(hole, a).is_none() || on(hole, b).is_none() {
            continue;
        }
        let mut best: Option<(f64, Vec<Seg2>)> = None;
        let whole: f64 = hole.segs.iter().map(|s| s.length()).sum();
        for lp in [hole.clone(), hole.reversed()] {
            let Some((i, t)) = on(&lp, a) else { continue };
            // The loop from `a`, then up to `b`.
            let from_a = restart_loop(&lp, i, t);
            let mut way = Vec::new();
            let mut reached = false;
            for s in &from_a {
                // `b` on this stretch, past where it starts (the first starts at `a`).
                if s.distance_to(b) <= 1e-6 {
                    let f = s.closest_param(b);
                    if f > 1e-9 {
                        way.push(s.part(0.0, f));
                    }
                    reached = true;
                    break;
                }
                way.push(*s);
            }
            if !reached || way.is_empty() {
                continue;
            }
            let len: f64 = way.iter().map(|s| s.length()).sum();
            // No great detour: at most about half round the island.
            if len > most || len > HUG_DETOUR * a.dist(b) || len > HUG_SHARE * whole || best.as_ref().is_some_and(|w| w.0 <= len) {
                continue;
            }
            let fits = hug_swept(kernel, cleared, &way)?;
            if fits {
                best = Some((len, way));
            }
        }
        return Ok(best.map(|b| b.1));
    }
    Ok(None)
}

/// `chain` cut the other way round, conventional, where cutting both ways that saves the way back:
/// the tool, at `here`, is nearer its end than its start, and that end lies a step from floor cut
/// `before` it, as its start does. `None` cuts it as it is: a pass that runs along a wall for
/// more than the step to the next one always climbs, as does a closed one. The tool must be eased
/// into it from where it is: its new start may lie in stock, where a climbing pass's never does.
fn turned_back<K: Regions>(
    kernel: &K,
    region: &Region2,
    before: &[Region2],
    chain: &Chain,
    here: Option<Vec2>,
    ae: f64,
) -> Result<Option<Chain>, ToolpathError> {
    let (Some(here), Some(start), Some(end)) = (here, chain.segs.first().map(|s| s.start()), chain.segs.last().map(|s| s.end())) else {
        return Ok(None);
    };
    if chain.closed || here.dist(end) >= here.dist(start) {
        return Ok(None);
    }
    let mut cut_there = false;
    for floor in before {
        let edge = || std::iter::once(&floor.outer).chain(&floor.holes).flat_map(|l| &l.segs);
        cut_there |= crate::place::place_of(kernel, floor, end)? != RegionPlace::Outside || edge().any(|s| s.distance_to(end) <= 1.5 * ae);
    }
    if !cut_there {
        return Ok(None);
    }
    let walls = || std::iter::once(&region.outer).chain(&region.holes).flat_map(|l| &l.segs);
    let on_wall = |s: &Seg2| [s.start(), s.mid(), s.end()].iter().all(|p| walls().any(|w| w.distance_to(*p) <= 1e-6));
    let (mut run, mut longest) = (0.0, 0.0f64);
    for s in &chain.segs {
        run = if on_wall(s) { run + s.length() } else { 0.0 };
        longest = longest.max(run);
    }
    if longest > 1.5 * ae {
        return Ok(None);
    }
    Ok(Some(Chain { segs: chain.segs.iter().rev().map(|s| s.reversed()).collect(), closed: false }))
}

/// Whether the tool steps from `from` to `to` without touching the stock `material` left by the
/// fronts `before`.
fn steps_clear<K: Regions>(kernel: &K, material: &[Region2], before: &[Region2], from: Vec2, to: Vec2, r: f64) -> Result<bool, ToolpathError> {
    let edges = boundary_segs(before);
    let n = (from.dist(to) / (0.25 * r)).ceil().clamp(1.0, 100.0) as usize;
    for i in 0..=n {
        let at = from + (to - from) * (i as f64 / n as f64);
        if uncut_area(kernel, material, before, &edges, at, r)? > 1e-3 * r * r {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `slowed` (as [`slow_stretches`] gives it) with its stretches faster than a light cut kept so
/// only while the tool's centre is on floor `swept` before. The engagement is measured with each
/// front after the whole one before it; the passes run in another order where that saves lifts
/// ([`pass_order`]), and then a stretch measured clear can still have stock before it.
fn clear_on_swept<K: Regions>(
    kernel: &K,
    swept: &[Region2],
    segs: &[Seg2],
    slowed: &[(f64, f64, f64)],
    up_to: f64,
) -> Result<Vec<(f64, f64, f64)>, ToolpathError> {
    if slowed.iter().all(|s| s.2 <= FEED_UP_MAX) {
        return Ok(slowed.to_vec());
    }
    let point = |along: f64| {
        let mut left = along;
        for (i, s) in segs.iter().enumerate() {
            let len = s.length();
            if left <= len || i + 1 == segs.len() {
                return Some(s.point_at((left / len.max(TOL)).clamp(0.0, 1.0)));
            }
            left -= len;
        }
        None
    };
    let on = |along: f64| -> Result<bool, ToolpathError> {
        let Some(q) = point(along) else { return Ok(false) };
        for region in swept {
            if crate::place::place_of(kernel, region, q)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut out: Vec<(f64, f64, f64)> = Vec::new();
    for &(from, to, factor) in slowed {
        if factor <= FEED_UP_MAX {
            out.push((from, to, factor));
            continue;
        }
        let n = ((to - from) / HUG_LOOK).ceil().clamp(1.0, 4096.0) as usize;
        let at = |k: usize| from + (to - from) * k as f64 / n as f64;
        let first = out.len();
        let mut before = on(from)?;
        for k in 1..=n {
            let here = on(at(k))?;
            let f = if before && here { factor } else { up_to };
            match out.get_mut(first..).and_then(|o| o.last_mut()) {
                Some(last) if last.2 == f => last.1 = at(k),
                _ => out.push((at(k - 1), at(k), f)),
            }
            before = here;
        }
    }
    Ok(out)
}

/// The arcs easing out of a pass or into the next at `z`: at the link feed while the tool's centre
/// is on floor swept before (its whole disc then over cut floor, as on a link), at the cutting
/// feed for the rest. On a step cut across its width (George's clamp, 2026-12-23) these arcs over
/// cut floor were a quarter of the time.
fn lead_moves<K: Regions>(
    kernel: &K,
    path: &mut Path,
    role: solidcraft_cam_model::MoveRole,
    arcs: &[Seg2],
    z: f64,
    split: crate::pocket::SweptSplit<'_>,
) -> Result<(), ToolpathError> {
    let swept = |q: Vec2| -> Result<bool, ToolpathError> {
        for region in split.swept {
            if crate::place::place_of(kernel, region, q)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    };
    // Out of a pass whose end was slowed for its bite, the arc's first bite is the same: at that
    // feed until it is over cut floor (Verify Vera, 2026-12-23).
    let ended = path.moves.last().filter(|m| role == solidcraft_cam_model::MoveRole::LeadOut && m.role == solidcraft_cam_model::MoveRole::Cut);
    let cut_feed = ended.map_or(split.cut, |m| m.feed.min(split.cut));
    for a in arcs {
        let n = (a.length() / HUG_LOOK).ceil().clamp(4.0, 256.0) as usize;
        let at = |k: usize| k as f64 / n as f64;
        // Stretches between two points looked at, fast where both are on swept floor.
        let mut runs: Vec<(usize, bool)> = Vec::new();
        let mut before = swept(a.point_at(0.0))?;
        for k in 1..=n {
            let here = swept(a.point_at(at(k)))?;
            let fast = before && here;
            match runs.last_mut() {
                Some(r) if r.1 == fast => r.0 = k,
                _ => runs.push((k, fast)),
            }
            before = here;
        }
        let mut from = 0;
        for (to, fast) in runs {
            let part = if from == 0 && to == n { *a } else { a.part(at(from), at(to)) };
            let bites = match &split.bite {
                Some(bite) if !fast => bite.slowed(std::slice::from_ref(&part))?,
                _ => Vec::new(),
            };
            let len = part.length();
            let mut done = 0.0;
            for (b0, b1, factor) in bites {
                if b0 - done > TOL {
                    path.tagged(role, |p| p.seg(&part.part(done / len, b0 / len), z, z, cut_feed));
                }
                path.tagged(role, |p| p.seg(&part.part(b0 / len, b1 / len), z, z, cut_feed.min(split.cut * factor)));
                done = b1;
            }
            if done == 0.0 {
                path.tagged(role, |p| p.seg(&part, z, z, if fast { split.fast } else { cut_feed }));
            } else if len - done > TOL {
                path.tagged(role, |p| p.seg(&part.part(done / len, 1.0), z, z, cut_feed));
            }
            from = to;
        }
    }
    Ok(())
}

/// The lead radii tried at a pass end, largest first, as multiples of the tool radius: the wide
/// taper where it fits, smaller where the pass ends near a wall (George 2026-12-16, "cut like
/// Fusion": a lead arc out of every pass and into the next, straight only where none fits).
const LEAD_RADII: [f64; 4] = [TAPER, 1.0, 0.5, 0.25];

/// [`taper_arcs`] at the largest of [`LEAD_RADII`] (times the tool radius `r`) that fits. Where
/// either pass runs `back` (the one ended, the one next), conventional, the floor it leaves is on
/// its right: each arc is then its own, turned to its pass's floor and never to its stock.
#[allow(clippy::too_many_arguments)]
fn lead_arcs<K: Regions>(
    kernel: &K,
    region: &[Region2],
    air: &[Region2],
    end: Vec2,
    t: Vec2,
    start: Vec2,
    t1: Vec2,
    r: f64,
    back: [bool; 2],
) -> Result<Option<(Vec<Seg2>, Seg2)>, ToolpathError> {
    if back != [false; 2] {
        for k in LEAD_RADII {
            if let Some(out) = ease_arc(kernel, region, air, end, t, k * r, true, floor_side(back[0]))?
                && let Some(into) = ease_arc(kernel, region, air, start, t1, k * r, false, floor_side(back[1]))?
            {
                return Ok(Some((vec![out], into)));
            }
        }
        return Ok(None);
    }
    for k in LEAD_RADII {
        if let Some(arcs) = taper_arcs(kernel, region, air, end, t, start, t1, k * r)? {
            return Ok(Some(arcs));
        }
    }
    Ok(None)
}

/// Which way an arc turns to the floor a pass has cut, the likelier first (1: left). A blended
/// pass that climbs can have it on its right; one cut `back` always does.
fn floor_side(back: bool) -> &'static [f64] {
    if back { &[-1.0] } else { &[1.0, -1.0] }
}

/// The way into the stock from `here`, in the air beside it, onto the pass that starts at `onto`
/// (the point and the direction): the widest easing arc that fits in the `region` the tool may cut,
/// the air beside the stock too, and a straight bit along its own
/// start out to the air (`cleared`) where it begins in the stock.
#[allow(clippy::too_many_arguments)]
fn roll_in<K: Regions>(
    kernel: &K,
    region: &[Region2],
    cleared: &[Region2],
    here: Vec2,
    (start, t): (Vec2, Vec2),
    r: f64,
    back: bool,
) -> Result<Option<(Option<Seg2>, Seg2)>, ToolpathError> {
    for k in LEAD_RADII {
        for turn in floor_side(back) {
            let Some(arc) = ease_arc(kernel, region, &[], start, t, k * r, false, &[*turn])? else { continue };
            let (from, along) = (arc.start(), arc.start_tangent());
            if link_inside(kernel, cleared, here, from)? {
                return Ok(Some((None, arc)));
            }
            for out in ROLL_OUT {
                let p = from - along * (out * r);
                if link_inside(kernel, cleared, here, p)? && link_inside(kernel, region, p, from)? {
                    return Ok(Some((Some(Seg2::Line { a: p, b: from }), arc)));
                }
            }
        }
    }
    Ok(None)
}

/// How far out before its arc a roll-in may start, in tool radii.
const ROLL_OUT: [f64; 4] = [0.125, 0.25, 0.5, 1.0];

/// [`ease_arc`] out of the cut at the largest of [`LEAD_RADII`] that fits.
fn ease_arc_any<K: Regions>(
    kernel: &K,
    region: &[Region2],
    air: &[Region2],
    at: Vec2,
    t: Vec2,
    r: f64,
    back: bool,
) -> Result<Option<Seg2>, ToolpathError> {
    for k in LEAD_RADII {
        if let Some(a) = ease_arc(kernel, region, air, at, t, k * r, true, floor_side(back))? {
            return Ok(Some(a));
        }
    }
    Ok(None)
}

/// One easing arc: out of the cut from `at` travelling `t` (`out`), or into the cut ending at
/// `at` travelling `t`, a quarter turn of radius `rho` toward the first of the `turns` that lies in
/// `region`.
#[allow(clippy::too_many_arguments)]
fn ease_arc<K: Regions>(
    kernel: &K,
    region: &[Region2],
    air: &[Region2],
    at: Vec2,
    t: Vec2,
    rho: f64,
    out: bool,
    turns: &[f64],
) -> Result<Option<Seg2>, ToolpathError> {
    let Some(t) = t.normalized() else { return Ok(None) };
    if !(rho > 0.0) {
        return Ok(None);
    }
    for &turn in turns {
        let c = at + Vec2::new(-t.y, t.x) * (turn * rho);
        let a = (at - c).y.det_atan2((at - c).x);
        let arc = if out {
            Seg2::Arc { center: c, radius: rho, start: a, sweep: turn * EASE_SWEEP }
        } else {
            Seg2::Arc { center: c, radius: rho, start: a - turn * EASE_SWEEP, sweep: turn * EASE_SWEEP }
        };
        if arc_fits(kernel, region, air, &arc)? {
            return Ok(Some(arc));
        }
    }
    Ok(None)
}

/// How far (in tool diameters) a link between passes stays down through cleared floor rather
/// than lift, however quick the lift would be (George 2026-12-16: "keep the tool in the cut as
/// much as possible"). Longer routes still lift.
pub const STAY_DOWN_DIAMETERS: f64 = 20.0;

/// The rounding of a front's inside corners when the fronts grow from the air beside the stock,
/// as a multiple of the tool radius (George 2026-12-11, "fix today's Adaptive": the fronts follow
/// the stock's sharp corners from the outside, and sharp corners slow the control; corners are
/// rounded by tool size, a quarter of the diameter, as the blend's were).
pub const AIR_ROUND: f64 = 0.5;

/// What a rounder front's round is cut to when the front stalls (what is left is narrower than
/// the round): half.
const STALL_ROUND: f64 = 0.5;

/// The round a stalled rounder front tries again with: half of `rounder`, never under
/// `air_round`; once half is under one stepover `ae` it drops straight to `air_round`, so a front
/// with no round to fall back to (no seed: `air_round` 0) is not halved toward 0 hundreds of
/// times (Verify Vera, 2026-12-22).
pub fn stalled_round(rounder: f64, air_round: f64, ae: f64) -> f64 {
    let half = rounder * STALL_ROUND;
    if half < ae.max(air_round) { air_round } else { half }
}

/// The largest engagement of `samples`; infinite when the kernel could not measure them (the
/// rounder front is then not taken).
fn worst_angle(samples: Result<Vec<Sample>, ToolpathError>) -> Result<f64, ToolpathError> {
    match samples {
        Ok(s) => Ok(s.iter().fold(0.0f64, |m, sm| m.max(sm.angle))),
        Err(ToolpathError::Kernel(_)) => Ok(f64::INFINITY),
        Err(e) => Err(e),
    }
}

/// How much rounder, in stepovers, each front from the air tries to be than the last (George
/// 2026-12-16, "fusions is rounder": Fusion's passes get rounder corners as they move in). A
/// front takes the larger round only where the tool's engagement along it stays within the
/// limit (or no higher than keeping the last round).
const ROUND_GROW: f64 = 0.5;

/// How much less round, in stepovers, each front gets once the fronts meet a wall or island, back
/// down to [`AIR_ROUND`].
const ROUND_SHRINK: f64 = 0.5;

/// The roundest a front's corners get, in tool radii.
const ROUND_MAX: f64 = 6.0;

/// How often, in stepovers, a rounder front's engagement is sampled.
const ROUND_SPACING: f64 = 0.25;

/// The radius the sharp turns of a pass are rounded to (see [`filleted`]), as a multiple of the
/// tool radius: a tenth of the diameter (George 2026-12-16, "sharp corners slow the control, use
/// radii by tool diameter").
pub const CORNER_ROUND: f64 = 0.2;

/// Stock a front would leave standing between itself and a wall thinner than this share of the
/// stepover is taken with that front (George 2026-12-11: thin stock breaks tools at deep
/// stepdowns; "the load may float slightly"): the side cut there is up to `1 + THIN_WALL` times
/// the stepover, along the whole wall where a straight wall is left so, and its feed is slowed as
/// any over-limit stretch is. That holds up to a stepover of the tool's radius; above it the share
/// shrinks (see [`thin_wall`]). Two narrower passes there instead cut 8 minutes longer on a 30 in
/// part (332.7 against 340.3 at a .750 in load, 2026-12-24) with the same widest cut.
pub const THIN_WALL: f64 = 0.5;

/// The thinnest wall (mm) a pass at the load `ae` leaves for the next one: thinner goes with it.
/// [`THIN_WALL`] of the load, but no more than half of what the load leaves of the tool's width:
/// at 1.5 in on a 2 in tool the last pass along a wall took up to 2.25, all the tool has (George's
/// long part, 2026-12-23).
fn thin_wall(ae: f64, r: f64) -> f64 {
    (THIN_WALL * ae).min((2.0 * r - ae) / 2.0).max(0.0)
}

/// What [`settled`] keeps between fronts: half the thinnest wall to leave, and the piece shrunk
/// by it (made on first use; `Some(None)` once it could not be made exactly).
struct ThinWalls {
    half: f64,
    /// The shortest stretch of thin wall worth taking (mm): shorter ones are the wedges where a
    /// front meets a wall, which the next front takes at its own width.
    least: f64,
    room: Option<Option<Vec<Region2>>>,
    /// The piece's sides laid out to ask how near one is ([`thin_strip`]), the same for every front.
    sides: Option<crate::engagement::SegGrid>,
    /// Whether closing the piece by a round leaves it as it is, with the round it was made for.
    piece_closed: Option<(f64, bool)>,
}

/// Whether some stretch of `chains` at least `least` long runs closer than `thin` to the piece's
/// walls without touching them (a wall of stock thinner than `thin` would stand there), judged
/// at samples a tenth of `least` apart: the quick check before [`settled`] makes the booleans.
fn thin_strip(chains: &[Chain], walls: &crate::engagement::SegGrid, thin: f64, least: f64) -> bool {
    let step = least / 10.0;
    let touch = 1e-3 * thin;
    for c in chains {
        let mut run = 0.0;
        // Whether the stretch being walked began on the wall itself, and its thickest.
        let (mut from_wall, mut thickest) = (false, 0.0f64);
        for sg in &c.segs {
            let len = sg.length();
            let n = (len / step).ceil().max(1.0) as usize;
            for i in 0..n {
                let p = sg.point_at((i as f64 + 0.5) / n as f64);
                let g = walls.near(p, thin).iter().map(|w| w.distance_to(p)).fold(f64::INFINITY, f64::min);
                if g > touch && g < thin {
                    run += len / n as f64;
                    thickest = thickest.max(g);
                    if run >= least {
                        return true;
                    }
                } else {
                    // A hair from wall to wall is no wedge the next front takes at its own width:
                    // all the next front would find there is this hair.
                    if run > 0.0 && from_wall && g <= touch && thickest <= thin / 5.0 {
                        return true;
                    }
                    (run, thickest) = (0.0, 0.0);
                    from_wall = g <= touch;
                }
            }
        }
    }
    false
}

/// The front `(next, chains)` after `prev` with its inside corners rounded to `round` (none when
/// 0) and the walls it would leave thinner than `2 walls.half` taken with it: the front region
/// closed by `round`, then the stock left (`piece` less the front) opened by `walls.half`, all
/// within the piece and within `2 walls.half` of the front. Today's front unchanged when the exact growth or the kernel cannot make it.
fn settled<K: Regions>(
    kernel: &K,
    front: (Vec<Region2>, Vec<Chain>),
    prev: &[Region2],
    piece: &[Region2],
    walls: &mut ThinWalls,
    round: f64,
    stop: Stop,
) -> Result<Settled, ToolpathError> {
    stop.check()?;
    let mut next = front.0.clone();
    let mut grew = 0.0;
    let mut changed = false;
    if round > 0.0
        && let Some(c) = crate::close::closed(&next, round)
    {
        // A piece that closing leaves as it is holds every closed front already: no clipping.
        // (Known for the round it was checked with: the fronts' round can grow.)
        let piece_closed = match walls.piece_closed {
            Some((at, closed)) if at == round => closed,
            _ => {
                let a: f64 = piece.iter().map(area_of).sum();
                let closed = crate::close::closed(piece, round).is_some_and(|c| c.iter().map(area_of).sum::<f64>() <= a * (1.0 + 1e-9));
                walls.piece_closed = Some((round, closed));
                closed
            }
        };
        let c = if piece_closed {
            Some(c)
        } else {
            match crate::trim::intersect_exactly(&c, piece) {
                Some(c) => Some(c),
                None => crate::remaining::combine(kernel, &c, piece, BoolOp::Intersect).ok().map(close_joints),
            }
        };
        if let Some(c) = c {
            next = beside_the_front(c, &front.0);
            changed = true;
        }
    }
    let mut thin = || {
        let sides = walls.sides.get_or_insert_with(|| {
            let mut sides = crate::engagement::SegGrid::new(2.0 * walls.half);
            piece.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter()).for_each(|w| sides.push(*w));
            sides
        });
        thin_strip(&front.1, sides, 2.0 * walls.half, walls.least)
    };
    if walls.half > 0.0 && thin() {
        let half = walls.half;
        // The exact growth isn't sure of every outline (a stock body's stepped one, on Bill's round
        // blank, 2026-12-24: .015 in was left along each wall for a pass of its own): the kernel's then.
        let wider = |of: &[Region2], by: f64| crate::close::grown(of, by).or_else(|| offset_regions_until(kernel, of, by, stop).ok());
        let room =
            walls.room.get_or_insert_with(|| crate::close::shrunk(piece, half).or_else(|| offset_regions_until(kernel, piece, -half, stop).ok()));
        // The stock left opened: the room less the front grown by `half`, grown back by `half`.
        // What of the piece lies outside that is the front with every thinner wall taken.
        let opened = match (room.as_deref(), wider(&next, half)) {
            (Some(room), Some(g)) => crate::remaining::combine(kernel, room, &g, BoolOp::Cut).ok().and_then(|e| wider(&e, half)),
            _ => None,
        };
        // Only walls beside the front: a narrow neck of stock farther off is cut when a front
        // reaches it, not slotted now.
        let near = wider(&next, 2.0 * half)
            .and_then(|g| crate::trim::intersect_exactly(&g, piece).or_else(|| crate::remaining::combine(kernel, &g, piece, BoolOp::Intersect).ok()));
        if let (Some(o), Some(near)) = (opened, near)
            && let Ok(n) = crate::remaining::combine(kernel, &near, &o, BoolOp::Cut)
        {
            let n: Vec<Region2> = close_joints(n);
            // Only a front that grew (by more than rounding) is worth new chains.
            if n.iter().map(area_of).sum::<f64>() > next.iter().map(area_of).sum::<f64>() + 1e-6 {
                next = n;
                grew = 2.0 * walls.half;
                changed = true;
            }
        }
    }
    // A stop inside the growing above is a stop, not a growth that could not be made.
    stop.check()?;
    if !changed {
        return Ok((front, 0.0, None, false));
    }
    match tidy_and_chains(kernel, next, prev) {
        Ok(f) if !f.1.is_empty() || front.1.is_empty() => Ok((f, grew, Some(front), false)),
        Ok(_) => Ok((front, 0.0, None, true)),
        Err(ToolpathError::Kernel(_)) => Ok((front, 0.0, None, false)),
        Err(e) => Err(e),
    }
}

/// The pieces of `closed`, a `front` closed by a round, that hold some of it. In the middle of what is
/// still standing the round can leave a crumb where three of its circles nearly meet, far from any
/// floor cut: cut as a lap of its own, the tool went straight down into the stock for it. The fronts
/// after this one get to it.
fn beside_the_front(closed: Vec<Region2>, front: &[Region2]) -> Vec<Region2> {
    if closed.len() < 2 {
        return closed;
    }
    let held: std::collections::HashSet<usize> =
        front.iter().filter_map(|f| f.outer.segs.first()).filter_map(|s| crate::rough3d::piece_at(&closed, s.start())).collect();
    closed.into_iter().enumerate().filter(|(i, _)| held.contains(i)).map(|(_, c)| c).collect()
}

/// [`settled`]'s answer: the front, how much farther than its width it may reach from the last
/// (the thin walls it took), today's front when it changed it, and whether what is left is so narrow
/// that the rounding filled all of it (the front is then today's).
type Settled = ((Vec<Region2>, Vec<Chain>), f64, Option<(Vec<Region2>, Vec<Chain>)>, bool);

/// Checks exactly that the fronts, now ended, reached the whole piece: the fronts can stop
/// growing short of the wall where their bands are built a little short (see [`chain_band`]),
/// and stopping there silently would leave floor uncut. Anything of `piece` outside the last
/// front region wider than [`MIN_FRONT_WIDTH`] is named by a point of it, to be reported and left,
/// unless the tool (radius `r`) cut all it would cut there from beside it: where the fronts close
/// in on the middle of a wide face, a spot the tool's centre never went over is no stock left (a
/// plain 30 x 12 in face was red for one, 2026-12-23). Such spots are the second answer.
fn reached_the_wall<K: Regions>(
    kernel: &K,
    piece: &Region2,
    last: &[Region2],
    r: f64,
    stop: Stop,
) -> Result<(Option<Vec2>, Vec<Region2>), ToolpathError> {
    let left = crate::remaining::combine(kernel, std::slice::from_ref(piece), last, BoolOp::Cut)?;
    if left.is_empty() {
        return Ok((None, Vec::new()));
    }
    let wide = offset_regions_until(kernel, &left, -MIN_FRONT_WIDTH, stop)?;
    if wide.is_empty() {
        return Ok((None, Vec::new()));
    }
    let stands = |spot: &Region2| -> Result<f64, ToolpathError> {
        let there = offset_regions_until(kernel, std::slice::from_ref(spot), r, stop)?;
        let cut = offset_regions_until(kernel, last, r, stop)?;
        let left = crate::remaining::combine(kernel, &there, &cut, BoolOp::Cut)?;
        Ok(left.iter().map(area_of).sum())
    };
    for spot in &wide {
        match stands(spot) {
            Ok(area) if area <= POST_LEAST => {}
            // What the kernel can't measure is named.
            Ok(_) | Err(ToolpathError::Kernel(_)) => return Ok((spot.outer.segs.first().map(|s| s.start()), Vec::new())),
            Err(e) => return Err(e),
        }
    }
    Ok((None, wide))
}

/// How far from its centre's path (mm) a tool of radius `r` with the corner radius `corner` (`r` for
/// a ball) cuts the floor to within [`FLOOR_RIDGE_LEAST`]: `r` for a flat end.
pub(crate) fn floor_reach(r: f64, corner: f64) -> f64 {
    let corner = corner.clamp(0.0, r.max(0.0));
    let rise = corner - FLOOR_RIDGE_LEAST.min(corner);
    r - corner + (corner * corner - rise * rise).max(0.0).sqrt()
}

/// Half the gap between two passes, as a fraction of the load. A hair over half: at half exactly
/// the two sides of an ordinary gap just touch.
pub(crate) const HALF_LOAD: f64 = 0.52;

/// Takes off the peak a ball or a nearly round bull nose leaves in the middle of the ring it came
/// down on (.67 mm for a 10 mm ball on a 5 mm ring): rings further in, twice `reach` apart, until
/// the middle is within `reach` (mm) of one. Nothing for a tool whose end covers the middle.
fn over_the_middle(path: &mut Path, piece: &Piece, z: f64, reach: f64, feeds: &Feeds) {
    let mut ring = piece.helix;
    // From where the tool stands on its ring (the ramp ends anywhere on it), so it only steps
    // inwards and never straight across the peak (Verify Vera, 2026-12-24).
    let Some(at) = path.pos().map(|p| Vec2::new(p[0], p[1]) - piece.centre).filter(|d| d.length() > TOL) else { return };
    let start = at.y.det_atan2(at.x);
    while ring > reach {
        ring = (ring - 2.0 * reach).max(0.0);
        if ring <= TOL {
            path.line(v3(piece.centre, z), feeds.cutting);
            return;
        }
        path.line(v3(piece.centre + Vec2::from_angle(start) * ring, z), feeds.cutting);
        let round = Seg2::Arc { center: piece.centre, radius: ring, start, sweep: -std::f64::consts::TAU };
        path.segs_at_slowed(&split_full_circles(vec![round]), z, &[]);
    }
}

/// A point of `p`'s closed-in floor ([`Piece::closed_in`]) where a tool of radius `r` with the corner
/// radius `corner` leaves a ridge higher than those between two passes at the load `ae` (the floor
/// ridge note tells those): farther than half the load, and than [`floor_reach`], from where its
/// centre went, over the last front or along the finish ring. What the kernel can't measure is named.
fn ridge_left<K: Regions>(kernel: &K, p: &Piece, r: f64, corner: f64, ae: f64, stop: Stop) -> Result<Option<Vec2>, ToolpathError> {
    let Some(last) = p.fronts.get(p.closed_by).filter(|_| corner > 0.0 && !p.closed_in.is_empty()) else { return Ok(None) };
    let reach = floor_reach(r, corner).max(HALF_LOAD * ae);
    let cut = |from: &[Region2], by: &[Region2], op| kernel.region_boolean(from, by, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel);
    for spot in &p.closed_in {
        let one = std::slice::from_ref(spot);
        let stands = (|| {
            let left = cut(one, &offset_regions_until(kernel, &last.region, reach, stop)?, BoolOp::Cut)?;
            if left.is_empty() {
                return Ok(left);
            }
            let mut left = cut(&left, &offset_regions_until(kernel, std::slice::from_ref(&p.region), -reach, stop)?, BoolOp::Intersect)?;
            // A channel's circles cut beside their own way round, not all they go round.
            for s in p.fronts.iter().skip(p.closed_by + 1).flat_map(|f| &f.chains).flat_map(|c| &c.segs) {
                let Seg2::Arc { center, radius, .. } = *s else { continue };
                if left.is_empty() {
                    break;
                }
                let inside = if radius > reach + TOL { cut(&left, &[disk(center, radius - reach)], BoolOp::Intersect)? } else { Vec::new() };
                left = cut(&left, &[disk(center, radius + reach)], BoolOp::Cut)?;
                left.extend(inside);
            }
            Ok(left)
        })();
        match stands {
            Ok(left) => {
                if let Some(g) = left.iter().find(|g| area_of(g) > POST_LEAST) {
                    return Ok(g.outer.segs.first().map(|s| s.start()));
                }
            }
            Err(ToolpathError::Kernel(_)) => return Ok(spot.outer.segs.first().map(|s| s.start())),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// An edge of the air this near the piece's own edge lies on it, mm (a boolean's edges come back
/// moved by far less).
const ON_WALL: f64 = 1e-3;

/// The width of the front that grows from the tool-centre path `from`: `ae`, or less where an
/// arc of it turns counter-clockwise (climb milling: material outside the arc, wrapping the tool,
/// as when a bore is opened). See [`concave_width`]. A short arc (under half the tool radius
/// long: the tool pivoting round a chain's end, an inside corner of material) or one so tight that
/// it would need less than a tenth of `ae` does not set the width: one such pivot would make every
/// front of the part narrow, and the corner loops take those stretches.
pub fn front_width(from: &[Seg2], r: f64, ae: f64) -> f64 {
    let floor = MIN_WIDTH_FRACTION * ae;
    let mut w = ae;
    for s in from {
        if let Seg2::Arc { radius, sweep, .. } = *s
            && sweep > 0.0
            && radius * sweep >= r / 2.0
        {
            let c = concave_width(radius, r, ae);
            if c >= floor {
                w = w.min(c);
            }
        }
    }
    w
}

/// The smallest front width as a fraction of `ae`: where a concave cut needs less, the corner
/// loops take the load.
pub const MIN_WIDTH_FRACTION: f64 = 0.1;

/// The width `w` at which a tool of radius `r` whose centre runs on the circle of radius
/// `rho0 + w`, round cleared material out to radius `rho0 + r` (the previous centre circle of
/// radius `rho0` grown by `r`), has exactly the engagement of a straight side cut of width `ae`,
/// `L = acos(1 - ae / r)`.
///
/// The tool circle (centre at distance `s` from the middle) meets the cleared edge (radius `R1`)
/// where the angle from the outward direction is `acos((R1² - s² - r²) / (2 s r))`, so the
/// engagement equals `L` when `R1² = s² + r² + 2 s r cos L`. With `R1 = rho0 + r` this is a
/// quadratic in `s`: `s = -r cos L + sqrt(r² cos² L + (rho0 + r)² - r²)`, and `w = s - rho0`. It
/// tends to `ae` as `rho0` grows (a straight wall) and is at most `ae`.
pub fn concave_width(rho0: f64, r: f64, ae: f64) -> f64 {
    let c = 1.0 - ae / r;
    let s = -r * c + (r * r * c * c + (rho0 + r) * (rho0 + r) - r * r).max(0.0).sqrt();
    (s - rho0).clamp(0.0, ae)
}

/// The front after the centre region `prev` in `piece`: the region `(prev grown by ae) ∩ piece`
/// and the chains of its boundary that are not boundary of `prev` (unordered; none once the
/// fronts have reached the wall).
///
/// `cut` is the last front's chains (`None` for `prev` given whole, as the helix's disk): `prev`
/// grown by `ae` is `prev` united with the radius-`ae` bands round its boundary, and only those
/// chains need a band. The rest of `prev`'s boundary lies on the piece's wall (a point of it
/// inside the piece would be inside the next region, so not on its boundary): its band reaches
/// into `prev` or out of the piece, except at its ends, which are a chain's ends too.
pub fn next_front<K: Regions>(
    kernel: &K,
    prev: &[Region2],
    cut: Option<&[Chain]>,
    piece: &[Region2],
    ae: f64,
    stop: Stop,
) -> Result<(Vec<Region2>, Vec<Chain>), ToolpathError> {
    #[cfg(test)]
    if let Some((at, radius)) = REFUSED_ROUND.get()
        && boundary_segs(prev).iter().any(|s| s.point_at(s.closest_param(at)).dist(at) < radius + ae)
    {
        return Err(ToolpathError::Kernel("refused for a test".into()));
    }
    if let Some(grown) = crate::grow::grow_exactly(prev, ae) {
        return front_from(kernel, &grown, prev, piece);
    }
    // Tiny pieces in the last front's region (where two fronts met, or the image of a short
    // piece of a fitted outline) stop the quick growth; tidied of them it grows a hair less,
    // never more, which keeps the front between `prev` and `prev` grown by `ae`. Where the
    // kernel refuses that front, the bands below build it as before.
    if let Some(grown) = crate::grow::grow_tidied(prev, ae) {
        match front_from(kernel, &grown, prev, piece) {
            Err(ToolpathError::Kernel(_)) => {}
            other => return other,
        }
    }
    // Where pieces of the last front's region meet as they grow (a ragged region of material
    // left, a hole closing), neither quick growth applies; the growth made by cutting the moved
    // sides where they cross ([`crate::dilate`]) is the same region as the bands' and takes
    // thousandths of the time. It is given only when it holds every side of the last front's
    // region (so the front never shrinks). Where the kernel refuses that front, the bands build
    // it as before.
    if let Some(grown) = crate::dilate::grow_any(prev, ae, stop) {
        match front_from(kernel, &grown, prev, piece) {
            Err(ToolpathError::Kernel(_)) => {}
            other => return other,
        }
    }
    let grown = match cut {
        None => offset_regions_until(kernel, prev, ae, stop)?,
        Some(chains) => match grow_by_chains(kernel, prev, chains, ae, stop) {
            // The kernel refuses a few unions of near-tangent bands; the whole offset is the same
            // region, built from every boundary segment instead.
            Err(ToolpathError::Kernel(_)) => {
                let loops: Vec<Chain> = prev.iter().flat_map(|r| r.loops()).map(|lp| Chain { segs: lp.segs.clone(), closed: true }).collect();
                match grow_by_chains(kernel, prev, &loops, ae, stop) {
                    // Refused as well, the region's own growth: a lump on a casting was left standing
                    // for the want of it, and the next level fed through it (2026-12-24).
                    Err(ToolpathError::Kernel(_)) => offset_regions_until(kernel, prev, ae, stop)?,
                    other => other?,
                }
            }
            other => other?,
        },
    };
    front_from(kernel, &grown, prev, piece)
}

#[cfg(test)]
thread_local! {
    /// On this thread, no front grows nearer to this point than this: a lump the kernel won't let the
    /// fronts over, which no small shape was found to do by itself.
    pub(crate) static REFUSED_ROUND: std::cell::Cell<Option<(Vec2, f64)>> = const { std::cell::Cell::new(None) };
}

/// `regions` grown by `d`: exactly without booleans where [`crate::grow`] can, else by booleans.
pub(crate) fn grow<K: Regions>(kernel: &K, regions: &[Region2], d: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    match crate::grow::grow_exactly(regions, d) {
        Some(g) => Ok(g),
        None => offset_regions_until(kernel, regions, d, stop),
    }
}

/// `prev` united with the radius-`ae` bands round `chains`.
fn grow_by_chains<K: Regions>(kernel: &K, prev: &[Region2], chains: &[Chain], ae: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    let mut bands = Vec::new();
    for c in chains {
        bands.extend(chain_band(c, ae)?);
    }
    let bands = union_all(kernel, bands, stop)?;
    if bands.is_empty() {
        return Ok(prev.to_vec());
    }
    crate::remaining::combine(kernel, prev, &bands, BoolOp::Union)
}

/// The front region `grown ∩ piece` after `prev`, and its new chains.
///
/// Where the front crosses the piece's walls cleanly (or not at all) the intersection is made
/// exactly without the kernel ([`crate::trim`]); the kernel takes the touches and grazes.
fn front_from<K: Regions>(kernel: &K, grown: &[Region2], prev: &[Region2], piece: &[Region2]) -> Result<(Vec<Region2>, Vec<Chain>), ToolpathError> {
    if let Some(next) = crate::trim::intersect_exactly(grown, piece) {
        return tidy_and_chains(kernel, next, prev);
    }
    let next = crate::remaining::combine(kernel, grown, piece, BoolOp::Intersect)?;
    tidy_and_chains(kernel, close_joints(next), prev)
}

/// A joint the kernel's own input check (loops closed within ten times the tolerance) refuses.
const UNCLOSED: f64 = 9.0 * BOOLEAN_TOLERANCE;

/// The most a line's end is moved to close a joint.
const CLOSE_AT_MOST: f64 = 1e-4;

/// `regions` with each joint left open by more than [`UNCLOSED`] (the kernel's answer at a front
/// that grazes a wall can end a line 1e-5 from the arc after it, and then refuses that loop as
/// input) closed by moving the end of a line beside it onto the other piece's end. A move of at
/// most [`CLOSE_AT_MOST`]: the line keeps within that of where it was.
fn close_joints(mut regions: Vec<Region2>) -> Vec<Region2> {
    for r in &mut regions {
        for lp in std::iter::once(&mut r.outer).chain(r.holes.iter_mut()) {
            let n = lp.segs.len();
            for i in 0..n {
                let j = (i + 1) % n;
                let (end, start) = (lp.segs[i].end(), lp.segs[j].start());
                let gap = end.dist(start);
                if !(gap > UNCLOSED && gap <= CLOSE_AT_MOST) {
                    continue;
                }
                if let Seg2::Line { b, .. } = lp.segs[j]
                    && b.dist(end) > CLOSE_AT_MOST
                {
                    lp.segs[j] = Seg2::Line { a: end, b };
                } else if let Seg2::Line { a, .. } = lp.segs[i]
                    && a.dist(start) > CLOSE_AT_MOST
                {
                    lp.segs[i] = Seg2::Line { a, b: start };
                }
            }
        }
    }
    regions
}

/// `next` with each loop's runs on one circle or line joined, and its chains after `prev`.
fn tidy_and_chains<K: Regions>(kernel: &K, next: Vec<Region2>, prev: &[Region2]) -> Result<(Vec<Region2>, Vec<Chain>), ToolpathError> {
    // A boolean keeps every boundary a piece of an input boundary, so a loop gathers runs of arcs
    // on one circle (or lines on one line) from fronts before; joined back into one, the next
    // offset has fewer bands and the kernel fewer near-coincident ends.
    let next: Vec<Region2> = next
        .into_iter()
        .map(|r| Region2 {
            outer: Loop2 { segs: merge_runs(&r.outer.segs, true) },
            holes: r.holes.iter().map(|h| Loop2 { segs: merge_runs(&h.segs, true) }).collect(),
        })
        .collect();
    let chains = new_chains(kernel, &next, prev)?.into_iter().filter(|c| stands_off(c, prev, MIN_FRONT_WIDTH)).collect();
    Ok((next, chains))
}

/// Whether `chain` lies `by` or more from the boundary of `prev` at its widest, judged at every
/// segment's ends and middle, so a chain thin in one place and wide in another is kept.
fn stands_off(chain: &Chain, prev: &[Region2], by: f64) -> bool {
    let clear = |p: Vec2| prev.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter()).all(|s| s.distance_to(p) >= by);
    // Its middle first: a chain is thin at its ends, and one place is enough.
    let (first, rest) = chain.segs.split_at(chain.segs.len() / 2);
    rest.iter().chain(first).any(|s| clear(s.mid()) || clear(s.start()) || clear(s.end()))
}

/// The region a disk of radius `ae` sweeps along `chain`, as pieces whose union it is: one body
/// per run of lines on one line or arcs on one circle (a whole circle is one annulus) and a disk
/// at each end of each run. Where this is a little short of the exact sweep (a tight arc's body,
/// a tiny run, two disks almost on one point), the front is narrower there, never wider: any
/// region between `Fk` and `Fk` grown by `ae` whose new boundary is cut keeps the floor-coverage
/// proof, and the kernel is spared edges a few thousandths long that it cannot read back.
fn chain_band(chain: &Chain, ae: f64) -> Result<Vec<Region2>, ToolpathError> {
    let tiny = TINY_PIECE.min(ae / 4.0);
    let runs = merge_runs(&chain.segs, chain.closed);
    let mut out = Vec::new();
    for (i, s) in runs.iter().enumerate() {
        // A run shorter than this has only the disk at its start.
        if s.length() < tiny {
            out.push(disk(s.start(), ae));
            continue;
        }
        out.push(body(s, ae)?);
        out.push(disk(s.end(), ae));
        if i == 0 && !chain.closed {
            out.push(disk(s.start(), ae));
        }
    }
    // Two disks whose centres are a few thousandths apart meet at a near-tangent the kernel
    // cannot read back; one of them is enough (the front a sliver narrower there, never wider).
    let mut kept: Vec<Region2> = Vec::with_capacity(out.len());
    for piece in out {
        let centre = disk_centre(&piece);
        if let Some(c) = centre
            && kept.iter().filter_map(disk_centre).any(|k| k.dist(c) < tiny)
        {
            continue;
        }
        kept.push(piece);
    }
    Ok(kept)
}

/// The centre of a disk made by [`disk`], or `None` for any other region.
fn disk_centre(r: &Region2) -> Option<Vec2> {
    match (r.holes.is_empty(), r.outer.segs.as_slice()) {
        (true, [Seg2::Arc { center, sweep, .. }]) if sweep.abs() >= std::f64::consts::TAU - 1e-12 => Some(*center),
        _ => None,
    }
}

/// Pieces of a chain shorter than this (mm) are banded by their end disks alone.
/// At most a quarter of the front's width, so narrow fronts don't lean on the end check.
const TINY_PIECE: f64 = 5e-2;

/// `segs` with neighbours on one line, or on one circle turning the same way, joined.
pub(crate) fn merge_runs(segs: &[Seg2], closed: bool) -> Vec<Seg2> {
    let mut out: Vec<Seg2> = Vec::with_capacity(segs.len());
    for &s in segs {
        if let Some(last) = out.last_mut()
            && let Some(j) = join(last, &s)
        {
            *last = j;
            continue;
        }
        out.push(s);
    }
    if closed
        && out.len() > 1
        && let (Some(&last), Some(&first)) = (out.last(), out.first())
        && let Some(j) = join(&last, &first)
    {
        out.pop();
        out[0] = j;
    }
    out
}

/// `a` then `b` as one line or arc, when they lie on one line or circle and turn the same way.
pub(crate) fn join(a: &Seg2, b: &Seg2) -> Option<Seg2> {
    if a.end().dist(b.start()) > BOOLEAN_TOLERANCE {
        return None;
    }
    match (*a, *b) {
        (Seg2::Line { a: p, b: q }, Seg2::Line { b: e, .. }) => {
            let d = q - p;
            let len = d.len();
            ((e - p).cross(d).abs() <= BOOLEAN_TOLERANCE * len && (e - q).dot(d) > 0.0).then_some(Seg2::Line { a: p, b: e })
        }
        (Seg2::Arc { center: c1, radius: r1, start, sweep: w1 }, Seg2::Arc { center: c2, radius: r2, sweep: w2, .. }) => {
            let w = w1 + w2;
            (c1.dist(c2) <= BOOLEAN_TOLERANCE && (r1 - r2).abs() <= BOOLEAN_TOLERANCE && w1 * w2 > 0.0 && w.abs() <= std::f64::consts::TAU + 1e-9)
                .then_some(Seg2::Arc { center: c1, radius: r1, start, sweep: w.clamp(-std::f64::consts::TAU, std::f64::consts::TAU) })
        }
        _ => None,
    }
}

/// The points whose foot on `s` (square to it) lies on it, within `ae` of it: a rectangle for a
/// line; an annular sector for an arc (a sector to the centre when `ae` reaches it; a whole circle
/// gives an annulus or a disk).
fn body(s: &Seg2, ae: f64) -> Result<Region2, ToolpathError> {
    match *s {
        Seg2::Line { a, b } => {
            let Some(d) = (b - a).normalized() else { return Ok(disk(a, ae)) };
            let n = d.perp() * ae;
            Ok(Region2 { outer: Loop2::polygon(&[a - n, b - n, b + n, a + n]), holes: Vec::new() })
        }
        Seg2::Arc { center, radius, start, sweep } => {
            // On the arc's inner side the body stops at half the arc's radius: a tight arc (the
            // tool pivoting round a chain's end) would otherwise give an inner arc a few
            // thousandths long, or a sector to the centre. Stopping short only makes the front
            // narrower there, never wider.
            let (lo, w) = if sweep >= 0.0 { (start, sweep) } else { (start + sweep, -sweep) };
            let outer = radius + ae;
            let inner = (radius - ae).max(radius / 2.0);
            let at = |rad: f64, ang: f64| center + Vec2::from_angle(ang) * rad;
            if w >= std::f64::consts::TAU - 1e-12 {
                return Ok(Region2 { outer: Loop2::circle(center, outer), holes: vec![Loop2::circle(center, inner).reversed()] });
            }
            Ok(Region2 {
                outer: Loop2 {
                    segs: vec![
                        Seg2::Arc { center, radius: outer, start: lo, sweep: w },
                        Seg2::Line { a: at(outer, lo + w), b: at(inner, lo + w) },
                        Seg2::Arc { center, radius: inner, start: lo + w, sweep: -w },
                        Seg2::Line { a: at(inner, lo), b: at(outer, lo) },
                    ],
                },
                holes: Vec::new(),
            })
        }
        _ => Err(ToolpathError::FreeForm),
    }
}

/// An entry helix's centre and centre-path radius in `piece`: the centre deep inside the piece
/// (see [`deepest_point`]) and the first of `radii` whose circle fits round it there, accepted
/// exactly (the centre lies inside the piece, at least that radius from every boundary piece).
/// With [`Ways::standing`], where that place is on the stock and there is one in the piece clear of
/// it, that one instead ([`clear_way_down`]).
pub(crate) fn entry(piece: &Region2, r: f64, ways: Ways<'_>, stop: Stop) -> Result<(Vec2, f64), ToolpathError> {
    let candidates = deepest_point(piece, r, stop)?;
    let radii = ways.radii;
    for &h in radii {
        for &(c, depth) in &candidates {
            if depth > h {
                let clear = ways.standing.map(|s| clear_way_down(piece, r, radii, s, c + Vec2::new(h, 0.0), stop)).transpose()?;
                return Ok(clear.flatten().unwrap_or((c, h)));
            }
        }
    }
    let at = piece.outer.segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
    let h = radii.iter().copied().fold(f64::INFINITY, f64::min);
    Err(ToolpathError::NoEntry { x: at.x, y: at.y, helix_diameter: 2.0 * (h + r) })
}

/// The ways into a piece from above: the radii of the entry's circle, tried in turn, and for a tool
/// that comes straight down the stock standing at this height, where it is known.
#[derive(Clone, Copy)]
pub(crate) struct Ways<'a> {
    pub(crate) radii: &'a [f64],
    pub(crate) standing: Option<&'a [Region2]>,
}

impl<'a> Ways<'a> {
    pub(crate) fn of(radii: &'a [f64]) -> Self {
        Self { radii, standing: None }
    }
}

/// The most places [`clear_way_down`] looks at.
const WAY_DOWN_GRID_MOST: f64 = 10_000.0;

/// Where in `piece` a tool that would come straight down on the stock at `usual` can come down clear
/// of all of `standing`: the entry's centre and radius, as [`entry`] gives them, the tool as far off
/// the stock as it gets. A bore beside a ledge is such a place: the deepest point of the area round
/// both can lie half over the ledge. `None`: `usual` is clear, or no such place is found.
fn clear_way_down(
    piece: &Region2,
    r: f64,
    radii: &[f64],
    standing: &[Region2],
    usual: Vec2,
    stop: Stop,
) -> Result<Option<(Vec2, f64)>, ToolpathError> {
    let stock: Vec<crate::place::Places<'_>> = standing.iter().map(crate::place::Places::new).collect();
    let on_stock = |p: Vec2| stock.iter().any(|s| s.around(p) != 0);
    if !crate::landing::end_on(usual, r, &on_stock) {
        return Ok(None);
    }
    let (segs, edges) = (boundary_segs(std::slice::from_ref(piece)), boundary_segs(standing));
    let places = crate::place::Places::new(piece);
    let least = radii.iter().copied().fold(f64::INFINITY, f64::min);
    let Some([x0, y0, x1, y1]) = segs.iter().map(run_box).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]) else {
        return Ok(None);
    };
    let (w, h) = (x1 - x0, y1 - y0);
    if !(least.is_finite() && w.is_finite() && h.is_finite()) {
        return Ok(None);
    }
    // The middles of the openings in the stock, where a bore the tool only just fits is clear, then a
    // grid.
    let middles = standing.iter().flat_map(|g| &g.holes).filter_map(|hole| {
        let b = hole.segs.iter().map(run_box).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
        Some(Vec2::new(0.5 * (b[0] + b[2]), 0.5 * (b[1] + b[3])))
    });
    let cell = (r / 4.0).max((w * h / WAY_DOWN_GRID_MOST).sqrt()).max(w.max(h) / WAY_DOWN_GRID_MOST);
    let (nx, ny) = ((w / cell).ceil() as usize, (h / cell).ceil() as usize);
    let grid = (0..nx).flat_map(|i| (0..ny).map(move |j| Vec2::new(x0 + (i as f64 + 0.5) * cell, y0 + (j as f64 + 0.5) * cell)));
    let mut best: Option<(f64, Vec2, f64)> = None;
    for at in middles.chain(grid) {
        stop.check()?;
        let centre = at - Vec2::new(least, 0.0);
        if on_stock(at) || places.around(centre) == 0 || crate::landing::end_on(at, r, &on_stock) {
            continue;
        }
        // Farther off than this is no safer.
        let off = edges.iter().map(|s| s.distance_to(at)).fold(1.25 * r, f64::min);
        if best.is_none_or(|(b, _, _)| off > b + TOL) {
            let depth = depth_in(&places, &segs, centre);
            if depth > least {
                best = Some((off, centre, depth));
            }
        }
    }
    let Some((off, centre, depth)) = best else { return Ok(None) };
    // The widest circle that fits there and still starts as far off the stock.
    let fits = |h: f64| depth > h && h - least <= off - r && !crate::landing::end_on(centre + Vec2::new(h, 0.0), r, &on_stock);
    Ok(Some((centre, radii.iter().copied().find(|&h| fits(h)).unwrap_or(least))))
}

/// How far past the air's edge the finish ring counts as in the air (see [`out_of_air`]): the
/// edge of a piece entered from outside is the edge of its air, so its ring lies on that edge.
const AIR_EDGE: f64 = 1e-3;

/// The finish ring's `loops` without their stretches in `air`: a piece entered from outside the
/// stock has an outer edge out beside the stock, all air, where a lap round would cut nothing
/// (George, 2026-12-09: no wasted circles when the cut is open). What is kept runs along the
/// part's walls and the stock's; a loop cut by the air becomes open chains, each starting and
/// ending on floor the fronts have cleared. Unchanged when the air cannot be grown exactly.
fn out_of_air<K: Regions>(kernel: &K, loops: Vec<Chain>, air: &[Region2], stop: Stop) -> Result<Vec<Chain>, ToolpathError> {
    let Some(grown) = crate::grow::grow_exactly(air, AIR_EDGE) else { return Ok(loops) };
    let keep = [(String::new(), grown)];
    let mut out = Vec::new();
    for lp in loops {
        let runs = crate::clip::runs(kernel, &lp.segs, lp.closed, &keep, stop)?;
        if runs.len() == 1 && runs[0].dropped.is_none() {
            out.push(lp);
            continue;
        }
        out.extend(
            runs.into_iter()
                .filter(|r| r.dropped.is_none() && r.segs.iter().map(|s| s.length()).sum::<f64>() > TOL)
                .map(|r| Chain { segs: r.segs, closed: false }),
        );
    }
    Ok(out)
}

/// The finish ring without the wall its fronts' passes already ran along: a pass on the wall
/// leaves it as the ring would, so going round again only cuts air (the Fusion comparison of
/// 2026-12-23: levels with one or two passes of stock took nearly twice Fusion's length). A
/// stretch with no more than `near` of such wall between it and the next is joined to it, and a
/// loop the stretches save no time on is run whole ([`RING_STRETCH`]).
fn ring_left(ring: Vec<Chain>, region: &Region2, fronts: &[Front], ae: f64, near: f64, stop: Stop) -> Result<Vec<Chain>, ToolpathError> {
    // Each piece of a pass with the box it lies in: a level of a 3D slice has thousands of them.
    let mut ran: Vec<(Seg2, [f64; 4])> = Vec::new();
    for c in fronts.iter().flat_map(|f| &f.chains) {
        // The short runs at its ends are left off a pass (see [`off_the_wall`]).
        let short = if c.closed { None } else { off_the_wall(region, &c.segs, WALL_RUN * ae) };
        let segs = short.map_or_else(|| c.segs.clone(), |s| s.both);
        ran.extend(segs.into_iter().filter(|s| s.length() > RING_GAP).map(|s| (s, run_box(&s))));
    }
    let mut out = Vec::new();
    for lp in ring {
        // The loop in stretches, each run along already or not.
        let mut parts: Vec<(Seg2, bool)> = Vec::new();
        for w in &lp.segs {
            stop.check()?;
            let mut at = 0.0;
            for (a, b) in shares_run(w, &ran) {
                if (a - at) * w.length() > RING_GAP {
                    parts.extend(share(w, at, a).map(|s| (s, false)));
                    at = a;
                }
                parts.extend(share(w, at, b).map(|s| (s, true)));
                at = b;
            }
            if at == 0.0 {
                parts.push((*w, false));
            } else if (1.0 - at) * w.length() > RING_GAP {
                parts.extend(share(w, at, 1.0).map(|s| (s, false)));
            }
        }
        let length = |of: &[(Seg2, bool)], ran: bool| of.iter().filter(|p| p.1 == ran).map(|p| p.0.length()).sum::<f64>();
        let (left, whole) = (length(&parts, false), lp.segs.iter().map(|s| s.length()).sum::<f64>());
        if left <= TOL {
            continue;
        }
        // A closed loop is started after its longest stretch of wall run along already.
        if lp.closed {
            let n = parts.len();
            let mut longest = (0.0, 0);
            for i in (0..n).filter(|&i| parts[i].1 && !parts[(i + n - 1) % n].1) {
                let len: f64 = (0..n).map(|k| &parts[(i + k) % n]).take_while(|p| p.1).map(|p| p.0.length()).sum();
                if len > longest.0 {
                    longest = (len, i);
                }
            }
            parts.rotate_left(longest.1);
        }
        let first = out.len();
        let mut open: Vec<Seg2> = Vec::new();
        let mut between: Vec<Seg2> = Vec::new();
        for (s, ran) in parts {
            if ran {
                between.push(s);
                continue;
            }
            if !open.is_empty() && between.iter().map(|b| b.length()).sum::<f64>() > near {
                out.push(Chain { segs: std::mem::take(&mut open), closed: false });
            }
            if !open.is_empty() {
                open.append(&mut between);
            }
            between.clear();
            open.push(s);
        }
        if !open.is_empty() {
            out.push(Chain { segs: open, closed: false });
        }
        // A bit no pass ran along that is too short to leave anything isn't gone back to.
        let mut at = 0;
        out.retain(|c| {
            at += 1;
            at <= first
                || c.segs.iter().map(|s| s.length()).sum::<f64>() > RING_LEAST && !(lp.closed && left_between(&c.segs, 0.5 * near) <= RING_STANDS)
        });
        // The wall passed over is still linked past, at the link feed.
        let run: f64 = out[first..].iter().flat_map(|c| &c.segs).map(|s| s.length()).sum();
        let saved = (whole - run) * (1.0 - 1.0 / LINK_FEED_TIMES);
        if saved < RING_STRETCH * near * (out.len() - first) as f64 {
            out.truncate(first);
            out.push(lp);
        }
    }
    Ok(out)
}

/// What leading onto and off one more stretch of wall costs, as a length of cutting in tool
/// diameters: measured between 1.4 (outside a block) and 4.4 (the corners of a pocket).
const RING_STRETCH: f64 = 2.5;

/// A gap in the wall the passes ran along no longer than this is none, in mm.
const RING_GAP: f64 = 1e-3;

/// The longest bit of wall (mm) [`ring_left`] leaves out between two stretches passes ran along:
/// on a flat wall it stands under a millionth of an inch, in a corner less than a thousandth.
const RING_LEAST: f64 = 0.02;

/// The most (mm) of the wall that may stand where [`ring_left`] leaves out a longer bit: a ten thousandth
/// of an inch.
const RING_STANDS: f64 = 0.0025;

/// The most stock (mm) a tool of radius `r` leaves at the wall when it stands at both ends of the short
/// `segs` and doesn't run along them: how far they stray from the straight line between their ends, and
/// how deep the round tool is there half way along it.
fn left_between(segs: &[Seg2], r: f64) -> f64 {
    let (Some(a), Some(b)) = (segs.first().map(|s| s.start()), segs.last().map(|s| s.end())) else { return 0.0 };
    let across = a.distance(b);
    let long: f64 = segs.iter().map(|s| s.length()).sum();
    if long > 0.1 * r || segs.len() > 64 {
        return f64::INFINITY;
    }
    let chord = Seg2::Line { a, b };
    let off = |p: Vec2| if across > TOL { chord.distance_to(p) } else { a.distance(p) };
    let strays = segs.iter().flat_map(|s| [0.5, 1.0].map(|t| s.point_at(t))).map(off).fold(0.0, f64::max);
    strays + long * long / (8.0 * r)
}

/// The share of `s` from `a` to `b` (0 to 1 along it).
fn share(s: &Seg2, a: f64, b: f64) -> Option<Seg2> {
    if a <= 0.0 && b >= 1.0 {
        return Some(*s);
    }
    match *s {
        Seg2::Line { a: p, b: q } => Some(Seg2::Line { a: p + (q - p) * a, b: p + (q - p) * b }),
        Seg2::Arc { center, radius, start, sweep } => Some(Seg2::Arc { center, radius, start: start + sweep * a, sweep: sweep * (b - a) }),
        _ => None,
    }
}

/// A box round `s`. An arc of up to half a turn stays within its height off the line between its
/// ends: the box of its whole circle would take in half the part where a fitted edge is flat.
fn run_box(s: &Seg2) -> [f64; 4] {
    let (p, q) = (s.start(), s.end());
    let (at, off) = match *s {
        Seg2::Arc { center, radius, sweep, .. } if sweep.abs() > std::f64::consts::PI => ([center, center], radius),
        Seg2::Arc { .. } => ([p, q], s.mid().dist((p + q) * 0.5)),
        _ => ([p, q], 0.0),
    };
    let [a, b] = at;
    [a.x.min(b.x) - off, a.y.min(b.y) - off, a.x.max(b.x) + off, a.y.max(b.y) + off]
}

/// The shares of `w` (0 to 1 along it, in order, none touching) that a segment of `ran` lies on.
fn shares_run(w: &Seg2, ran: &[(Seg2, [f64; 4])]) -> Vec<(f64, f64)> {
    let len = w.length();
    let near = run_box(w);
    let apart = |b: &[f64; 4]| b[0] > near[2] + 1e-6 || b[2] < near[0] - 1e-6 || b[1] > near[3] + 1e-6 || b[3] < near[1] - 1e-6;
    let along = |p: Vec2| -> Option<f64> {
        if w.distance_to(p) > 1e-6 {
            return None;
        }
        match *w {
            Seg2::Line { a, b } => Some(((p - a).dot(b - a) / (b - a).dot(b - a)).clamp(0.0, 1.0)),
            Seg2::Arc { center, start, sweep, .. } => {
                if p.dist(w.start()) <= 1e-6 {
                    return Some(0.0);
                }
                if p.dist(w.end()) <= 1e-6 {
                    return Some(1.0);
                }
                arc_param(p - center, start, sweep)
            }
            _ => None,
        }
    };
    let mut on: Vec<(f64, f64)> = Vec::new();
    for (s, _) in ran.iter().filter(|(_, b)| !apart(b)) {
        // What they share starts and ends at an end of one or the other: a pass can run on past
        // the wall's end, where the wall was cut off at the stock's edge (every wall of a casting
        // was run twice for it, 2026-12-24).
        let on_pass = |p: Vec2| s.distance_to(p) <= 1e-6;
        let mut ends: Vec<f64> = [s.start(), s.end()].into_iter().filter_map(along).collect();
        ends.extend(on_pass(w.start()).then_some(0.0));
        ends.extend(on_pass(w.end()).then_some(1.0));
        ends.sort_by(f64::total_cmp);
        on.extend(ends.windows(2).map(|e| (e[0], e[1])).filter(|(a, b)| b > a && on_pass(w.point_at((a + b) / 2.0))));
    }
    on.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, b) in on {
        match out.last_mut() {
            Some(l) if (a - l.1) * len <= RING_GAP => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The smallest piece of air a tool comes down into, as a multiple of the tool radius squared:
/// a sliver smaller than this is left to the helix.
pub(crate) const AIR_MIN_AREA: f64 = 0.05;

/// Where the tool comes down into `seed` (air beside the stock, as a tool-centre region): the
/// deepest point of its largest piece, so the plunge stands as far off everything as the air
/// allows. `None` when no point inside it is found.
fn air_entry(seed: &[Region2], r: f64, stop: Stop) -> Result<Option<Vec2>, ToolpathError> {
    let Some(biggest) = seed.iter().max_by(|a, b| area_of(a).total_cmp(&area_of(b))) else { return Ok(None) };
    Ok(deepest_point(biggest, r, stop)?.into_iter().find(|&(_, depth)| depth > 0.0).map(|(c, _)| c))
}

/// How deep in the air a tool still comes down, as a share of the deepest there ([`nearer_way_down`]).
const NEARER_DEPTH: f64 = 0.7;

/// Where in `air` the tool of `p` had better come down than at its deepest point: as near the start
/// of its first pass as leaves it [`NEARER_DEPTH`] as deep. The deepest point of a long strip of air
/// can be at its far end, and the tool fed back along it at every level (80 mm beside an 80 mm
/// step, 2026-12-24). `None`: no such place, or `p` is not entered from the air.
fn nearer_way_down(p: &Piece, air: &[Region2], r: f64) -> Option<Vec2> {
    let to = p.fronts.iter().flat_map(|f| &f.chains).chain(&p.ring).find_map(|c| c.segs.first())?.start();
    let (places, segs, deep) = air.iter().find_map(|g| {
        let (places, segs) = (crate::place::Places::new(g), boundary_segs(std::slice::from_ref(g)));
        let deep = depth_in(&places, &segs, p.centre);
        (deep > 0.0).then_some((places, segs, deep))
    })?;
    const ROUND: usize = 24;
    let step = r / 2.0;
    let rings = ((p.centre.dist(to) / step).floor().min(1e3) as usize).saturating_sub(1);
    let ring = |k: usize| {
        (0..if k == 0 { 1 } else { ROUND }).map(move |i| to + Vec2::from_angle(std::f64::consts::TAU * i as f64 / ROUND as f64) * (k as f64 * step))
    };
    (0..rings).flat_map(ring).find(|&q| depth_in(&places, &segs, q) >= NEARER_DEPTH * deep)
}

/// Has `p`, entered from the air, come down where the whole tool is clear: in `land`.
fn land_in<K: Regions>(kernel: &K, p: &mut Piece, land: &[Region2], r: f64, stop: Stop) -> Result<(), ToolpathError> {
    let Some(seed) = p.seed.as_deref() else { return Ok(()) };
    let clear = crate::remaining::meet(kernel, seed, land)?;
    if let Some(at) = air_entry(&clear, r, stop)? {
        p.centre = at;
        if let Some(nearer) = nearer_way_down(p, &clear, r) {
            p.centre = nearer;
        }
    }
    p.land = Some(clear);
    Ok(())
}

/// The most grid points [`deepest_point`] measures.
const DEPTH_GRID_MOST: f64 = 200_000.0;

/// How deep `p` lies in `piece`: its distance to the nearest boundary piece, exactly, or a
/// negative number outside the piece.
fn depth_in(piece: &crate::place::Places<'_>, segs: &[Seg2], p: Vec2) -> f64 {
    if piece.around(p) == 0 {
        return -1.0;
    }
    segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min)
}

/// Helix centres deep inside `piece`, best first, each with its exact depth (distance to the
/// boundary): the middle of the deepest stretch, then the deepest point itself. The depth is
/// sampled on a grid over the piece (128 cells along its longer side, at least 16 across its
/// narrower one) and the best grid points are climbed to their local deepest; the deepest stretch
/// is the grid points within a cell of the deepest, and its middle their mean (kept if it lies
/// that deep too). Only exact distances decide whether a helix fits; the grid only finds where to
/// look. It replaces a search by repeated kernel erosions of the piece, which took a few seconds
/// on a big open level and gave much the same point (the centroid of the deepest erosion).
fn deepest_point(piece: &Region2, r: f64, stop: Stop) -> Result<Vec<(Vec2, f64)>, ToolpathError> {
    let segs: Vec<Seg2> = piece.loops().flat_map(|l| l.segs.iter().copied()).collect();
    let places = crate::place::Places::new(piece);
    let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
    for s in &piece.outer.segs {
        let n = 16;
        for j in 0..=n {
            let p = s.point_at(j as f64 / n as f64);
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
    }
    let size = hi - lo;
    if !(size.x > 0.0 && size.y > 0.0 && size.x.is_finite() && size.y.is_finite()) {
        return Ok(Vec::new());
    }
    let cell = (size.x.max(size.y) / 128.0).min(size.x.min(size.y) / 16.0).max((size.x * size.y / DEPTH_GRID_MOST).sqrt());
    let (nx, ny) = ((size.x / cell).ceil() as usize, (size.y / cell).ceil() as usize);
    let mut grid: Vec<(Vec2, f64)> = Vec::with_capacity(nx * ny);
    for i in 0..nx {
        stop.check()?;
        for j in 0..ny {
            let p = lo + Vec2::new((i as f64 + 0.5) * cell, (j as f64 + 0.5) * cell);
            let d = depth_in(&places, &segs, p);
            if d > 0.0 {
                grid.push((p, d));
            }
        }
    }
    if grid.is_empty() {
        return Ok(Vec::new());
    }
    grid.sort_by(|a, b| b.1.total_cmp(&a.1));
    // Climbed: from each of the best few, step to a deeper neighbour while there is one, the step
    // halved down to a ten-thousandth of the tool radius.
    let climb = |(mut p, mut d): (Vec2, f64)| {
        let mut step = cell;
        while step > 1e-4 * r.max(TOL) {
            let mut moved = false;
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                let q = p + Vec2::new(dx, dy) * step;
                let e = depth_in(&places, &segs, q);
                if e > d {
                    (p, d, moved) = (q, e, true);
                    break;
                }
            }
            if !moved {
                step /= 2.0;
            }
        }
        (p, d)
    };
    let best = grid.iter().take(8).map(|&g| climb(g)).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or(grid[0]);
    let top = grid[0].1;
    let deep: Vec<Vec2> = grid.iter().take_while(|g| g.1 >= top - cell).map(|g| g.0).collect();
    let mid = deep.iter().fold(Vec2::new(0.0, 0.0), |acc, &p| acc + p) * (1.0 / deep.len().max(1) as f64);
    let mut out = Vec::with_capacity(2);
    let mid_depth = depth_in(&places, &segs, mid);
    if mid_depth >= top - cell {
        out.push((mid, mid_depth));
    }
    out.push(best);
    Ok(out)
}

/// The parts of `next`'s boundary that are not boundary of `prev`, as chains: a loop with no
/// such part is a closed chain; otherwise each run of new segments between two old ones.
fn new_chains<K: Regions>(kernel: &K, next: &[Region2], prev: &[Region2]) -> Result<Vec<Chain>, ToolpathError> {
    let corners: Vec<Vec2> = prev.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter().map(|s| s.start())).collect();
    let old_places: Vec<crate::place::Places<'_>> = prev.iter().map(crate::place::Places::new).collect();
    let mut out = Vec::new();
    for region in next {
        for lp in region.loops() {
            let mut pieces: Vec<(Seg2, bool)> = Vec::new();
            for s in &lp.segs {
                for part in split_at_points(s, &corners) {
                    let mut old = false;
                    for p in &old_places {
                        old |= p.on_side(kernel, part.mid())?;
                    }
                    pieces.push((part, !old));
                }
            }
            if pieces.iter().all(|p| p.1) {
                let segs = pieces.into_iter().map(|p| p.0).collect::<Vec<_>>();
                if crate::geom2::length(&segs) >= MIN_CHAIN {
                    out.push(Chain { segs, closed: true });
                }
                continue;
            }
            // Start just after an old piece, so every run of new pieces is whole.
            let Some(first_old) = pieces.iter().position(|p| !p.1) else { continue };
            let n = pieces.len();
            let mut run: Vec<Seg2> = Vec::new();
            for k in 1..=n {
                let (s, new) = pieces[(first_old + k) % n];
                if new {
                    run.push(s);
                } else if !run.is_empty() {
                    let segs = std::mem::take(&mut run);
                    if crate::geom2::length(&segs) >= MIN_CHAIN {
                        out.push(Chain { segs, closed: false });
                    }
                }
            }
        }
    }
    Ok(out)
}

/// `s` split at every point of `points` that lies on it (within the boolean tolerance), not at
/// its ends.
pub(crate) fn split_at_points(s: &Seg2, points: &[Vec2]) -> Vec<Seg2> {
    let len = s.length();
    if len <= TOL {
        return vec![*s];
    }
    let b = s.bounds();
    let off = 2.0 * BOOLEAN_TOLERANCE;
    let mut ts: Vec<f64> = points
        .iter()
        .filter(|p| p.x >= b.min.x - off && p.x <= b.max.x + off && p.y >= b.min.y - off && p.y <= b.max.y + off)
        .filter_map(|&p| {
            let t = s.closest_param(p);
            (s.point_at(t).dist(p) <= BOOLEAN_TOLERANCE && t * len > 1e-6 && (1.0 - t) * len > 1e-6).then_some(t)
        })
        .collect();
    if ts.is_empty() {
        return vec![*s];
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|a, b| (*a - *b) * len < 1e-6);
    let mut out = Vec::with_capacity(ts.len() + 1);
    let mut t0 = 0.0;
    for t in ts.into_iter().chain(std::iter::once(1.0)) {
        out.push(s.part(t0, t));
        t0 = t;
    }
    out
}

/// `chains` in cutting order from `pos`, nearest start next; a closed loop is restarted at its
/// point nearest the tool. Leaves `pos` at the last chain's end.
fn order(mut chains: Vec<Chain>, pos: &mut Vec2) -> Vec<Chain> {
    let mut out = Vec::with_capacity(chains.len());
    while !chains.is_empty() {
        let mut best = (0, f64::INFINITY, 0, 0.0);
        for (i, c) in chains.iter().enumerate() {
            if c.closed {
                for (j, s) in c.segs.iter().enumerate() {
                    let t = s.closest_param(*pos);
                    let d = s.point_at(t).dist(*pos);
                    if d < best.1 {
                        best = (i, d, j, t);
                    }
                }
            } else if let Some(s) = c.segs.first() {
                let d = s.start().dist(*pos);
                if d < best.1 {
                    best = (i, d, 0, 0.0);
                }
            }
        }
        let mut c = chains.swap_remove(best.0);
        if c.closed {
            c.segs = restart_loop(&Loop2 { segs: c.segs }, best.2, best.3);
        }
        c.segs = split_full_circles(c.segs);
        if let Some(e) = c.segs.last() {
            *pos = e.end();
        }
        out.push(c);
    }
    out
}

/// 2D adaptive clearing of `regions` (floors, islands as holes) at radial width of cut `ae` (the
/// operation's `optimal_load`, mm), every depth level in full. With a ramp angle, a set
/// `passes.helix_diameter` (the hole the entry cuts) is the helix used, refused when it doesn't
/// fit; without one the entry plunges and the helix diameter is not read.
///
/// Everything that can be cut safely is cut; the rest is named in the findings (George,
/// 2026-12-05): a piece with no room for the helix and floor the fronts could not reach are left
/// uncut, and corners and stretches where the engagement is over `acos(1 - ae / r)` are cut and
/// named (see [`findings`]). Refused only when nothing can be made.
pub fn adaptive<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    ae: f64,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    adaptive_with(kernel, regions, cutter, passes, ae, feeds, FrontStyle::default(), stop)
}

/// [`adaptive`] with the fronts' style chosen ([`FrontStyle`]).
#[allow(clippy::too_many_arguments)]
pub fn adaptive_with<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    ae: f64,
    feeds: &Feeds,
    style: FrontStyle,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    if style == FrontStyle::Steered {
        return crate::rest::adaptive_levels(kernel, regions, cutter, passes, ae, feeds, style, None, None, None, stop);
    }
    check_passes(passes)?;
    let helix = match (passes.ramp_angle, passes.helix_diameter) {
        (Some(_), Some(d)) => Some((d - 2.0 * cutter.radius) / 2.0),
        _ => None,
    };
    let plunge = passes.ramp_angle.is_none();
    let plan = plan_entering(kernel, regions, cutter, passes.radial_stock_to_leave, ae, helix, style, plunge, stop)?;
    let levels = depth_levels(passes)?;
    cut_plan_spread(kernel, plan, regions, cutter, passes, &levels, ae, feeds, stop, spreader())
}

/// The moves that cut `plan` at each of `levels` (from `passes.top` down), and its findings at
/// the lowest, with the engagement measured against `material`; each piece's engagement
/// measured as a job of `spread` when given (they are independent).
#[allow(clippy::too_many_arguments)]
/// One pass in cutting order: front `k`'s chain `c`, its links in `areas[area]` (floor cut by the
/// time it is cut), routed links through `areas[before]` (floor cut before its front reached it).
#[derive(Clone, Copy, Debug)]
struct Step {
    k: usize,
    c: usize,
    area: usize,
    before: usize,
    /// Whether stock an earlier front was to take still stands within the tool's reach.
    stands: bool,
}

/// The order the passes of `piece` are cut in, with the floor cut by each (George 2026-12-16, "cut
/// like Fusion"): once the uncut stock splits into separate areas, each is cut to the end before
/// the next, its passes one after another with short links back across its own cut floor, not
/// front by front across the whole piece. The fronts' order inside one area is kept, so each pass
/// still meets only the stock its front was planned for. A kernel refusal, a piece that never
/// splits, or one blended ([`FrontStyle::Blend`], whose band's links have their own area), keeps
/// the plain front-by-front order.
fn pass_order<K: Regions>(kernel: &K, piece: &Piece, r: f64, stop: Stop) -> Result<(Vec<Step>, Vec<Vec<Region2>>), ToolpathError> {
    let plain = || {
        let mut areas = vec![piece.first_swept()];
        areas.extend(piece.fronts.iter().map(|f| f.link_area().to_vec()));
        let steps = piece
            .fronts
            .iter()
            .enumerate()
            .flat_map(|(k, f)| (0..f.chains.len()).map(move |c| Step { k, c, area: k + 1, before: k, stands: false }))
            .collect();
        (steps, areas)
    };
    if piece.blended || piece.fronts.len() < 2 || piece.fronts.iter().any(|f| f.links.is_some()) {
        return Ok(plain());
    }
    match split_order(kernel, piece, r, stop) {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Ok(plain()),
        Err(ToolpathError::Cancelled) => Err(ToolpathError::Cancelled),
        Err(_) => Ok(plain()),
    }
}

/// [`pass_order`] by the bands the fronts cut: each band (the floor one front adds, split where
/// walls or islands part it) is cut once the bands of the front before that it touches are cut,
/// so one side of an island runs ahead of the other instead of the tool crossing between them
/// every pass, and an area the stock splits into is cut to the end before the next. The next
/// band is the nearest ready one. `None` where it changes nothing or a pass can't be placed.
fn split_order<K: Regions>(kernel: &K, piece: &Piece, r: f64, stop: Stop) -> Result<Option<(Vec<Step>, Vec<Vec<Region2>>)>, ToolpathError> {
    let swept = |k: usize| -> Vec<Region2> { if k == 0 { piece.first_swept() } else { piece.fronts[k - 1].region.clone() } };
    let inside =
        |region: &Region2, p: Vec2| -> Result<bool, ToolpathError> { Ok(crate::place::place_of(kernel, region, p)? != RegionPlace::Outside) };
    let n = piece.fronts.len();
    // bands[k]: the floor front k adds, in its separate parts; member[k][c]: chain c's part.
    let mut bands: Vec<Vec<Region2>> = Vec::with_capacity(n);
    let mut member: Vec<Vec<usize>> = Vec::with_capacity(n);
    let mut parted = false;
    for (k, front) in piece.fronts.iter().enumerate() {
        stop.check()?;
        let band = cut(kernel, &front.region, &swept(k))?;
        let mut of = Vec::with_capacity(front.chains.len());
        for chain in &front.chains {
            if band.len() <= 1 {
                of.push(0);
                continue;
            }
            let Some(p) = chain.segs.get(chain.segs.len() / 2).map(|s| s.mid()) else { return Ok(None) };
            let mut at = None;
            for (j, b) in band.iter().enumerate() {
                if inside(b, p)? {
                    at = Some(j);
                    break;
                }
            }
            let Some(j) = at else { return Ok(None) };
            of.push(j);
        }
        parted |= band.len() > 1;
        bands.push(band);
        member.push(of);
    }
    if !parted {
        return Ok(None);
    }
    // needs[k][j]: the parts of front k - 1's band that part j of front k's touches (they meet
    // along front k - 1's chains).
    let mut needs: Vec<Vec<Vec<usize>>> = vec![vec![Vec::new(); bands[0].len()]];
    for k in 1..n {
        let mut of = vec![Vec::new(); bands[k].len()];
        for (j, b) in bands[k].iter().enumerate() {
            for i in 0..bands[k - 1].len() {
                let touch = if bands[k].len() == 1 || bands[k - 1].len() == 1 {
                    // One part either side: they touch wherever a chain of front k - 1 runs
                    // (always, unless that front had no chains).
                    true
                } else {
                    let mut t = false;
                    'chains: for (c, chain) in piece.fronts[k - 1].chains.iter().enumerate() {
                        if member[k - 1][c] != i {
                            continue;
                        }
                        let m = chain.segs.len();
                        for q in 0..m.min(6) {
                            let p = chain.segs[q * m / m.min(6)].mid();
                            if inside(b, p)? {
                                t = true;
                                break 'chains;
                            }
                        }
                    }
                    t
                };
                // A pass of this part that starts or ends on that part's floor (an open pass
                // starts on floor cut before it) needs it too.
                let ends = !touch
                    && bands[k - 1].len() > 1
                    && piece.fronts[k].chains.iter().zip(&member[k]).filter(|(_, m)| **m == j).any(|(ch, _)| {
                        [ch.segs.first().map(|s| s.start()), ch.segs.last().map(|s| s.end())]
                            .into_iter()
                            .flatten()
                            .any(|p| inside(&bands[k - 1][i], p).unwrap_or(true))
                    });
                if touch || ends {
                    of[j].push(i);
                }
            }
            // A crumb of a part beside none of them as sampled: after the one nearest it, not before
            // any floor by it is cut, where the tool went straight down into the stock for it.
            if of[j].is_empty() {
                let from = b.outer.segs.first().map(|s| s.start());
                let off = |i: &usize| from.and_then(|p| Some(crate::link::nearest_inside(&bands[k - 1][*i..=*i], p)?.dist(p))).unwrap_or(f64::INFINITY);
                of[j].extend((0..bands[k - 1].len()).min_by(|a, b| off(a).total_cmp(&off(b))));
            }
        }
        needs.push(of);
    }
    // The floor cut so far: grown by each part as it is done.
    let mut floor: Vec<Region2> = piece.first_swept();
    let mut done: Vec<Vec<bool>> = bands.iter().map(|b| vec![false; b.len()]).collect();
    // Below `low` every front is cut whole.
    let mut low = 0usize;
    let mut areas: Vec<Vec<Region2>> = vec![piece.first_swept()];
    let mut so_far = 0usize;
    let mut steps = Vec::new();
    let mut pos = piece.helix_start();
    let total: usize = bands.iter().map(Vec::len).sum();
    for _ in 0..total {
        stop.check()?;
        // The nearest ready part.
        let mut best: Option<(usize, usize, f64)> = None;
        for k in low..n {
            if k > low + 1 && done[k - 1].iter().all(|d| !d) {
                break;
            }
            for j in 0..bands[k].len() {
                if done[k][j] || (k > 0 && needs[k][j].iter().any(|&i| !done[k - 1][i])) {
                    continue;
                }
                let d = piece.fronts[k]
                    .chains
                    .iter()
                    .zip(&member[k])
                    .filter(|(_, m)| **m == j)
                    .filter_map(|(ch, _)| ch.segs.first().map(|s| s.start().dist(pos)))
                    .fold(f64::INFINITY, f64::min);
                if best.is_none_or(|b| d < b.2) {
                    best = Some((k, j, d));
                }
            }
        }
        let Some((k, j, _)) = best else { return Ok(None) };
        done[k][j] = true;
        while low < n && done[low].iter().all(|d| *d) {
            low += 1;
        }
        let mut mine: Vec<usize> = (0..piece.fronts[k].chains.len()).filter(|c| member[k][*c] == j).collect();
        let mut order = Vec::with_capacity(mine.len());
        while !mine.is_empty() {
            let (i, _) = mine
                .iter()
                .enumerate()
                .map(|(i, c)| (i, piece.fronts[k].chains[*c].segs.first().map_or(f64::INFINITY, |s| s.start().dist(pos))))
                .fold((0, f64::INFINITY), |b, x| if x.1 < b.1 { x } else { b });
            let c = mine.swap_remove(i);
            if let Some(e) = piece.fronts[k].chains[c].segs.last() {
                pos = e.end();
            }
            order.push(c);
        }
        // Every front below `low` whole and nothing beyond: that front's own region.
        let ahead = (low..n).any(|f| done[f].iter().any(|d| *d));
        floor = if !ahead && low > 0 {
            piece.fronts[low - 1].link_area().to_vec()
        } else {
            let part = std::slice::from_ref(&bands[k][j]);
            match crate::dilate::beside(&floor, part) {
                Some(one) => one,
                None => crate::remaining::combine(kernel, &floor, part, BoolOp::Union)?,
            }
        };
        areas.push(floor.clone());
        let area = areas.len() - 1;
        for c in order {
            let mut stands = false;
            for f in low..k {
                for (i, band) in bands[f].iter().enumerate() {
                    if !stands && !done[f][i] {
                        stop.check()?;
                        stands = within(&piece.fronts[k].chains[c].segs, band, 2.0 * r);
                    }
                }
            }
            steps.push(Step { k, c, area, before: so_far, stands });
        }
        so_far = area;
    }
    if steps.len() != piece.fronts.iter().map(|f| f.chains.len()).sum::<usize>() {
        return Ok(None);
    }
    Ok(Some((steps, areas)))
}

/// Whether `segs` come within `reach` of the edge of `region`, to within a quarter of it.
fn within(segs: &[Seg2], region: &Region2, reach: f64) -> bool {
    let reach = 1.25 * reach;
    let boxed = |s: &Seg2| match s {
        Seg2::Arc { center, radius, .. } => (*center - Vec2::new(*radius, *radius), *center + Vec2::new(*radius, *radius)),
        _ => {
            let (a, b) = (s.start(), s.end());
            (Vec2::new(a.x.min(b.x), a.y.min(b.y)), Vec2::new(a.x.max(b.x), a.y.max(b.y)))
        }
    };
    let edges: Vec<(&Seg2, (Vec2, Vec2))> = region.loops().flat_map(|lp| &lp.segs).map(|e| (e, boxed(e))).collect();
    segs.iter().any(|s| {
        let (lo, hi) = boxed(s);
        edges.iter().any(|(e, (a, b))| {
            let near = a.x - hi.x < reach && lo.x - b.x < reach && a.y - hi.y < reach && lo.y - b.y < reach;
            near && {
                let n = (s.length() / (0.25 * reach)).ceil().clamp(1.0, 4096.0) as usize;
                (0..=n).any(|q| e.distance_to(s.point_at(q as f64 / n as f64)) < reach)
            }
        })
    })
}

/// [`measure`]'s `samples` of `piece` put right for the order its passes are cut in: it takes each
/// front with the whole one before it cut, but where passes from two sides meet, one side runs
/// ahead and the stock the other is to take still stands in front of the tool. It was taken for a
/// light cut and bitten, .667 in wide for a .15 in load, at the light cut's feed (2026-12-23). Such
/// passes ([`Step::stands`]) are measured again against the floor cut by then.
#[allow(clippy::too_many_arguments)]
fn measure_where_stock_stands<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    piece: &Piece,
    samples: &mut [Sample],
    steps: &[Step],
    areas: &[Vec<Region2>],
    r: f64,
    stop: Stop,
    spread: Option<Spread<'_>>,
) -> Result<(), ToolpathError> {
    let again: Vec<&Step> = steps.iter().filter(|s| s.stands).collect();
    let laid = Laid::new(floor, r);
    let job = |i: usize| -> Result<Vec<Sample>, ToolpathError> {
        let Some(step) = again.get(i) else { return Err(ToolpathError::NoGeometry) };
        let chain = piece.fronts.get(step.k).and_then(|f| f.chains.get(step.c));
        let (Some(chain), Some(before)) = (chain, areas.get(step.before)) else { return Err(ToolpathError::NoGeometry) };
        measure_front(kernel, &laid, before, step.k, std::slice::from_ref(chain), r, sample_spacing(r), stop)
    };
    for (step, made) in again.iter().zip(spread_jobs(again.len(), spread, &job)) {
        let mine = samples.iter_mut().filter(|s| s.front == step.k && s.chain == step.c);
        for (old, new) in mine.zip(made?) {
            old.angle = old.angle.max(new.angle);
        }
    }
    Ok(())
}

pub use solidcraft_cam_surface::hop::{LIFT_RAPID, LINK_FEED_MOST, LINK_FEED_TIMES, link_feed};

/// The longest link worth staying down for instead of a lift `drop` above the floor and back,
/// the link at `feeds.cutting`: a lift rapids up and across `d` at [`LIFT_RAPID`] and feeds back
/// down at the plunge feed. At least [`STAY_DOWN_DIAMETERS`] tool diameters (radius `r`).
fn stay_down_reach(d: f64, drop: f64, feeds: &Feeds, r: f64) -> f64 {
    let lift = if drop > 0.0 && feeds.plunge > 0.0 { drop / feeds.plunge + (drop + d) / LIFT_RAPID } else { 0.0 };
    (feeds.cutting * lift).max(r * 2.0 * STAY_DOWN_DIAMETERS)
}

/// When a part of a level's clearing starts, if stage times are on (see
/// [`solidcraft_cam_surface::stage_times`]).
fn slow_start() -> Option<std::time::Instant> {
    solidcraft_cam_surface::stage_times::on().then(std::time::Instant::now)
}

/// Prints what a level's clearing spent its time on, where that was slow.
fn slow_end(began: Option<std::time::Instant>, what: &str) {
    if let Some(secs) = began.map(|t| t.elapsed().as_secs_f64()).filter(|s| *s >= crate::rough3d::SLOW_STAGE) {
        solidcraft_cam_surface::stage_times::print(&format!("3D adaptive: slow: {what}"), secs);
    }
}

fn cut_plan_spread<K: Regions>(
    kernel: &K,
    plan: Plan,
    material: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    levels: &[f64],
    ae: f64,
    feeds: &Feeds,
    stop: Stop,
    spread: Option<Spread<'_>>,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let worked = worked_out(kernel, plan, material, cutter, ae, stop, spread)?;
    cut_worked(kernel, &worked, cutter, passes, levels, ae, feeds, stop)
}

/// A plan with everything read off it that no height changes: heights whose area, stock and air are
/// the same share one ([`Kept`]).
struct Worked {
    plan: Plan,
    /// The stock standing before it.
    material: Vec<Region2>,
    /// Per piece, the load along its passes ([`measure_spread`]).
    measured: Vec<Vec<Sample>>,
    /// Per piece, [`pass_order`].
    orders: Vec<PassOrder>,
    /// Per piece, which stretches of its last lap ([`Piece::ring`]) run clear of the stock.
    beside: Vec<Vec<bool>>,
    /// What the plan could not do ([`findings_of`]), at height 0.
    found: Vec<Finding>,
}

/// The order of a piece's passes, with the floor cut by each ([`pass_order`]).
type PassOrder = (Vec<Step>, Vec<Vec<Region2>>);

/// Everything [`cut_worked`] needs of `plan` over `material`.
fn worked_out<K: Regions>(
    kernel: &K,
    plan: Plan,
    material: &[Region2],
    cutter: Cutter,
    ae: f64,
    stop: Stop,
    spread: Option<Spread<'_>>,
) -> Result<Worked, ToolpathError> {
    let r = cutter.radius;
    let t = slow_start();
    let pieces = &plan.pieces;
    // No stock stands in the air the fronts did not grow from either.
    let open: Vec<Region2> = pieces.iter().flat_map(|p| p.open.iter().cloned()).collect();
    let less = if open.is_empty() {
        None
    } else {
        match grow(kernel, &open, r, stop).and_then(|g| cut(kernel, material, &g)) {
            Ok(less) => Some(less),
            Err(ToolpathError::Kernel(_)) => None,
            Err(e) => return Err(e),
        }
    };
    let material = less.as_deref().unwrap_or(material);
    // One piece: its fronts are measured at once instead (several pieces already fill the threads).
    let fronts_at_once = if pieces.len() == 1 { spread } else { None };
    let mut measured = spread_jobs(pieces.len(), spread, &|i| match pieces.get(i) {
        Some(p) => measure_spread(kernel, material, p, r, sample_spacing(r), stop, fronts_at_once),
        None => Err(ToolpathError::NoGeometry),
    })
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    slow_end(t, "clearing: measuring the load");
    let t = slow_start();
    let mut orders = spread_jobs(pieces.len(), spread, &|i| match pieces.get(i) {
        Some(p) => pass_order(kernel, p, r, stop),
        None => Err(ToolpathError::NoGeometry),
    })
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    slow_end(t, "clearing: order of the passes");
    let t = slow_start();
    for ((piece, samples), (steps, areas)) in pieces.iter().zip(&mut measured).zip(&orders) {
        measure_where_stock_stands(kernel, material, piece, samples, steps, areas, r, stop, spread)?;
    }
    slow_end(t, "clearing: measuring the load where stock stands");
    let t = slow_start();
    // Where the tool's center touches the stock, for the passes in from the air beside it.
    let touches = if pieces.iter().any(|p| p.seed.is_some()) {
        match grow(kernel, material, r, stop) {
            Ok(near) => Some(near),
            Err(ToolpathError::Kernel(_)) => None,
            Err(e) => return Err(e),
        }
    } else {
        None
    };
    let mut beside = Vec::with_capacity(pieces.len());
    for ((piece, samples), (steps, _)) in pieces.iter().zip(&measured).zip(&mut orders) {
        let touches = touches.as_deref().filter(|_| piece.seed.is_some());
        leave_out_idle(kernel, piece, touches, samples, steps, cutter, stop)?;
        // Bits of the last lap out past the round stock's edge were cut one by one, .02 in or less
        // each, with 40 in of links between them (Bill's round blank, 2026-12-24).
        beside.push(piece.ring.iter().map(|c| clear_of(kernel, c, touches, stop)).collect::<Result<Vec<_>, _>>()?);
    }
    slow_end(t, "clearing: passes that cut nothing");
    let t = slow_start();
    let found = grouped(findings_of(kernel, material, &plan, &measured, r, ae, 0.0, stop, spread)?);
    slow_end(t, "clearing: notes on the load");
    Ok(Worked { plan, material: material.to_vec(), measured, orders, beside, found })
}

/// Takes the passes that cut nothing out of `steps`. The fronts go on until the tool's center has
/// been everywhere, but the tool reaches its radius ahead of it: where they close in on a middle, or
/// on a hole cut before, the last radius of them ran round over floor already cut (nearly half the
/// inches of George's part 9 touched no metal, 2026-12-24). `samples` ([`measure`]) say which may;
/// each is left out only where nothing of the piece's own floor that the fronts before it leave,
/// less the air it is entered by, is within the tool's reach: never on the stock's word, which only
/// sets feeds ([`clear_level`]). A bull nose or a ball cuts the floor flat only within [`floor_reach`]
/// of its center, so its rounds go on as much farther. One the kernel can't tell of is cut.
///
/// So are the first passes in from the air, up to the first the tool touches the stock on (its
/// center in `touches`): the air stands off it by the stock to leave and a link's clearance more, so at a load
/// under that the whole first round ran beside the bar (3.3 in at the cutting feed, a sixth of the
/// time of the 3/8 rougher on George's part 8, 2026-12-24). The next one still takes no more than
/// its load. It is the stock the tool came down beside, so nothing more is taken on its word.
fn leave_out_idle<K: Regions>(
    kernel: &K,
    piece: &Piece,
    touches: Option<&[Region2]>,
    samples: &[Sample],
    steps: &mut Vec<Step>,
    cutter: Cutter,
    stop: Stop,
) -> Result<(), ToolpathError> {
    let (r, reach) = (cutter.radius, floor_reach(cutter.radius, cutter.corner));
    if piece.blended {
        return Ok(());
    }
    // The most of the tool in the stock along each pass.
    let mut most: std::collections::HashMap<(usize, usize), f64> = std::collections::HashMap::new();
    for s in samples {
        let m = most.entry((s.front, s.chain)).or_insert(0.0);
        *m = m.max(s.angle);
    }
    // What of the stock stands before a front, by the front: its passes come one after another.
    let mut standing: Option<(usize, Option<Vec<Region2>>)> = None;
    let mut kept = Vec::with_capacity(steps.len());
    for step in steps.iter() {
        stop.check()?;
        let light = !step.stands && most.get(&(step.k, step.c)).is_some_and(|m| *m <= IDLE_ANGLE);
        let chain = piece.fronts.get(step.k).and_then(|f| f.chains.get(step.c));
        let (true, Some(chain)) = (light, chain) else {
            kept.push(*step);
            continue;
        };
        if kept.is_empty() && clear_of(kernel, chain, touches, stop)? {
            continue;
        }
        if standing.as_ref().is_none_or(|(k, _)| *k != step.k) {
            let before = match step.k.checked_sub(1).and_then(|k| piece.fronts.get(k)) {
                Some(f) => f.region.clone(),
                None => piece.first_swept(),
            };
            let near = (|| {
                let mut left = cut(kernel, &grow(kernel, std::slice::from_ref(&piece.region), reach, stop)?, &grow(kernel, &before, reach, stop)?)?;
                if !piece.open.is_empty() && !left.is_empty() {
                    left = cut(kernel, &left, &grow(kernel, &piece.open, r, stop)?)?;
                }
                let left: Vec<Region2> = left.into_iter().filter(|g| area_of(g) > POST_LEAST || is_thread(g)).collect();
                if left.is_empty() { Ok(left) } else { grow(kernel, &left, r, stop) }
            })();
            let near = match near {
                Ok(near) => Some(near),
                Err(ToolpathError::Kernel(_)) => None,
                Err(e) => return Err(e),
            };
            standing = Some((step.k, near));
        }
        let idle = clear_of(kernel, chain, standing.as_ref().and_then(|(_, near)| near.as_deref()), stop)?;
        if !idle {
            kept.push(*step);
        }
    }
    *steps = kept;
    Ok(())
}

/// Whether `g`, however small, is a thread of stock and not a crumb of rounding, a hair wide: a ring
/// .0005 in farther out than the tool's radius left one standing in the middle, and the shank met it
/// levels down (Bill's clamp job, 2026-12-24).
fn is_thread(g: &Region2) -> bool {
    let round: f64 = g.loops().flat_map(|l| &l.segs).map(Seg2::length).sum();
    area_of(g) > THREAD_LEAST / 2.0 * round
}

/// The least width (mm) of a thread of stock ([`is_thread`]).
const THREAD_LEAST: f64 = 1e-3;

/// Whether the whole of `chain` runs outside `near`; not when `near` isn't known or the kernel can't
/// tell.
fn clear_of<K: Regions>(kernel: &K, chain: &Chain, near: Option<&[Region2]>, stop: Stop) -> Result<bool, ToolpathError> {
    match near {
        None => Ok(false),
        Some([]) => Ok(true),
        Some(near) => match crate::clip::runs(kernel, &chain.segs, chain.closed, &[(String::new(), near.to_vec())], stop) {
            Ok(runs) => Ok(runs.iter().all(|run| run.dropped.is_none())),
            Err(ToolpathError::Kernel(_)) => Ok(false),
            Err(e) => Err(e),
        },
    }
}

/// The most of the tool (radians) a pass may have in the stock where it is sampled and still be one
/// [`leave_out_idle`] looks at.
const IDLE_ANGLE: f64 = 0.05;

/// The moves of a worked-out plan at `levels`, from the top down, and its findings at the lowest.
#[allow(clippy::too_many_arguments)]
fn cut_worked<K: Regions>(
    kernel: &K,
    worked: &Worked,
    cutter: Cutter,
    passes: &Passes,
    levels: &[f64],
    ae: f64,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let Worked { plan, material, measured, orders, beside, found } = worked;
    let pieces = &plan.pieces;
    let t = slow_start();
    let limit = side_cut_angle(ae, cutter.radius);
    // A typed feed is run where nothing is cut whatever it is; one worked out hardly faster than the
    // cut leaves that to the light cuts.
    let clear = Some(feeds.link_feed() / feeds.cutting).filter(|clear| feeds.link.is_some() || *clear > FEED_UP_MAX);
    let slow: Vec<Vec<Vec<Vec<(f64, f64, f64)>>>> =
        pieces.iter().zip(measured).map(|(p, m)| slow_stretches(p, m, limit, clear, feeds.light_cuts)).collect();
    let none: Vec<(f64, f64, f64)> = Vec::new();
    let slow_of = |pi: usize, k: usize, c: usize| slow.get(pi).and_then(|p| p.get(k)).and_then(|f| f.get(c)).unwrap_or(&none);
    let mut path = Path::new(*feeds);
    // Links over floor already cut run faster than the cut (George 2026-12-22, beside Fusion).
    let link_feeds = Feeds { cutting: feeds.link_feed(), ..*feeds };
    let reach = |from: Option<[f64; 3]>, to: Vec2, z: f64| {
        let d = from.map_or(0.0, |p| Vec2::new(p[0], p[1]).dist(to));
        stay_down_reach(d, passes.retract_height - z, &link_feeds, cutter.radius)
    };
    let over = std::cell::RefCell::new(Vec::new());
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
        for (pi, piece) in pieces.iter().enumerate() {
            stop.check()?;
            // The helix comes down from the floor above, linked there inside the piece when the
            // tool is already at that height.
            let hs = piece.helix_start();
            if piece.seed.is_some() {
                // Entered from outside the stock: straight down in the air beside it, at the
                // plunge feed from the retract height (the whole column is air, see
                // `clear_level_air`). With no place in it clear of a wide shank, that feed all the way.
                if all_clear(kernel, piece, hs)? {
                    path.retract_and_land(hs, z, passes.retract_height, passes.clearance_height, link_feeds.cutting);
                } else {
                    path.retract_and_enter(hs, z, passes.retract_height, passes.clearance_height);
                }
            }
            let linked = piece.seed.is_none()
                && match path.pos() {
                    Some(q) if (q[2] - z_above).abs() <= TOL => link_inside(kernel, std::slice::from_ref(&piece.region), Vec2::new(q[0], q[1]), hs)?,
                    _ => false,
                };
            let far = reach(path.pos(), hs, z_above);
            if piece.seed.is_some() {
            } else if linked {
                // Over the floor of the level above, which this piece's region need not lie on:
                // at the cutting feed.
                path.tagged(solidcraft_cam_model::MoveRole::Link, |p| p.line(v3(hs, z_above), feeds.cutting));
            } else if !(piece.unreached.is_none()
                && stay_down_within(
                    kernel,
                    &mut path,
                    std::slice::from_ref(&piece.region),
                    None,
                    hs,
                    z_above,
                    passes,
                    &link_feeds,
                    far,
                    false,
                    None,
                )?)
            {
                enter_above(&mut path, hs, z_above, i > 0, passes, &link_feeds);
            }
            if piece.seed.is_none() {
                descend_on_loop(&mut path, &piece.helix_loop(), z_above, z, passes.ramp_angle, feeds, &[]);
                over_the_middle(&mut path, piece, z, floor_reach(cutter.radius, cutter.corner).max(HALF_LOAD * ae), feeds);
            }
            // Where the last chain ended at this level, and its direction there.
            let air: &[Region2] = piece.seed.as_deref().unwrap_or(&[]);
            let mut last_end: Option<(Vec2, Vec2)> = None;
            let mut last_back = false;
            // The passes run so far, for a way down onto one ([`pass_beside`]).
            let mut ran: Vec<Seg2> = Vec::new();
            if let Some((steps, areas)) = orders.get(pi) {
                // The stock as the passes written so far leave it, for what a link takes of it. The
                // floor cut before a front holds every pass before it, but not a blended piece's,
                // which says only where its links may run.
                let mut standing: Option<(usize, crate::bite::Standing<'_, K>)> = None;
                let mut written: Vec<Seg2> = Vec::new();
                for step in steps {
                    let (k, c) = (step.k, step.c);
                    let (Some(front), Some(cleared), Some(before)) = (piece.fronts.get(k), areas.get(step.area), areas.get(step.before)) else {
                        continue;
                    };
                    let Some(chain) = front.chains.get(c) else { continue };
                    let here = path.pos().filter(|p| (p[2] - z).abs() <= TOL).map(|p| Vec2::new(p[0], p[1]));
                    // A blended band's easing arcs and routed links' end legs keep to its front's
                    // region, wider than where its links may run.
                    let arcs_in: &[Region2] = if front.links.is_some() { &front.region } else { cleared };
                    // Cut the other way round only where the tool stays down and is eased into it, or
                    // steps to it clear of the stock: its start there is a step from floor already
                    // cut, not on it as a climbing pass's is, so the tool can't come down there nor
                    // step into it head on (Theo, 2026-12-23).
                    let mut back =
                        if feeds.both_ways && !piece.blended { turned_back(kernel, &piece.region, before, chain, here, ae)? } else { None };
                    if let Some(first) = back.as_ref().and_then(|b| b.segs.first()) {
                        let reached = match (here, last_end) {
                            (Some(h), Some((e, t))) if h.dist(e) <= TOL => {
                                let q = first.start();
                                let arcs = lead_arcs(kernel, arcs_in, air, e, t, q, first.start_tangent(), cutter.radius, [last_back, true])?;
                                match arcs.as_ref().and_then(|(out, into)| Some((out.last()?.end(), into.start()))) {
                                    Some((from, to)) => link_inside(kernel, cleared, from, to)?,
                                    None => link_inside(kernel, cleared, h, q)? && steps_clear(kernel, material, before, h, q, cutter.radius)?,
                                }
                            }
                            _ => false,
                        };
                        if !reached {
                            back = None;
                        }
                    }
                    let backs = [last_back, back.is_some()];
                    last_back = back.is_some();
                    let slow = slow_of(pi, k, c);
                    let slow_back = back.as_ref().map(|b| {
                        let total: f64 = b.segs.iter().map(|s| s.length()).sum();
                        slow.iter().rev().map(|&(from, to, f)| ((total - to).max(0.0), (total - from).max(0.0), f)).collect::<Vec<_>>()
                    });
                    let climbing = (chain, slow);
                    let (chain, slow) = (back.as_ref().unwrap_or(chain), slow_back.as_ref().unwrap_or(slow));
                    stop.check()?;
                    let slowed = &clear_on_swept(kernel, before, &chain.segs, slow, feeds.light_cuts)?;
                    // The pass without its short runs along the wall: see [`off_the_wall`].
                    let short = if piece.ring.is_empty() || chain.closed { None } else { off_the_wall(&piece.region, &chain.segs, WALL_RUN * ae) };
                    let ended: &[Seg2] = short.as_ref().map_or(&chain.segs, |s| s.ended.as_slice());
                    let Some(q) = chain.segs.first().map(|s| s.start()) else { continue };
                    let down = path.pos().is_some_and(|p| (p[2] - z).abs() <= TOL);
                    // Links run fast only over floor swept before this front (Verify Vera,
                    // 2026-12-22): this front's own region holds stock its other chains cut yet.
                    if standing.as_ref().is_none_or(|(b, _)| *b != step.before) {
                        standing = Some((step.before, crate::bite::Standing::new(kernel, material, before, &written, cutter.radius)));
                    }
                    let Some((_, stock)) = &mut standing else { continue };
                    let taken = |way: &[Seg2]| stock.along(way);
                    let bite = crate::bite::Bite::new(&taken, cutter.radius, ae, &over);
                    let split = crate::pocket::SweptSplit { swept: before, fast: link_feeds.cutting, cut: feeds.cutting, bite: Some(bite) };
                    // Taper (George 2026-12-16): from the end of the last chain the tool eases out
                    // of the cut on an arc into the floor just cleared, links, and eases into the
                    // next chain on an arc, both a quarter of the diameter, where both arcs lie in
                    // the front region; else straight as before.
                    let here0 = path.pos().map(|p| Vec2::new(p[0], p[1]));
                    let mut start_arc: Option<Seg2> = None;
                    // The straight bit out to the air before it, where the arc begins in the stock.
                    let mut rolled: Option<Seg2> = None;
                    // A pass that ends on an island's wall, the next starting on the same wall:
                    // round the island along its wall, over floor already cut, so the passes
                    // and links make rings round it (George 2026-12-16, "full rings round a
                    // boss", not passes chopped against it with links cut across).
                    let hug = match (here0, last_end) {
                        (Some(h), Some((e, _))) if down && back.is_none() && h.dist(e) <= TOL && !link_inside(kernel, cleared, h, q)? => {
                            match round_the_island(kernel, &piece.region, cleared, h, q, cutter.radius * 2.0 * STAY_DOWN_DIAMETERS)? {
                                Some(way) if bite.steps_in(&way)? => Some(way),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    // Started off the wall, eased onto the pass where it leaves the wall.
                    let mut started: Option<&OffTheWall> = None;
                    if hug.is_none()
                        && down
                        && let Some(sh) = short.as_ref().filter(|s| s.at_start > 0.0)
                        && let (Some(h), Some((e, t))) = (here0, last_end)
                        && h.dist(e) <= TOL
                        && let Some(first) = sh.both.first()
                        && let Some((out_arcs, in_arc)) =
                            lead_arcs(kernel, arcs_in, air, e, t, first.start(), first.start_tangent(), cutter.radius, backs)?
                        && let Some(end) = out_arcs.last().map(|a| a.end())
                        && link_inside(kernel, cleared, end, in_arc.start())?
                    {
                        lead_moves(kernel, &mut path, solidcraft_cam_model::MoveRole::LeadOut, &out_arcs, z, split)?;
                        start_arc = Some(in_arc);
                        started = Some(sh);
                    }
                    let mut segs: &[Seg2] = started.map_or(ended, |s| s.both.as_slice());
                    let kept: Vec<(f64, f64, f64)>;
                    let turned: (Vec<Seg2>, Vec<(f64, f64, f64)>);
                    let whole = slowed;
                    let mut slowed = match started {
                        Some(s) => {
                            kept = after_start(slowed, s.at_start, sample_spacing(cutter.radius));
                            &kept
                        }
                        None => slowed,
                    };
                    // Every piece, 2D and 3D Adaptive alike (George 2026-12-16).
                    if started.is_none()
                        && hug.is_none()
                        && down
                        && let (Some(h), Some((e, t))) = (here0, last_end)
                        && h.dist(e) <= TOL
                        && let Some(t1) = chain.segs.first().map(|s| s.start_tangent())
                        && let Some((out_arcs, in_arc)) = lead_arcs(kernel, arcs_in, air, e, t, q, t1, cutter.radius, backs)?
                    {
                        lead_moves(kernel, &mut path, solidcraft_cam_model::MoveRole::LeadOut, &out_arcs, z, split)?;
                        start_arc = Some(in_arc);
                    }
                    // The first pass in from the air rolls into the stock on an arc: fed straight at the
                    // wall and turned along it, the front of the tool took .28 for a load of .10 at a
                    // corner of an 8 x 5 in block (Bill, 2026-12-24).
                    if last_end.is_none()
                        && down
                        && piece.seed.is_some()
                        && let Some(h) = here0
                        && let Some(t1) = chain.segs.first().map(|s| s.start_tangent())
                        && let Some((straight, arc)) =
                            roll_in(kernel, std::slice::from_ref(&piece.region), cleared, h, (q, t1), cutter.radius, backs[1])?
                    {
                        (rolled, start_arc) = (straight, Some(arc));
                    }
                    let q = rolled.or(start_arc).map(|a| a.start()).unwrap_or(q);
                    let here = path.pos().map(|p| Vec2::new(p[0], p[1]));
                    let lead_in = |path: &mut Path| match start_arc {
                        Some(a) => {
                            let into: Vec<Seg2> = rolled.into_iter().chain([a]).collect();
                            lead_moves(kernel, path, solidcraft_cam_model::MoveRole::LeadIn, &into, z, split)
                        }
                        None => Ok(()),
                    };
                    let prev_end = last_end;
                    last_end = segs.last().map(|s| (s.end(), s.end_tangent()));
                    if let Some(way) = &hug {
                        // Round the island fast only where all of it lies on floor swept before.
                        let fast = if hug_swept(kernel, before, way)? { link_feeds.cutting } else { feeds.cutting };
                        let bites = if fast > feeds.cutting { Vec::new() } else { bite.slowed(way)? };
                        path.tagged(solidcraft_cam_model::MoveRole::Link, |p| {
                            if !bites.is_empty() {
                                p.segs_at_slowed(way, z, &bites);
                                return;
                            }
                            for seg in way {
                                p.seg(seg, z, z, fast);
                            }
                        });
                        path.segs_at_slowed(segs, z, slowed);
                    } else if let Some(h) = here
                        && down
                        && link_inside(kernel, cleared, h, q)?
                        && split.allows(h, &[q])?
                    {
                        crate::pocket::link_to(kernel, &mut path, split, q, z)?;
                        lead_in(&mut path)?;
                        path.segs_at_slowed(segs, z, slowed);
                    } else if down
                        && let far = reach(path.pos(), q, z)
                        && stay_down_within(
                            kernel,
                            &mut path,
                            before,
                            Some(arcs_in),
                            q,
                            z,
                            passes,
                            &link_feeds,
                            far,
                            front.links.is_some(),
                            Some(split),
                        )?
                    {
                        // Routed through the front before (all swept), its first and last legs
                        // inside this front's region as a straight link's are, when that beats
                        // a lift.
                        lead_in(&mut path)?;
                        path.segs_at_slowed(segs, z, slowed);
                    } else if down
                        && let Some(floor) = floor_beside(kernel, before, arcs_in, q, BESIDE_STEPOVERS * ae)?
                        && let far = reach(path.pos(), floor, z)
                        && stay_down_within(kernel, &mut path, before, None, floor, z, passes, &link_feeds, far, front.links.is_some(), Some(split))?
                    {
                        // Back over cut floor alone, and across into the pass beside its start. A route
                        // straight to the start goes slantwise through the pass's own stock where the
                        // floor runs along it, and was lifted over: 16 ways back 3 in long on a round
                        // blank (Bill, 2026-12-24).
                        crate::pocket::link_to(kernel, &mut path, split, q, z)?;
                        lead_in(&mut path)?;
                        path.segs_at_slowed(segs, z, slowed);
                    } else if !chain.closed {
                        // Down at the pass's own start: cut from there, its run along the wall too. No
                        // link let the tool into a pass turned round, whose start stands in stock: it
                        // climbs, from floor already cut.
                        if back.is_some() {
                            let (chain, slow) = climbing;
                            let own = if piece.ring.is_empty() { None } else { off_the_wall(&piece.region, &chain.segs, WALL_RUN * ae) };
                            turned = (
                                own.map_or_else(|| chain.segs.clone(), |s| s.ended),
                                clear_on_swept(kernel, before, &chain.segs, slow, feeds.light_cuts)?.to_vec(),
                            );
                            (segs, slowed) = (&turned.0, &turned.1);
                            last_end = segs.last().map(|s| (s.end(), s.end_tangent()));
                            last_back = false;
                        } else if started.is_some() {
                            (segs, slowed) = (ended, whole);
                            last_end = segs.last().map(|s| (s.end(), s.end_tangent()));
                        }
                        let q = segs.first().map(|s| s.start()).unwrap_or(q);
                        // Eased out of the last cut before the lift, and into this one after it
                        // (George 2026-12-16: "ease in and out of each of the short passes").
                        if start_arc.is_none()
                            && down
                            && let (Some(h), Some((e, t))) = (here0, prev_end)
                            && h.dist(e) <= TOL
                            && let Some(a) = ease_arc_any(kernel, arcs_in, air, e, t, cutter.radius, backs[0])?
                        {
                            lead_moves(kernel, &mut path, solidcraft_cam_model::MoveRole::LeadOut, &[a], z, split)?;
                        }
                        // Down on floor an earlier front cut at this level, or in the air, and across
                        // to the pass: not at the start of an easing arc, which may lie over floor the
                        // tool's centre has not crossed, nor at the pass's own start where that stands
                        // in stock (a front cut short at a blended band's edge starts a stepover off
                        // the floor: .1 in straight down beside a clamp, 2026-12-24).
                        let floor = floor_beside(kernel, before, arcs_in, q, BESIDE_STEPOVERS * ae)?.unwrap_or(q);
                        let floor = come_down(kernel, &mut path, piece, &ran, (floor, q, z), BESIDE_STEPOVERS * ae, passes, &link_feeds)?;
                        if floor.dist(q) > TOL {
                            let way = [Seg2::Line { a: floor, b: q }];
                            let bites = bite.slowed(&way)?;
                            path.tagged(solidcraft_cam_model::MoveRole::Link, |p| p.segs_at_slowed(&way, z, &bites));
                        }
                        path.segs_at_slowed(segs, z, slowed);
                    } else if let Some(floor) =
                        floor_beside(kernel, before, arcs_in, chain.segs.first().map_or(q, |s| s.start()), BESIDE_STEPOVERS * ae)?
                    {
                        // Straight down on floor already cut (or in the air beside the stock) next
                        // to the pass, and across into it at the cutting feed. Ramped down along the
                        // pass, a round about the part was fed its whole way down outside the stock.
                        let q = chain.segs.first().map(|s| s.start()).unwrap_or(q);
                        let floor = come_down(kernel, &mut path, piece, &ran, (floor, q, z), BESIDE_STEPOVERS * ae, passes, &link_feeds)?;
                        if floor.dist(q) > TOL {
                            let way = [Seg2::Line { a: floor, b: q }];
                            let bites = bite.slowed(&way)?;
                            path.tagged(solidcraft_cam_model::MoveRole::Link, |p| p.segs_at_slowed(&way, z, &bites));
                        }
                        path.segs_at_slowed(&chain.segs, z, slowed);
                    } else if let Some(floor) = pass_beside(
                        kernel,
                        &ran,
                        std::slice::from_ref(&piece.region),
                        chain.segs.first().map_or(q, |s| s.start()),
                        BESIDE_STEPOVERS * ae,
                    )? {
                        let q = chain.segs.first().map(|s| s.start()).unwrap_or(q);
                        path.retract_and_land(floor, z, passes.retract_height, passes.clearance_height, link_feeds.cutting);
                        let way = [Seg2::Line { a: floor, b: q }];
                        let bites = bite.slowed(&way)?;
                        path.tagged(solidcraft_cam_model::MoveRole::Link, |p| p.segs_at_slowed(&way, z, &bites));
                        path.segs_at_slowed(&chain.segs, z, slowed);
                    } else {
                        let q = chain.segs.first().map(|s| s.start()).unwrap_or(q);
                        enter_above(&mut path, q, z_above, i > 0, passes, &link_feeds);
                        descend_on_loop(&mut path, &chain.segs, z_above, z, passes.ramp_angle, feeds, slowed);
                    }
                    if let Some((_, stock)) = &mut standing {
                        stock.cut(segs);
                    }
                    if piece.blended {
                        written.extend_from_slice(segs);
                    }
                    ran.extend_from_slice(segs);
                }
            }
            // The finish ring lies on the piece's wall offset, all of whose floor the fronts have
            // cleared: linked inside the piece, or landed on that floor; fast over what the last
            // front swept.
            let swept_all = piece.fronts.last().map_or_else(|| piece.first_swept(), |f| f.region.clone());
            let ring_split = crate::pocket::SweptSplit { swept: &swept_all, fast: link_feeds.cutting, cut: feeds.cutting, bite: None };
            for (c, chain) in piece.ring.iter().enumerate() {
                stop.check()?;
                if beside.get(pi).and_then(|b| b.get(c)).is_some_and(|b| *b) {
                    continue;
                }
                let slowed = &clear_on_swept(kernel, &swept_all, &chain.segs, slow_of(pi, piece.fronts.len(), c), feeds.light_cuts)?;
                let Some(q) = chain.segs.first().map(|s| s.start()) else { continue };
                let here = path.pos().filter(|p| (p[2] - z).abs() <= TOL).map(|p| Vec2::new(p[0], p[1]));
                match here {
                    Some(h) if link_inside(kernel, std::slice::from_ref(&piece.region), h, q)? => {
                        crate::pocket::link_to(kernel, &mut path, ring_split, q, z)?
                    }
                    _ => {
                        let far = reach(path.pos(), q, z);
                        if !stay_down_within(
                            kernel,
                            &mut path,
                            std::slice::from_ref(&piece.region),
                            None,
                            q,
                            z,
                            passes,
                            &link_feeds,
                            far,
                            false,
                            Some(ring_split),
                        )? {
                            let floor = come_down(kernel, &mut path, piece, &ran, (q, q, z), BESIDE_STEPOVERS * ae, passes, &link_feeds)?;
                            if floor.dist(q) > TOL {
                                crate::pocket::link_to(kernel, &mut path, ring_split, q, z)?;
                            }
                        }
                    }
                }
                path.segs_at_slowed(&chain.segs, z, slowed);
                ran.extend_from_slice(&chain.segs);
            }
        }
        z_above = z;
    }
    let moves = path.finish(passes.clearance_height);
    let bottom = levels.last().copied().unwrap_or(passes.bottom);
    slow_end(t, "clearing: linking the passes");
    let mut found: Vec<Finding> = found.iter().map(|f| Finding { at: [f.at[0], f.at[1], bottom], kind: f.kind.clone() }).collect();
    let over = over.into_inner();
    if !over.is_empty() {
        found.extend(over.iter().map(|o| Finding {
            at: [o.at.x, o.at.y, bottom],
            kind: FindingKind::EngagementOverLimit {
                angle: o.angle,
                limit,
                length: o.length,
                mean: Some(o.mean),
                load: Some(ae),
                spots: 1,
                longest: 0.0,
            },
        }));
        found = grouped(found);
    }
    Ok((moves, found))
}

/// From the loop's start at `z_from`, down to `z` (ramping round the loop at the ramp angle, or a
/// plunge without one), then the whole loop at `z`.
/// What [`clear_level`] clears: the floor (offset inside by the tool radius plus
/// `Entry::radial_stock`), or the tool-centre region itself, used as it is.
#[derive(Clone, Copy, Debug)]
pub enum Area<'a> {
    Floor(&'a [Region2]),
    ToolCentre(&'a [Region2]),
}

/// How [`clear_level`] reaches its level: the tool comes down from `from` (on a helix at
/// `ramp_angle`, of `helix_diameter` when set, else a plunge), and links at `retract_height`
/// under `clearance_height`, as [`Passes`] says for the 2D strategies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    pub from: f64,
    pub ramp_angle: Option<f64>,
    pub helix_diameter: Option<f64>,
    pub retract_height: f64,
    pub clearance_height: f64,
    /// Stock left on the walls, mm (read with [`Area::Floor`] only).
    pub radial_stock: f64,
}

/// One level of 2D adaptive clearing for the 3D strategies (3D adaptive roughing slices the part
/// and clears each slice with this): the fronts, helix entries, slowed spans and finish ring of
/// [`adaptive_with`], at the single height `z`, coming down from `entry.from`.
///
/// `material`, when given, is the material at `z` the engagement is measured against (and so
/// the feed slowed by). It must be a superset of the real material (in-process stock errs
/// high): more material only measures more engagement and slows more, never less. Without it,
/// the floor is the material ([`Area::Floor`]), or the tool-centre region grown by the tool
/// radius ([`Area::ToolCentre`]). The path itself does not depend on `material`: every point of
/// the area is cleared, as nothing may stay down or rapid on the stock model's word yet.
#[allow(clippy::too_many_arguments)]
pub fn clear_level<K: Regions>(
    kernel: &K,
    area: Area<'_>,
    material: Option<&[Region2]>,
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    style: FrontStyle,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    clear_level_reporting(kernel, area, material, cutter, z, ae, feeds, entry, style, stop, &|_| {})
}

/// The share of [`clear_level_reporting`]'s work that is planning the fronts; the rest is
/// measuring the engagement and writing the moves.
const PLAN_SHARE: f64 = 0.8;

/// [`clear_level`], telling `progress` how far it is, from 0 to 1 and never backwards: while the
/// fronts are planned ([`Area::ToolCentre`]), the share of the area they have reached, scaled to
/// the first four fifths; then 1 once the moves are written. It is called on the calling thread,
/// after each front (hundreds a level on a big open area), so it should be cheap.
#[allow(clippy::too_many_arguments)]
pub fn clear_level_reporting<K: Regions>(
    kernel: &K,
    area: Area<'_>,
    material: Option<&[Region2]>,
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    style: FrontStyle,
    stop: Stop,
    progress: &(dyn Fn(f64) + Sync),
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    clear_level_spread(kernel, area, material, cutter, z, ae, feeds, entry, style, stop, progress, spreader())
}

/// [`clear_level_reporting`], with the level's separate pieces (each entered and cleared on its
/// own, so they never meet) planned and measured at the same time where `spread` runs its jobs on
/// several threads (George, 2026-12-08: speed is make-or-break). The moves and findings are the
/// same as one thread gives: each piece's plan is its own, and they are linked in the pieces'
/// order as before. With `spread`, `progress` may be called from the spreading threads (never two
/// at once, never backwards).
#[allow(clippy::too_many_arguments)]
pub fn clear_level_spread<K: Regions>(
    kernel: &K,
    area: Area<'_>,
    material: Option<&[Region2]>,
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    style: FrontStyle,
    stop: Stop,
    progress: &(dyn Fn(f64) + Sync),
    spread: Option<Spread<'_>>,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    clear_level_air(kernel, area, material, cutter, z, ae, feeds, entry, style, stop, progress, spread, None)
}

/// [`clear_level_spread`], entering from outside the stock where it can (George, 2026-12-09: "the
/// 3d adaptive should be able to cut from outside of the stock"; plan "2D adaptive from outside
/// the stock"). `air` is tool-centre region the tool may come straight down into: the CALLER
/// proves it, for every part of the tool, clear of the stock (and of anything else) from the
/// retract height down to `z`. Each piece of the area ([`Area::ToolCentre`] only) with air in
/// it comes down there at the plunge feed and grows its fronts from that air instead of a
/// helix's disk (the same growth, slow-down, findings and finish ring); a piece without air is
/// entered by the helix as before.
#[allow(clippy::too_many_arguments)]
pub fn clear_level_air<K: Regions>(
    kernel: &K,
    area: Area<'_>,
    material: Option<&[Region2]>,
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    style: FrontStyle,
    stop: Stop,
    progress: &(dyn Fn(f64) + Sync),
    spread: Option<Spread<'_>>,
    air: Option<&[Region2]>,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    clear_level_kept(kernel, area, material, cutter, z, ae, feeds, entry, style, stop, progress, spread, air, &Kept::default())
        .map(|c| (c.moves, c.findings))
}

/// The passes worked out for the levels of one operation: on a part with upright walls one level
/// after another has the same area, stock and air, and only its height differs (George,
/// 2026-12-23: a long part took his laptop near two minutes). The answer is the one each level
/// gives worked out alone. Only levels of one operation (one cutter, side load, entry and style)
/// may share one.
pub struct Kept {
    passes: Held<PassesOf, Worked>,
    /// The same of the trial's passes ([`crate::steer`]).
    pub(crate) steered: Held<SteeredOf, crate::steer::Laid>,
    /// What the tool stays out of beside the stock, by the stock's sections and what they grow by.
    pub(crate) covers: Held<Vec<(Vec<Region2>, f64)>, Vec<Region2>>,
    /// A level's bounds grown by the reach, by the stock left there and the bounds.
    pub(crate) reaches: Held<[Vec<Region2>; 2], Vec<Region2>>,
    /// The area joined to the air beside it, and that air, by what they were worked out from.
    pub(crate) airs: Held<([Vec<Region2>; 5], u64), Option<(Vec<Region2>, Vec<Region2>)>>,
    /// Where the tool goes at a height when it is held to the part's own lower edge, by the height:
    /// `None` where all of the part comes that low.
    pub(crate) beside_part: Held<u64, Option<Vec<Region2>>>,
}

/// What a level's passes come from: its area, the stock and the air beside it.
type PassesOf = (Vec<Region2>, Option<Vec<Region2>>, Option<Vec<Region2>>);
/// The same, and the ramp angle and helix it comes down by.
type SteeredOf = (PassesOf, [Option<f64>; 2]);

impl Default for Kept {
    fn default() -> Kept {
        Kept { passes: Held::new(true), steered: Held::new(true), covers: Held::new(true), reaches: Held::new(true), airs: Held::new(true), beside_part: Held::new(true) }
    }
}

impl Kept {
    /// Shares nothing: what a test compares the shared passes with.
    #[cfg(test)]
    pub(crate) fn alone() -> Kept {
        Kept { passes: Held::new(false), steered: Held::new(false), covers: Held::new(false), reaches: Held::new(false), airs: Held::new(false), beside_part: Held::new(false) }
    }
    /// How many sets of passes, and of areas joined to their air, are held.
    #[cfg(test)]
    pub(crate) fn sets(&self) -> [usize; 2] {
        [self.passes.len() + self.steered.len(), self.airs.len()]
    }
}

/// The last few answers are kept: levels come from the top down, a few at a time.
const KEPT: usize = 8;

/// Answers by what each was worked out from: exactly the same again gives the same answer, worked
/// out by the first that asks while the others wait for it.
pub(crate) struct Held<A, V> {
    all: std::sync::Mutex<Vec<std::sync::Arc<HeldOne<A, V>>>>,
    /// Off, every one that asks works its own out.
    share: bool,
}

struct HeldOne<A, V> {
    from: A,
    got: std::sync::Mutex<Option<std::sync::Arc<V>>>,
}

impl<A, V> Held<A, V> {
    fn new(share: bool) -> Held<A, V> {
        Held { all: std::sync::Mutex::default(), share }
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.all.lock().map_or(0, |all| all.len())
    }
    /// The answer for what `same` knows again, `from` giving that to keep.
    pub(crate) fn get<E>(
        &self,
        same: impl Fn(&A) -> bool,
        from: impl FnOnce() -> A,
        work: impl FnOnce() -> Result<V, E>,
    ) -> Result<std::sync::Arc<V>, E> {
        if !self.share {
            return Ok(std::sync::Arc::new(work()?));
        }
        let one = {
            // (A lock left by a panic still holds whole entries.)
            let mut all = self.all.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match all.iter().find(|k| same(&k.from)) {
                Some(k) => k.clone(),
                None => {
                    let k = std::sync::Arc::new(HeldOne { from: from(), got: std::sync::Mutex::default() });
                    if all.len() >= KEPT {
                        all.remove(0);
                    }
                    all.push(k.clone());
                    k
                }
            }
        };
        let mut held = one.got.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(v) = held.as_ref() {
            return Ok(v.clone());
        }
        // A failure is not kept: the next level that asks finds it out for itself.
        let v = std::sync::Arc::new(work()?);
        *held = Some(v.clone());
        Ok(v)
    }
}

/// [`clear_level_air`], sharing what it works out with the other levels of `kept`'s operation.
#[allow(clippy::too_many_arguments)]
pub fn clear_level_kept<K: Regions>(
    kernel: &K,
    area: Area<'_>,
    material: Option<&[Region2]>,
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    style: FrontStyle,
    stop: Stop,
    progress: &(dyn Fn(f64) + Sync),
    spread: Option<Spread<'_>>,
    air: Option<&[Region2]>,
    kept: &Kept,
) -> Result<Cleared, ToolpathError> {
    clear_level_landing(kernel, area, material, cutter, z, ae, feeds, entry, style, stop, progress, spread, (air, None), kept)
}

/// [`clear_level_kept`] with, beside the air, where in it the whole tool is clear when a wide shank or
/// holder makes that less ([`Piece::land`]). Levels that share `kept` and have the same air have the
/// same of that.
#[allow(clippy::too_many_arguments)]
pub(crate) fn clear_level_landing<K: Regions>(
    kernel: &K,
    area: Area<'_>,
    material: Option<&[Region2]>,
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    style: FrontStyle,
    stop: Stop,
    progress: &(dyn Fn(f64) + Sync),
    spread: Option<Spread<'_>>,
    (air, land): (Option<&[Region2]>, Option<&[Region2]>),
    kept: &Kept,
) -> Result<Cleared, ToolpathError> {
    let r = cutter.radius;
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: r });
    }
    if !(ae.is_finite() && ae > 0.0 && ae <= most_load(style) * r) {
        return Err(ToolpathError::Parameter { name: "radial width of cut", value: ae });
    }
    if !(z.is_finite() && entry.from.is_finite() && entry.from >= z) {
        return Err(ToolpathError::Parameter { name: "level height (at most the height it comes down from)", value: z });
    }
    let passes = Passes {
        top: entry.from,
        bottom: z,
        stepdown: (entry.from - z).max(TOL),
        stepover: ae,
        radial_stock_to_leave: entry.radial_stock,
        axial_stock_to_leave: 0.0,
        clearance_height: entry.clearance_height,
        retract_height: entry.retract_height,
        ramp_angle: entry.ramp_angle,
        lead_radius: 0.0,
        helix_diameter: entry.helix_diameter,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    };
    check_passes(&passes)?;
    if let Some(d) = entry.helix_diameter
        && entry.ramp_angle.is_some()
        && !(d.is_finite() && d > 2.0 * r)
    {
        return Err(ToolpathError::Parameter { name: "helix diameter (not above the tool diameter)", value: d });
    }
    let helix = match (entry.ramp_angle, entry.helix_diameter) {
        (Some(_), Some(d)) => Some((d - 2.0 * r) / 2.0),
        _ => None,
    };
    if let Area::ToolCentre(t) = area {
        check_regions(t)?;
        if t.is_empty() {
            return Err(ToolpathError::NoGeometry);
        }
        if let Some(h) = helix
            && !(h.is_finite() && h > 0.0 && h <= r)
        {
            return Err(ToolpathError::Parameter {
                name: "helix diameter (the hole cut: above the tool diameter, at most twice it)",
                value: 2.0 * (h + r),
            });
        }
        if let Some(a) = air {
            check_regions(a)?;
        }
    }
    if let Some(m) = material {
        check_regions(m)?;
    }
    let plunge = entry.ramp_angle.is_none();
    let work = || {
        // The floor is only read when no material is given.
        let (plan, floor) = match area {
            Area::Floor(f) => (plan_entering(kernel, f, cutter, entry.radial_stock, ae, helix, style, plunge, stop)?, f.to_vec()),
            Area::ToolCentre(t) => {
                let began = slow_start();
                let planning = |share: f64| progress(PLAN_SHARE * share);
                let radii = helix_radii(helix, cutter, plunge);
                // With no ramp the tool looks for a way down clear of the stock standing here.
                let ways = Ways { radii: &radii, standing: material.filter(|_| plunge) };
                let mut plan = plan_centres(kernel, t.to_vec(), cutter, ae, ways, style, !feeds.both_ways, stop, &planning, spread, air)?;
                slow_end(began, "clearing: planning the passes");
                plan.asked_helix = helix;
                if let Some(land) = land {
                    for piece in &mut plan.pieces {
                        land_in(kernel, piece, land, r, stop)?;
                    }
                }
                (plan, if material.is_some() { Vec::new() } else { grow(kernel, t, r, stop)? })
            }
        };
        progress(PLAN_SHARE);
        worked_out(kernel, plan, material.unwrap_or(&floor), cutter, ae, stop, spread)
    };
    let worked = match area {
        Area::ToolCentre(t) => kept.passes.get(
            |(a, m, b)| a == t && m.as_deref() == material && b.as_deref() == air,
            || (t.to_vec(), material.map(<[Region2]>::to_vec), air.map(<[Region2]>::to_vec)),
            work,
        )?,
        Area::Floor(_) => std::sync::Arc::new(work()?),
    };
    progress(PLAN_SHARE);
    let (moves, findings) = cut_worked(kernel, &worked, cutter, &passes, &[z], ae, feeds, stop)?;
    let unreached = match area {
        Area::ToolCentre(_) => floor_unreached(kernel, &worked.plan),
        _ => Vec::new(),
    };
    let uncut = match area {
        Area::ToolCentre(t) => left_uncut(kernel, t, &worked.plan, r),
        Area::Floor(_) => Vec::new(),
    };
    progress(1.0);
    Ok(Cleared { moves, findings, uncut, unreached })
}

/// One level cleared ([`clear_level_kept`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Cleared {
    pub moves: Vec<Move>,
    pub findings: Vec<Finding>,
    /// The places of the area given (the tool's centre) where stock is left standing at this level
    /// all the same: nothing may come down there from above as if it were cut ([`left_uncut`]).
    pub uncut: Vec<Region2>,
    /// Of `uncut`, the floor the fronts of a piece the tool did get into never reached.
    pub unreached: Vec<Region2>,
}

/// Where in `area` (the tool's centre) `plan` leaves stock standing: the pieces with no way in,
/// the floor the fronts did not reach, and the tool's width round a post. Every such place is in
/// the findings too; this is for the levels above, which count what a level cut as open air. The
/// ridge a bull nose or a ball leaves where the fronts close in is not taken off: it is lower than
/// the tool's corner radius.
fn left_uncut<K: Regions>(kernel: &K, area: &[Region2], plan: &Plan, r: f64) -> Vec<Region2> {
    let mut left: Vec<Region2> =
        plan.no_entry.iter().filter_map(|n| crate::rough3d::piece_at(area, n.at)).filter_map(|k| area.get(k).cloned()).collect();
    left.extend(floor_unreached(kernel, plan));
    for piece in &plan.pieces {
        left.extend(piece.fronts.iter().filter_map(|f| f.post).map(|(Post::Standing(p) | Post::Unmeasured(p))| disk(p, r)));
    }
    left
}

/// The floor (the tool's centre) the fronts of `plan`'s pieces did not reach.
fn floor_unreached<K: Regions>(kernel: &K, plan: &Plan) -> Vec<Region2> {
    let mut left = Vec::new();
    for piece in &plan.pieces {
        if piece.unreached.is_some() {
            let whole = std::slice::from_ref(&piece.region);
            let swept = piece.fronts.last().filter(|_| !piece.blended).map(|f| crate::remaining::combine(kernel, whole, &f.region, BoolOp::Cut));
            match swept {
                Some(Ok(rest)) => left.extend(rest),
                // No fronts, or not known what they swept: none of it counts as cut.
                _ => left.push(piece.region.clone()),
            }
        }
    }
    left
}

/// Up and down over `p` to `z_above`, the floor of the level above: fast where the level before was
/// cut in this same plan, so its column is open. Over the first level the column is not known to be
/// (the stock can stand higher than the operation's top): the plunge feed from over the stock.
fn enter_above(path: &mut Path, p: Vec2, z_above: f64, cut_before: bool, passes: &Passes, links: &Feeds) {
    if cut_before {
        path.retract_and_land(p, z_above, passes.retract_height, passes.clearance_height, links.cutting);
    } else {
        path.retract_and_enter(p, z_above, passes.retract_height, passes.clearance_height);
    }
}

/// How far (in stepovers) the floor a tool comes down on may be from the pass beside it
/// ([`floor_beside`]): the pass before lies a stepover off, and farther than that the way across
/// would be a cut of its own.
const BESIDE_STEPOVERS: f64 = 1.5;

/// Where the tool may come straight down beside a pass that starts at `q`: `q` itself where it lies
/// in `cut` (floor the tool has cleared, or air), else the nearest point of `cut`, from which the
/// straight way to `q` stays inside `within` and is no longer than `reach`. `None` when there is no
/// such point.
fn floor_beside<K: Regions>(kernel: &K, cut: &[Region2], within: &[Region2], q: Vec2, reach: f64) -> Result<Option<Vec2>, ToolpathError> {
    let on = |p: Vec2| -> Result<bool, ToolpathError> {
        for region in cut {
            if crate::place::place_of(kernel, region, p)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    };
    if on(q)? {
        return Ok(Some(q));
    }
    match crate::link::nearest_inside(cut, q) {
        Some(p) if p.dist(q) <= reach && on(p)? && link_inside(kernel, within, p, q)? => Ok(Some(p)),
        _ => Ok(None),
    }
}

/// Where the tool may come straight down on a pass it has `ran` at this depth, for one that starts at
/// `q` where [`floor_beside`] finds nothing: the nearest place from which the straight way to `q`
/// stays inside `within` and is no longer than `reach`. A crumb the passes leave in a corner is an
/// island of its own front, a hair off the floor beside it, and was ramped into from the top, to
/// and fro over .005 in (George's part 9 from a hole drilled small, 2026-12-24).
fn pass_beside<K: Regions>(kernel: &K, ran: &[Seg2], within: &[Region2], q: Vec2, reach: f64) -> Result<Option<Vec2>, ToolpathError> {
    // The straight way from the nearest place can clip a corner of the wall by a hair where the one
    // from a little farther along does not.
    let mut near: Vec<(f64, Vec2)> = ran
        .iter()
        .flat_map(|s| {
            let t = s.closest_param(q);
            [t, 0.0, 0.25, 0.5, 0.75, 1.0].map(|t| s.point_at(t))
        })
        .map(|p| (p.dist(q), p))
        .filter(|(d, _)| *d <= reach)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, p) in near {
        if link_inside(kernel, within, p, q)? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

/// Whether all of the tool is clear at `at`, a place of `piece` where its flutes are ([`Piece::land`]).
fn all_clear<K: Regions>(kernel: &K, piece: &Piece, at: Vec2) -> Result<bool, ToolpathError> {
    let Some(land) = &piece.land else { return Ok(true) };
    for region in land {
        if crate::place::place_of(kernel, region, at)? != RegionPlace::Outside {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The tool down to `z` at `floor`, beside a pass that starts at `q`, or on a pass it has `ran` near it
/// (then that place is given back). Fast where the way is known to be clear. With a wide shank or holder
/// ([`Piece::land`]) that is only where all of it is clear, or where the tool has been at this depth
/// before: it was no farther then from what still stands. Elsewhere it comes down at the plunge feed.
#[allow(clippy::too_many_arguments)]
fn come_down<K: Regions>(
    kernel: &K,
    path: &mut Path,
    piece: &Piece,
    ran: &[Seg2],
    (floor, q, z): (Vec2, Vec2, f64),
    reach: f64,
    passes: &Passes,
    links: &Feeds,
) -> Result<Vec2, ToolpathError> {
    let (at, fast) = match &piece.land {
        None => (floor, true),
        Some(_) if ran.iter().any(|s| s.distance_to(floor) <= TOL) || all_clear(kernel, piece, floor)? => (floor, true),
        Some(_) => match pass_beside(kernel, ran, std::slice::from_ref(&piece.region), q, reach)? {
            Some(on) => (on, true),
            None => (floor, false),
        },
    };
    if fast {
        path.retract_and_land(at, z, passes.retract_height, passes.clearance_height, links.cutting);
    } else {
        path.retract_and_enter(at, z, passes.retract_height, passes.clearance_height);
    }
    Ok(at)
}

pub(crate) fn descend_on_loop(
    path: &mut Path,
    segs: &[Seg2],
    z_from: f64,
    z: f64,
    ramp_angle: Option<f64>,
    feeds: &Feeds,
    slowed: &[(f64, f64, f64)],
) {
    match ramp_angle {
        Some(angle) => {
            let rest = path.ramp_on_loop(segs, z_from, z, angle);
            // The rest starts where the ramp reached the floor: the slow stretches move with it.
            let total = crate::geom2::length(segs);
            let start = rest.first().map(|s| along_loop(segs, s.start())).unwrap_or(0.0);
            path.segs_at_slowed(&rest, z, &shifted(slowed, start, total));
        }
        None => {
            if let Some(p) = segs.first().map(|s| s.start()) {
                path.line(v3(p, z), feeds.plunge);
            }
            path.segs_at_slowed(segs, z, slowed);
        }
    }
}

/// How far along the loop `segs` (from its start) the point `p` on it is.
fn along_loop(segs: &[Seg2], p: Vec2) -> f64 {
    let mut along = 0.0;
    let mut best = (f64::INFINITY, 0.0);
    for s in segs {
        let t = s.closest_param(p);
        let d = s.point_at(t).dist(p);
        if d < best.0 {
            best = (d, along + t * s.length());
        }
        along += s.length();
    }
    best.1
}

/// The stretches `slow` (along a closed loop of length `total`) measured from `start` instead of
/// the loop's start, a stretch over the seam split in two, sorted.
fn shifted(slow: &[(f64, f64, f64)], start: f64, total: f64) -> Vec<(f64, f64, f64)> {
    if total <= TOL || start <= TOL || (total - start) <= TOL {
        return slow.to_vec();
    }
    let mut out = Vec::with_capacity(slow.len() + 1);
    for &(a, b, k) in slow {
        let a2 = (a - start).rem_euclid(total);
        let b2 = a2 + (b - a);
        if b2 <= total + TOL {
            out.push((a2, b2.min(total), k));
        } else {
            out.push((a2, total, k));
            out.push((0.0, b2 - total, k));
        }
    }
    out.sort_by(|p, q| p.0.total_cmp(&q.0));
    out
}

/// How far over the limit a bite may go before the feed is cut (radians): the plans' tolerance,
/// max(0.5 deg, 5% of the limit), so a front at its width (the limit to rounding) runs at full feed.
pub fn slow_tolerance(limit: f64) -> f64 {
    (0.5f64.to_radians()).max(0.05 * limit)
}

/// The share of the cutting feed where `angle` of the tool is in the stock, over the `limit` of a
/// straight cut at the load: see [`slow_stretches`].
pub(crate) fn slow_factor(limit: f64, angle: f64) -> f64 {
    ((limit / angle / SLOW_STEP).floor() * SLOW_STEP).max(SLOW_MIN)
}

/// The feed is never cut below this share of the cutting feed.
pub const SLOW_MIN: f64 = solidcraft_cam_model::level::LEAST_FEED;

/// Feed factors are rounded down to steps of this share.
const SLOW_STEP: f64 = 0.05;

/// The most a light cut on a blended pass is sped up, as a multiple of the cutting feed.
pub const FEED_UP_MAX: f64 = 1.5;

/// Where a pass bites deeper than a straight side cut of the radial width (its engagement over
/// the limit by more than [`slow_tolerance`]), the feed is cut to `limit / angle` of the cutting feed, rounded down to 5% steps
/// and never below [`SLOW_MIN`]: the engaged arc times the feed is what the tool removes and
/// bears per unit time, so this holds it near a straight cut's (George, 2026-12-05: adjust only
/// the spots that need it). Per pass of `piece` (its fronts, then the finish ring) and per chain:
/// `(from, to, factor)` in mm along the chain. A stretch runs from the sample before an
/// over-limit sample to the one after it (each interval between two samples takes the worse of
/// its ends), so the rise between samples is inside it. Where a closed loop is entered by a
/// ramp, the ramp's share runs at the ramp feed, unslowed, at partial depth. A stretch that
/// touches nothing at either sample (the back half of a loop up a slot, over floor the one
/// before it cut) runs `clear` times the cutting feed, as a link over that floor does, or is a light
/// cut where that is `None`; the
/// stretch that meets the stock again is a light cut's. A light cut runs up to `up_to` times the
/// cutting feed (at most [`FEED_UP_MAX`]).
pub fn slow_stretches(piece: &Piece, samples: &[Sample], limit: f64, clear: Option<f64>, up_to: f64) -> Vec<Vec<Vec<(f64, f64, f64)>>> {
    let mut out: Vec<Vec<Vec<(f64, f64, f64)>>> = passes_of(piece).map(|(chains, _)| vec![Vec::new(); chains.len()]).collect();
    let mut i = 0;
    while i < samples.len() {
        let (k, c) = (samples[i].front, samples[i].chain);
        let mut j = i;
        while j < samples.len() && samples[j].front == k && samples[j].chain == c {
            j += 1;
        }
        let run = &samples[i..j];
        let mut spans: Vec<(f64, f64, f64)> = Vec::new();
        for m in 0..run.len() {
            let from = if m == 0 { 0.0 } else { run[m - 1].along };
            let worst = run[m.saturating_sub(1)..=m].iter().map(|s| s.angle).fold(0.0, f64::max);
            let factor = if worst > limit + slow_tolerance(limit) {
                slow_factor(limit, worst)
            } else if let Some(clear) = clear.filter(|_| m > 0 && worst <= 1e-9) {
                if clear == 1.0 {
                    continue;
                }
                clear
            } else if worst < limit && worst < std::f64::consts::FRAC_PI_2 {
                // A light cut goes faster, so the chip stays as thick as at the
                // full stepover (George 2026-12-16: "vary the feed with the load"): the chip
                // thins as the sine of the engagement angle.
                let up = (limit.min(std::f64::consts::FRAC_PI_2).det_sin() / worst.max(1e-3).det_sin()).min(up_to.min(FEED_UP_MAX));
                let up = (up / SLOW_STEP).floor() * SLOW_STEP;
                if up <= 1.0 + 1e-9 {
                    continue;
                }
                up
            } else {
                continue;
            };
            match spans.last_mut() {
                Some(last) if (last.1 - from).abs() <= TOL && (last.2 - factor).abs() < 1e-9 => last.1 = run[m].along,
                _ => spans.push((from, run[m].along, factor)),
            }
        }
        if let Some(slot) = out.get_mut(k).and_then(|f| f.get_mut(c)) {
            *slot = spans;
        }
        i = j;
    }
    out
}

/// The engagement of the tool at one point of a front.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: Vec2,
    /// Which front (0 = the first after the helix; the number of fronts = the finish ring).
    pub front: usize,
    /// Which chain of that front, and how far along it (mm).
    pub chain: usize,
    pub along: f64,
    /// Engagement angle, radians (front half of the tool, so 0 to pi).
    pub angle: f64,
}

/// The sample spacing the findings use: `min(0.1 r, 0.5 mm)` (the plan's step 3).
pub fn sample_spacing(r: f64) -> f64 {
    (0.1 * r).min(0.5)
}

/// The fronts of `piece` and then its finish ring, each with the centre region cut before it.
fn passes_of(piece: &Piece) -> impl Iterator<Item = (&[Chain], Option<&[Region2]>)> {
    let fronts = piece.fronts.iter().map(|f| (f.chains.as_slice(), Some(f.region.as_slice())));
    fronts.chain(std::iter::once((piece.ring.as_slice(), None)))
}

/// The exact engagement along every front of `piece` and its finish ring, sampled about every
/// `spacing` mm, against the uncut material at that moment: `floor` minus the cleared region
/// before the front (the previous front region grown by `r`) minus the tool's sweep so far along
/// this front. Measured by [`engagement_after`] (closed form, no region booleans per sample);
/// [`measure_by_booleans`] builds the same material by booleans and is the reference it is
/// tested against.
pub fn measure<K: Regions>(kernel: &K, floor: &[Region2], piece: &Piece, r: f64, spacing: f64, stop: Stop) -> Result<Vec<Sample>, ToolpathError> {
    measure_spread(kernel, floor, piece, r, spacing, stop, None)
}

/// [`measure`], each front measured as its own job through `spread` (the fronts are independent:
/// each needs only the front region before it). The samples come back in the same order, so the
/// answer is the same on any number of threads.
pub fn measure_spread<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    piece: &Piece,
    r: f64,
    spacing: f64,
    stop: Stop,
    spread: Option<Spread<'_>>,
) -> Result<Vec<Sample>, ToolpathError> {
    if !(spacing.is_finite() && spacing > 0.0) {
        return Err(ToolpathError::Parameter { name: "sample spacing", value: spacing });
    }
    check_regions(floor)?;
    let start = piece.first_swept();
    // Each front with the region cleared before it.
    let mut jobs: Vec<(usize, &[Chain], &[Region2])> = Vec::new();
    let mut prev: &[Region2] = &start;
    for (k, (chains, region)) in passes_of(piece).enumerate() {
        // A front with nothing to cut leaves the region before the next one as it was.
        if chains.is_empty() {
            continue;
        }
        jobs.push((k, chains, prev));
        if let Some(region) = region {
            prev = region;
        }
    }
    let laid = Laid::new(floor, r);
    let job = |i: usize| -> Result<Vec<Sample>, ToolpathError> {
        let Some(&(k, chains, prev)) = jobs.get(i) else { return Err(ToolpathError::NoGeometry) };
        measure_front(kernel, &laid, prev, k, chains, r, spacing, stop)
    };
    let mut out = Vec::new();
    for samples in spread_jobs(jobs.len(), spread, &job) {
        out.extend(samples?);
    }
    Ok(out)
}

/// The stock laid out once for [`measure_front`]: each front has its own cleared region beside it.
struct Laid<'a> {
    region: &'a [Region2],
    places: Vec<crate::place::Places<'a>>,
    sides: crate::engagement::SegGrid,
}

impl<'a> Laid<'a> {
    fn new(region: &'a [Region2], r: f64) -> Laid<'a> {
        let mut sides = crate::engagement::SegGrid::new(2.0 * r);
        // A tool with no size is refused where it is asked about.
        if r.is_finite() && r > 0.0 {
            region.iter().flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter()).for_each(|s| sides.push(*s));
        }
        Laid { region, places: region.iter().map(crate::place::Places::new).collect(), sides }
    }
}

/// The samples along front `k`'s `chains`, the region before it `prev`.
#[allow(clippy::too_many_arguments)]
fn measure_front<K: Regions>(
    kernel: &K,
    floor: &Laid<'_>,
    prev: &[Region2],
    k: usize,
    chains: &[Chain],
    r: f64,
    spacing: f64,
    stop: Stop,
) -> Result<Vec<Sample>, ToolpathError> {
    // Each front's grids take a while to fill on a big area, and thousands of fronts wait their turn.
    stop.check()?;
    check_regions(prev)?;
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: r });
    }
    let mut out = Vec::new();
    // Cleared before this front: the previous front region grown by r, as that region plus the
    // sweep of its boundary.
    let mut swept = crate::engagement::SegGrid::new(2.0 * r);
    for sg in boundary_segs(prev) {
        swept.push(sg);
    }
    let mut walls = crate::engagement::SegGrid::new(2.0 * r);
    for sg in prev.iter().flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter().copied()) {
        walls.push(sg);
    }
    let prev_places: Vec<_> = prev.iter().map(crate::place::Places::new).collect();
    let places = [floor.places.as_slice(), &prev_places];
    for (ci, chain) in chains.iter().enumerate() {
        let mut along = 0.0;
        for s in &chain.segs {
            let len = s.length();
            // A piece with no length, as a loop started a hair past a corner has, goes nowhere.
            if s.derivative(0.5).normalized().is_none() {
                along += len;
                continue;
            }
            let n = (len / spacing).ceil().max(1.0) as usize;
            for j in 1..=n {
                stop.check()?;
                let t = j as f64 / n as f64;
                // The sweep up to just behind the tool, so the circle ahead is in material.
                let behind = t - (1e-3 / len.max(TOL)).min(t);
                let pushed = behind * len > 1e-4;
                if pushed {
                    swept.push(s.part(0.0, behind));
                }
                let at = s.point_at(t);
                let angle = crate::engagement::engagement_in_grids(
                    kernel,
                    floor.region,
                    prev,
                    &[&floor.sides, &walls],
                    &swept,
                    places,
                    at,
                    r,
                    s.derivative(t),
                );
                if pushed {
                    swept.pop();
                }
                out.push(Sample { at, front: k, chain: ci, along: along + t * len, angle: angle? });
            }
            swept.push(*s);
            along += len;
        }
    }
    Ok(out)
}

/// [`measure`] with the material built by exact region booleans (the floor a hair beyond its
/// walls, minus the cleared region, minus the sweep so far): slow, kept as the reference.
pub fn measure_by_booleans<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    piece: &Piece,
    r: f64,
    spacing: f64,
    stop: Stop,
) -> Result<Vec<Sample>, ToolpathError> {
    if !(spacing.is_finite() && spacing > 0.0) {
        return Err(ToolpathError::Parameter { name: "sample spacing", value: spacing });
    }
    // The floor a hair beyond its walls: the tool never reaches past a wall, so this changes no
    // engagement, and no sweep along a wall then shares the wall's edge with the material (the
    // kernel refuses some booleans of edges that coincide to rounding).
    let floor = offset_regions_until(kernel, floor, WALL_MARGIN, stop)?;
    let mut prev = piece.first_swept();
    let mut out = Vec::new();
    for (k, (chains, region)) in passes_of(piece).enumerate() {
        if chains.is_empty() {
            continue;
        }
        let cleared = offset_regions_until(kernel, &prev, r, stop)?;
        let mut material = cut(kernel, &floor, &cleared)?;
        for (ci, chain) in chains.iter().enumerate() {
            let mut along = 0.0;
            for s in &chain.segs {
                stop.check()?;
                let len = s.length();
                if s.derivative(0.5).normalized().is_none() {
                    along += len;
                    continue;
                }
                let n = (len / spacing).ceil().max(1.0) as usize;
                for j in 1..=n {
                    let t = j as f64 / n as f64;
                    let behind = t - (1e-3 / len.max(TOL)).min(t);
                    let here = if behind * len > 1e-4 { sweep_off(kernel, &material, &s.part(0.0, behind), r, stop)? } else { material.clone() };
                    let at = s.point_at(t);
                    let angle = engagement(kernel, &here, at, r, Some(s.derivative(t)))?;
                    out.push(Sample { at, front: k, chain: ci, along: along + t * len, angle });
                }
                material = sweep_off(kernel, &material, s, r, stop)?;
                along += len;
            }
        }
        if let Some(region) = region {
            prev = region.to_vec();
        }
    }
    Ok(out)
}

/// A turn of the tool-centre region's boundary sharper than this (radians) is a corner.
pub const CORNER_TURN: f64 = 1e-3;

/// How far round a corner (mm) the engagement is judged as the corner's: `max(ae, 1 mm)`.
pub fn corner_zone(ae: f64) -> f64 {
    ae.max(1.0)
}

/// The sharp corners of `region`'s loops where the region is convex (an inside corner of the
/// floor, which no tool fills without engaging at least the turn): each corner's point and its
/// turn, `pi` minus the region's angle there (radians). A corner the floor rounds with a radius
/// of at least the tool's is no corner of the region and gets no exemption.
pub fn corners(region: &Region2) -> Vec<(Vec2, f64)> {
    let mut out = Vec::new();
    for lp in region.loops() {
        let n = lp.segs.len();
        for i in 0..n {
            let (a, b) = (&lp.segs[i], &lp.segs[(i + 1) % n]);
            let (Some(u), Some(v)) = (a.derivative(1.0).normalized(), b.derivative(0.0).normalized()) else { continue };
            let turn = u.cross(v).det_atan2(u.dot(v));
            if turn > CORNER_TURN {
                out.push((b.start(), turn));
            }
        }
    }
    out
}

/// The area of uncut floor a straight side cut of width `ae` has inside a tool of radius `r`:
/// `r² acos(1 - ae/r) - (r - ae) sqrt(2 r ae - ae²)` (a circular segment `ae` deep).
pub fn bound_area(r: f64, ae: f64) -> f64 {
    r * r * (1.0 - ae / r).clamp(-1.0, 1.0).det_acos() - (r - ae) * (2.0 * r * ae - ae * ae).max(0.0).sqrt()
}

/// What the plan could not do, for a person to see (George's rule: cut what is safe, name the
/// rest), at height `z`: each piece with no room for the helix and each piece with floor the
/// fronts did not reach (left uncut), each inside corner where the engagement is over the limit
/// (with the uncut area there), and each stretch of path outside the corner zones whose engagement is over
/// the limit by more than [`slow_tolerance`] (cut anyway, its feed slowed). Engagement is measured by [`measure`] at [`sample_spacing`], on every
/// front and the finish ring, so no stretch longer than a sample is missed.
pub fn findings<K: Regions>(kernel: &K, floor: &[Region2], plan: &Plan, r: f64, ae: f64, z: f64, stop: Stop) -> Result<Vec<Finding>, ToolpathError> {
    let spacing = sample_spacing(r);
    let samples = plan.pieces.iter().map(|p| measure(kernel, floor, p, r, spacing, stop)).collect::<Result<Vec<_>, _>>()?;
    findings_of(kernel, floor, plan, &samples, r, ae, z, stop, None)
}

/// The edges of `regions` in a grid for [`crate::engagement::uncut_area_in_grids`].
pub(crate) fn sides_near(regions: &[Region2], r: f64) -> crate::engagement::SegGrid {
    let mut sides = crate::engagement::SegGrid::new(crate::engagement::uncut_grid(r));
    boundary_segs(regions).into_iter().for_each(|s| sides.push(s));
    sides
}

/// [`findings`] from the samples [`measure`] took of each piece.
#[allow(clippy::too_many_arguments)]
fn findings_of<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    plan: &Plan,
    measured: &[Vec<Sample>],
    r: f64,
    ae: f64,
    z: f64,
    stop: Stop,
    spread: Option<Spread<'_>>,
) -> Result<Vec<Finding>, ToolpathError> {
    check_regions(floor)?;
    let at3 = |p: Vec2| [p.x, p.y, z];
    let mut out: Vec<Finding> =
        plan.no_entry.iter().map(|n| Finding { at: at3(n.at), kind: FindingKind::NoEntry { helix_diameter: n.helix_diameter } }).collect();
    let limit = side_cut_angle(ae, r);
    let over = |angle: f64| angle > limit + ANGLE_SLACK;
    // A stretch is named where the feed is slowed for it ([`slow_stretches`]): a curved front
    // bites a hair more than a straight side cut all the way round, which is no problem spot.
    let named = |angle: f64| angle > limit + slow_tolerance(limit);
    let zone = corner_zone(ae);
    let spacing = sample_spacing(r);
    // A set helix that didn't fit was made smaller to fit (George's screenshot 2026-12-09: a
    // whole area left uncut for want of room for the asked helix). One entered from the air beside
    // the stock comes straight down there and needs none.
    if let Some(asked) = plan.asked_helix {
        for piece in plan.pieces.iter().filter(|p| p.seed.is_none() && p.helix < asked - TOL) {
            out.push(Finding {
                at: at3(piece.centre),
                kind: FindingKind::note(
                    "Entry helix made smaller to fit here: it cuts a {} hole, not the {} set",
                    &[2.0 * (piece.helix + r), 2.0 * (asked + r)],
                ),
            });
        }
    }
    for (piece, samples) in plan.pieces.iter().zip(measured) {
        if let Some(p) = piece.unreached.or(piece.ridge) {
            out.push(Finding { at: at3(p), kind: FindingKind::Unreached });
        }
        for post in piece.fronts.iter().filter_map(|f| f.post) {
            out.push(match post {
                Post::Standing(p) => Finding { at: at3(p), kind: FindingKind::Unreached },
                Post::Unmeasured(p) => Finding { at: at3(p), kind: FindingKind::note(POST_UNMEASURED_NOTE, &[]) },
            });
        }
        if let Some(why) = piece.not_blended {
            out.push(Finding {
                at: at3(piece.centre),
                kind: FindingKind::note(format!("Cut in growing passes, not blended passes, here: {why}"), &[]),
            });
        }
        let corners = corners(&piece.region);
        // The corners in cells as wide as the zone: the first listed of those round a place is its own.
        let cell = |p: Vec2| ((p.x / zone).floor() as i64, (p.y / zone).floor() as i64);
        let mut by_cell: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
        for (i, (c, _)) in corners.iter().enumerate() {
            by_cell.entry(cell(*c)).or_default().push(i);
        }
        let in_zone = |p: Vec2| {
            let (x, y) = cell(p);
            let round = (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y)));
            let near = |i: &usize| corners.get(*i).is_some_and(|(c, _)| c.dist(p) <= zone);
            round.filter_map(|at| by_cell.get(&at)).flatten().copied().filter(near).min()
        };
        let zones: Vec<Option<usize>> = samples.iter().map(|sm| in_zone(sm.at)).collect();
        // Corners: the worst angle of the samples in each zone, and where it is over the limit the uncut
        // area at that sample. A rough outline has thousands of corners and as many samples by them on
        // every front, nearly all within the limit, and an area takes far longer than an angle.
        let mut found: Vec<Option<&Sample>> = vec![None; corners.len()];
        for (sm, zone) in samples.iter().zip(&zones) {
            if let Some(worst) = zone.and_then(|i| found.get_mut(i))
                && sm.angle.is_finite()
                && worst.is_none_or(|w| sm.angle > w.angle)
            {
                *worst = Some(sm);
            }
        }
        let bad: Vec<(Vec2, &Sample)> = corners.iter().zip(found).filter_map(|((c, _), w)| Some((*c, w.filter(|w| over(w.angle))?))).collect();
        // Each front lays the stock before it out once for all of its samples, whichever thread it is on.
        let mut by_front: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
        for (i, (_, sm)) in bad.iter().enumerate() {
            by_front.entry(sm.front).or_default().push(i);
        }
        let by_front: Vec<(usize, Vec<usize>)> = by_front.into_iter().collect();
        let (floor_places, floor_sides) = if by_front.is_empty() {
            (Vec::new(), crate::engagement::SegGrid::new(1.0))
        } else {
            (floor.iter().map(crate::place::Places::new).collect(), sides_near(floor, r))
        };
        let helix_disk = piece.first_swept();
        let areas = spread_jobs(by_front.len(), spread, &|i| {
            let Some((front, held)) = by_front.get(i) else { return Err(ToolpathError::NoGeometry) };
            stop.check()?;
            // The uncut floor in the tool's disc before this front: the floor less the previous front
            // region grown by r.
            let before: &[Region2] = match front.checked_sub(1).and_then(|k| piece.fronts.get(k)) {
                Some(f) => &f.region,
                None => &helix_disk,
            };
            check_regions(before)?;
            let places: Vec<_> = before.iter().map(crate::place::Places::new).collect();
            let edge = sides_near(before, r);
            let mut areas = Vec::with_capacity(held.len());
            for (_, sm) in held.iter().filter_map(|i| bad.get(*i)) {
                stop.check()?;
                let (sides, places) = ([&floor_sides, &edge], [floor_places.as_slice(), &places]);
                areas.push(crate::engagement::uncut_area_in_grids(kernel, [floor, before], sides, places, sm.at, r)?);
            }
            Ok(areas)
        });
        let mut there = vec![0.0f64; bad.len()];
        for ((_, held), areas) in by_front.iter().zip(areas) {
            for (i, area) in held.iter().zip(areas?) {
                if let Some(at) = there.get_mut(*i) {
                    *at = area;
                }
            }
        }
        let bound = bound_area(r, ae);
        for ((c, worst), area) in bad.iter().zip(there) {
            out.push(Finding { at: at3(*c), kind: FindingKind::CornerEngagement { angle: worst.angle, area, bound_area: bound, limit: Some(limit) } });
        }
        // Stretches over the limit outside the zones, one finding each at its worst sample.
        let mut run: Option<(Sample, Sample, Sample)> = None; // first, last, worst
        let mut bite = (0.0, 0usize); // the angles of the run's samples, and how many
        let flush = |run: &mut Option<(Sample, Sample, Sample)>, (sum, count): (f64, usize), out: &mut Vec<Finding>| {
            if let Some((first, last, worst)) = run.take() {
                let length = last.along - first.along + spacing.min(last.along);
                out.push(Finding {
                    at: at3(worst.at),
                    kind: FindingKind::EngagementOverLimit {
                        angle: worst.angle,
                        limit,
                        length,
                        mean: Some(sum / count.max(1) as f64),
                        load: Some(ae),
                        spots: 1,
                        longest: 0.0,
                    },
                });
            }
        };
        for (sm, zone) in samples.iter().zip(&zones) {
            let counts = named(sm.angle) && zone.is_none();
            match (&mut run, counts) {
                (Some((first, last, worst)), true) if first.front == sm.front && first.chain == sm.chain => {
                    *last = *sm;
                    bite = (bite.0 + sm.angle, bite.1 + 1);
                    if sm.angle > worst.angle {
                        *worst = *sm;
                    }
                }
                (_, true) => {
                    flush(&mut run, bite, &mut out);
                    run = Some((*sm, *sm, *sm));
                    bite = (sm.angle, 1);
                }
                (_, false) => flush(&mut run, bite, &mut out),
            }
        }
        flush(&mut run, bite, &mut out);
    }
    Ok(out)
}

/// The findings of several levels cut over one another (3D adaptive's levels, one
/// [`clear_level`] each) as one list: a spot named the same way on more than one level is listed
/// once (the first, the highest level; a sharp corner keeps its worst angle), and the
/// engagement-over-limit spans become one ([`grouped`]). George's screenshot (2026-12-09): the same
/// corners listed again on every level. Only corners and notes are merged: an area left uncut
/// ([`FindingKind::Unreached`], [`FindingKind::NoEntry`]) on a lower level at the same spot is a
/// different floor, so each is kept (Vera).
pub fn across_levels(found: Vec<Finding>) -> Vec<Finding> {
    const SAME_SPOT: f64 = 0.01;
    let mut out: Vec<Finding> = Vec::with_capacity(found.len());
    for f in grouped(found) {
        let same = out.iter_mut().find(|k| {
            std::mem::discriminant(&k.kind) == std::mem::discriminant(&f.kind)
                && (k.at[0] - f.at[0]).det_hypot(k.at[1] - f.at[1]) <= SAME_SPOT
                && match (&k.kind, &f.kind) {
                    (FindingKind::CornerEngagement { .. }, _) => true,
                    (a @ FindingKind::Note { .. }, b) => a == b,
                    _ => false,
                }
        });
        match same {
            Some(kept) => {
                if let (FindingKind::CornerEngagement { angle: worst, .. }, FindingKind::CornerEngagement { angle, .. }) = (&kept.kind, &f.kind)
                    && angle > worst
                {
                    kept.kind = f.kind.clone();
                }
            }
            None => out.push(f),
        }
    }
    out
}

/// The findings of one clearing with its [`FindingKind::EngagementOverLimit`] stretches folded
/// into one: the worst angle, at its place, the stretches' whole length and the average along it. A big open area at
/// a small width has a stretch on nearly every pass (hundreds a level), which would bury every
/// other finding; the per-stretch list stays with [`findings`]. The one finding stands where the
/// first stretch stood, and counts the stretches (`spots`) and the longest of them, so that many
/// short bites where passes meet the walls don't read as one long overload.
pub fn grouped(found: Vec<Finding>) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::with_capacity(found.len());
    let mut one: Option<usize> = None;
    let longest_of = |spots: u32, length: f64, longest: f64| if spots <= 1 { length } else { longest };
    for f in found {
        let FindingKind::EngagementOverLimit { angle, length, mean, spots, longest, .. } = f.kind else {
            out.push(f);
            continue;
        };
        match one.and_then(|i| out.get_mut(i)) {
            Some(kept) => {
                if let FindingKind::EngagementOverLimit { angle: worst, length: total, mean: along, spots: count, longest: most, .. } = &mut kept.kind
                {
                    *most = longest_of(*count, *total, *most).max(longest_of(spots, length, longest));
                    *count = count.saturating_add(spots.max(1));
                    if (mean.is_some() || along.is_some()) && *total + length > 0.0 {
                        let (a, b) = (along.unwrap_or(*worst), mean.unwrap_or(angle));
                        *along = Some((a * *total + b * length) / (*total + length));
                    }
                    *total += length;
                    if angle > *worst {
                        *worst = angle;
                        kept.at = f.at;
                    }
                }
            }
            None => {
                one = Some(out.len());
                out.push(f);
            }
        }
    }
    out
}

/// Engagement above the limit by more than this (radians) is over it: rounding, not geometry.
const ANGLE_SLACK: f64 = 1e-6;

/// How far past the walls [`measure_by_booleans`] takes the floor (mm).
const WALL_MARGIN: f64 = 1e-3;

/// `material` minus the tool's sweep along `s`.
fn sweep_off<K: Regions>(kernel: &K, material: &[Region2], s: &Seg2, r: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    cut(kernel, material, &union_all(kernel, segment_band(s, r)?, stop)?)
}

pub(crate) fn cut<K: Regions>(kernel: &K, a: &[Region2], b: &[Region2]) -> Result<Vec<Region2>, ToolpathError> {
    if a.is_empty() || b.is_empty() {
        return Ok(a.to_vec());
    }
    crate::remaining::combine(kernel, a, b, BoolOp::Cut)
}

/// Every segment of `regions`' loops.
fn boundary_segs(regions: &[Region2]) -> Vec<Seg2> {
    regions.iter().flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter().copied()).collect()
}

fn disk(c: Vec2, r: f64) -> Region2 {
    Region2 { outer: Loop2::circle(c, r), holes: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
        Loop2::polygon(&[Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)])
    }

    /// The thin wall that goes with a pass is half the load up to a load of the tool's radius, as it
    /// always was, and above that never more than half of what the load leaves of the tool.
    #[test]
    fn a_thin_wall_leaves_the_tool_some_of_its_width() {
        for ae in [0.1, 2.0, 5.0] {
            assert_eq!(thin_wall(ae, 5.0), THIN_WALL * ae);
        }
        assert_eq!(thin_wall(7.5, 5.0), 1.25);
        assert_eq!(thin_wall(10.0, 5.0), 0.0);
    }

    /// The first pass in from the outside takes the whole width of cut however the area's own corners
    /// are rounded: no stock is there. A corner of 5 made it a third as wide.
    #[test]
    fn the_first_pass_from_outside_is_a_whole_width_whatever_the_areas_corners() {
        let kernel = solidcraft_kernel::backend::Solidcore;
        let (r, ae) = (10.0, 2.0);
        let square = |half: f64| vec![Region2 { outer: rect(-half, -half, half, half), holes: vec![] }];
        let stock = offset_regions_until(&kernel, &square(40.0), r, Stop::NEVER).unwrap();
        for corner in [0.0, 5.0, 12.0] {
            // The area the tool's center may be in: 60 to each side.
            let centres =
                if corner > 0.0 { offset_regions_until(&kernel, &square(60.0 - corner), corner, Stop::NEVER).unwrap() } else { square(60.0) };
            let air = kernel.region_boolean(&centres, &stock, BoolOp::Cut, BOOLEAN_TOLERANCE).unwrap();
            let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
            let radii = helix_radii(None, cutter, true);
            let made = plan_centres(&kernel, centres, cutter, ae, Ways::of(&radii), FrontStyle::Sharp, true, Stop::NEVER, &|_| {}, None, Some(&air));
            let first = made.unwrap().pieces.remove(0).fronts.remove(0);
            assert!((first.width - ae).abs() < 1e-9, "corner {corner}: the first pass is {} wide", first.width);
        }
    }

    /// The wall a pass ran along is found where the pass runs on past its end, or it past the pass's.
    #[test]
    fn a_wall_counts_as_run_where_a_pass_lies_on_it_whichever_is_longer() {
        let line = |a: f64, b: f64, y: f64| Seg2::Line { a: Vec2::new(a, y), b: Vec2::new(b, y) };
        let arc = |start: f64, sweep: f64, radius: f64| Seg2::Arc { center: Vec2::new(0.0, 0.0), radius, start, sweep };
        let on = |w: Seg2, s: Seg2| shares_run(&w, &[(s, run_box(&s))]);
        let near = |got: Vec<(f64, f64)>, want: &[(f64, f64)]| {
            assert_eq!(got.len(), want.len(), "{got:?} against {want:?}");
            assert!(got.iter().zip(want).all(|(g, w)| (g.0 - w.0).abs() < 1e-6 && (g.1 - w.1).abs() < 1e-6), "{got:?} against {want:?}");
        };
        let wall = line(0.0, 10.0, 0.0);
        near(on(wall, line(2.0, 4.0, 0.0)), &[(0.2, 0.4)]);
        near(on(wall, line(-3.0, 12.0, 0.0)), &[(0.0, 1.0)]);
        near(on(wall, line(12.0, 6.0, 0.0)), &[(0.6, 1.0)]);
        near(on(wall, line(10.0, 20.0, 0.0)), &[]);
        near(on(wall, line(-3.0, 12.0, 0.01)), &[]);
        near(on(wall, Seg2::Line { a: Vec2::new(5.0, -5.0), b: Vec2::new(5.0, 5.0) }), &[]);
        let round = arc(0.0, 2.0, 5.0);
        near(on(round, arc(-1.0, 4.0, 5.0)), &[(0.0, 1.0)]);
        near(on(round, arc(3.0, -2.0, 5.0)), &[(0.5, 1.0)]);
        // A pass round the back that takes in both ends of the wall, and one of another radius.
        near(on(arc(0.0, 4.0, 5.0), arc(3.0, std::f64::consts::TAU - 2.0, 5.0)), &[(0.0, 0.25), (0.75, 1.0)]);
        near(on(round, arc(-1.0, 4.0, 5.1)), &[]);
    }

    /// Round a stock with its corners off, the walls are open runs cut short at the stock's edge: the
    /// last passes ran along all of each, so none is run again.
    #[test]
    fn walls_cut_short_at_the_stocks_edge_are_not_run_twice() {
        let kernel = solidcraft_kernel::backend::Solidcore;
        let (r, ae) = (5.0, 2.0);
        let square = |half: f64| Region2 { outer: rect(-half, -half, half, half), holes: vec![] };
        // The part 60 square with .5 left on it, in a round blank its corners stand out of.
        for blank in [38.0, 41.0, 42.0, 42.5] {
            let wall = offset_regions_until(&kernel, &[square(30.5)], r, Stop::NEVER).unwrap();
            let stock = [Region2 {
                outer: Loop2 {
                    segs: split_full_circles(vec![Seg2::Arc {
                        center: Vec2::new(0.0, 0.0),
                        radius: blank,
                        start: 0.0,
                        sweep: std::f64::consts::TAU,
                    }]),
                },
                holes: vec![],
            }];
            let stock = kernel.region_boolean(&stock, &[square(32.0)], BoolOp::Intersect, BOOLEAN_TOLERANCE).unwrap();
            let reach = offset_regions_until(&kernel, &stock, r, Stop::NEVER).unwrap();
            let centres = kernel.region_boolean(&[square(42.0)], &wall, BoolOp::Cut, BOOLEAN_TOLERANCE).unwrap();
            let air = kernel.region_boolean(&centres, &reach, BoolOp::Cut, BOOLEAN_TOLERANCE).unwrap();
            let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
            let radii = helix_radii(None, cutter, true);
            let made = plan_centres(&kernel, centres, cutter, ae, Ways::of(&radii), FrontStyle::Sharp, true, Stop::NEVER, &|_| {}, None, Some(&air))
                .unwrap();
            for piece in &made.pieces {
                let again: f64 = piece.ring.iter().flat_map(|c| &c.segs).map(|s| s.length()).sum();
                assert!(piece.unreached.is_none() && !piece.fronts.is_empty());
                assert!(again < 1.0, "blank {blank}: {again} mm of wall run again");
            }
        }
    }

    /// Where the fronts close in on the middle of a plain top, a flat end cuts the floor its centre
    /// never went over; a rounded corner leaves a ridge there, named once it is higher than
    /// [`FLOOR_RIDGE_LEAST`] and than the ridges between passes (Verify Vera, 2026-12-23). The ridge
    /// is worked out by hand from how far the spot's points are from the last front: a corner `c`
    /// stands `c - sqrt(c² - d²)` over the floor `d` past its flat.
    #[test]
    fn a_rounded_corner_leaves_a_ridge_where_the_fronts_close_in() {
        let kernel = solidcraft_kernel::backend::Solidcore;
        let (r, ae) = (10.16, 2.032);
        let part = |x0: f64, y0: f64, x1: f64, y1: f64| Region2 { outer: rect(x0, y0, x1, y1), holes: vec![] };
        // How far the closed-in spots' middles are from where the tool's centre went.
        let farthest = |p: &Piece| {
            let edges = boundary_segs(&p.fronts[p.closed_by].region);
            let mut far = 0.0f64;
            for spot in &p.closed_in {
                let (lo, hi) = crate::rough3d::extent_of(std::slice::from_ref(spot)).unwrap();
                for i in 0..=200 {
                    for j in 0..=200 {
                        let q = Vec2::new(lo[0] + (hi[0] - lo[0]) * i as f64 / 200.0, lo[1] + (hi[1] - lo[1]) * j as f64 / 200.0);
                        if spot.contains(q) {
                            far = far.max(edges.iter().map(|e| e.distance_to(q)).fold(f64::INFINITY, f64::min));
                        }
                    }
                }
            }
            far
        };
        // Named, by the corner's place in the list.
        let (mut named, mut quiet) = ([0; 3], [0; 3]);
        // Tops 121.92 long with 1.016 of stock on their sides, room for the tool all round.
        for wide in [81.28, 82.4, 83.5, 84.6] {
            let centres = part(-15.0, -15.0, wide + 15.0, 136.92);
            let stock = offset_regions_until(&kernel, &[part(-1.016, -1.016, wide + 1.016, 122.936)], r, Stop::NEVER).unwrap();
            let air = kernel.region_boolean(std::slice::from_ref(&centres), &stock, BoolOp::Cut, BOOLEAN_TOLERANCE).unwrap();
            let plan = |corner: f64| {
                let cutter = Cutter { radius: r, centre_cutting: None, corner };
                let radii = helix_radii(None, cutter, true);
                let made = plan_centres(
                    &kernel,
                    vec![centres.clone()],
                    cutter,
                    ae,
                    Ways::of(&radii),
                    FrontStyle::Sharp,
                    true,
                    Stop::NEVER,
                    &|_| {},
                    None,
                    Some(&air),
                );
                made.unwrap().pieces.remove(0)
            };
            let flat = plan(0.0);
            assert!(flat.unreached.is_none() && flat.ridge.is_none(), "{wide}: {:?} {:?}", flat.unreached, flat.ridge);
            let far = farthest(&flat);
            // A bull nose with room to spare, one nearly a ball, and a ball.
            for (k, corner) in [0.8, r - 0.3, r].into_iter().enumerate() {
                let past = (far - (r - corner)).clamp(0.0, corner);
                let ridge = corner - (corner * corner - past * past).sqrt();
                let expected = ridge > FLOOR_RIDGE_LEAST && far > 0.53 * ae;
                let made = plan(corner);
                assert_eq!(made.ridge.is_some(), expected, "{wide}, corner {corner}: ridge {ridge}, {far} off");
                if expected {
                    named[k] += 1
                } else {
                    quiet[k] += 1
                }
                // The tool cut there all the same: the passes and the finish ring are the flat tool's.
                assert!(made.unreached.is_none() && made.fronts == flat.fronts && made.ring == flat.ring);
            }
        }
        assert!(named[0] == 0 && named[1] > 0 && named[2] > 0 && quiet[2] > 0, "{named:?} {quiet:?}");

        // With a straight channel off its side, cut in circles after the fronts, the ridge in the
        // middle of the top is named the same.
        let mut told = 0;
        for wide in [82.4, 83.5, 84.6] {
            let (x, y) = (wide + 15.0, 136.92);
            let corners = [(-15.0, -15.0), (x, -15.0), (x, 57.0), (x + 80.0, 57.0), (x + 80.0, 63.0), (x, 63.0), (x, y), (-15.0, y)];
            let slotted = Region2 { outer: Loop2::polygon(&corners.map(|(x, y)| Vec2::new(x, y))), holes: vec![] };
            let stock = offset_regions_until(&kernel, &[part(-1.016, -1.016, wide + 1.016, 122.936)], r, Stop::NEVER).unwrap();
            let air = kernel.region_boolean(&[part(-15.0, -15.0, x, y)], &stock, BoolOp::Cut, BOOLEAN_TOLERANCE).unwrap();
            for corner in [0.0, r] {
                let cutter = Cutter { radius: r, centre_cutting: None, corner };
                let radii = helix_radii(None, cutter, true);
                let made = plan_centres(
                    &kernel,
                    vec![slotted.clone()],
                    cutter,
                    ae,
                    Ways::of(&radii),
                    FrontStyle::Sharp,
                    true,
                    Stop::NEVER,
                    &|_| {},
                    None,
                    Some(&air),
                );
                let made = made.unwrap().pieces.remove(0);
                assert!(made.unreached.is_none() && made.fronts.len() > made.closed_by + 1, "circles go up the channel");
                let expected = corner > 0.0 && farthest(&made) > 0.53 * ae;
                assert_eq!(made.ridge.is_some(), expected, "{wide}, corner {corner}: {} off", farthest(&made));
                told += usize::from(expected);
            }
        }
        assert!(told > 0);
    }

    /// A pass eased onto where it leaves the wall is cut from its own start when its link is
    /// refused and the tool lifts to it: the tool lands there, and a move written from the pass's
    /// second piece would run across, or be an arc off its circle (Verify Vera, 2026-12-23).
    #[test]
    fn a_pass_lifted_to_is_cut_from_its_own_start() {
        use solidcraft_cam_model::MoveKind;
        let kernel = solidcraft_kernel::backend::Solidcore;
        let l = Loop2::polygon(&[(0.0, 0.0), (60.0, 0.0), (60.0, 18.0), (30.0, 18.0), (30.0, 40.0), (0.0, 40.0)].map(|(x, y)| Vec2::new(x, y)));
        let cutter = Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 };
        let feeds = Feeds {
            spindle_rpm: 8000.0,
            cutting: 1000.0,
            plunge: 300.0,
            ramp: 500.0,
            coolant: Default::default(),
            feed_plane: None,
            light_cuts: 1.5,
            both_ways: false,
            link: None,
        };
        let passes = Passes {
            top: 0.0,
            bottom: -2.0,
            stepdown: 2.0,
            stepover: 4.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 15.0,
            retract_height: 5.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        };
        let run = |refuse: bool| {
            crate::pocket::REFUSE_LINKS.with(|c| c.set(refuse));
            let made = adaptive(&kernel, &[Region2 { outer: l.clone(), holes: vec![] }], cutter, &passes, 4.0, &feeds, Stop::NEVER);
            crate::pocket::REFUSE_LINKS.with(|c| c.set(false));
            let moves = made.expect("a path").0;
            let lifts = moves.windows(2).filter(|w| w[0].to[2] < 0.0 && w[1].to[2] > 0.0).count();
            let mut pieces = Vec::new();
            for w in moves.windows(2) {
                let [a, b] = [w[0].to, w[1].to].map(|p| Vec2::new(p[0], p[1]));
                if let MoveKind::Arc { center, .. } = &w[1].kind {
                    let c = Vec2::new(center[0], center[1]);
                    assert!((a.dist(c) - b.dist(c)).abs() < 1e-6, "an arc from {a:?} to {b:?} about {c:?}");
                }
                if w[1].role == solidcraft_cam_model::MoveRole::Cut && (w[0].to[2] - w[1].to[2]).abs() < 1e-9 {
                    pieces.push((a, b));
                }
            }
            (lifts, pieces)
        };
        let ((linked, had), (lifted, cut)) = (run(false), run(true));
        assert!(lifted > linked, "{lifted} lifts, {linked} with links");
        // The same passes, and with them the step along the wall that an eased pass leaves out.
        let wall = |p: Vec2| l.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min) - cutter.radius;
        let mut along = 0.0;
        for (a, b) in cut {
            if !had.iter().any(|(c, d)| c.dist(a) < 1e-6 && d.dist(b) < 1e-6) {
                assert!([a, b, a.lerp(b, 0.5)].iter().all(|p| wall(*p).abs() < 1e-6), "a cut of its own from {a:?} to {b:?}");
                along += a.dist(b);
            }
        }
        assert!(along > 1.0 && along < WALL_RUN * 4.0, "{along} mm along the wall");
    }

    /// Cut both ways, a pass turned round starts a step inside standing stock: where its link is
    /// refused and the tool lifts to it, it climbs, and is come down to on floor already cut.
    #[test]
    fn a_pass_lifted_to_is_not_cut_the_other_way_round() {
        let kernel = solidcraft_kernel::backend::Solidcore;
        // Stock against a wall along y = 0, open on its other three sides.
        let (r, ae, w) = (5.0, 1.5, 100.0);
        let area = |x0: f64, y0: f64, x1: f64, y1: f64| vec![Region2 { outer: rect(x0, y0, x1, y1), holes: vec![] }];
        let tc = area(-3.0 * r, r, w + 3.0 * r, 30.0 + 1.5 * r);
        let beside = area(-3.0 * r - 1.0, 0.0, w + 3.0 * r + 1.0, 30.0 + r + 0.01);
        let air = kernel.region_boolean(&tc, &beside, BoolOp::Cut, 1e-6).unwrap();
        let material = area(-3.0 * r, 0.0, w + 3.0 * r, 30.0);
        let entry = Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
        let run = |refuse: bool, both_ways: bool| {
            let feeds = Feeds {
                spindle_rpm: 8000.0,
                cutting: 1000.0,
                plunge: 300.0,
                ramp: 500.0,
                coolant: Default::default(),
                feed_plane: None,
                light_cuts: 1.5,
                both_ways,
                link: None,
            };
            crate::pocket::REFUSE_LINKS.with(|c| c.set(refuse));
            let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
            let made = clear_level_air(
                &kernel,
                Area::ToolCentre(&tc),
                Some(&material),
                cutter,
                -2.0,
                ae,
                &feeds,
                &entry,
                FrontStyle::default(),
                Stop::NEVER,
                &|_| {},
                None,
                Some(&air),
            );
            crate::pocket::REFUSE_LINKS.with(|c| c.set(false));
            let moves = made.expect("a path").0;
            let along = |back: bool| {
                let cut = moves.windows(2).filter(|m| m[1].role == solidcraft_cam_model::MoveRole::Cut && m[0].to[2] == m[1].to[2]);
                cut.map(|m| m[1].to[0] - m[0].to[0]).filter(|d| (*d < 0.0) == back).map(f64::abs).sum::<f64>()
            };
            (along(false), along(true))
        };
        let (climb, both, lifted) = (run(false, false), run(false, true), run(true, true));
        assert!(climb.1 < 1.0 || climb.0 < 1.0, "one way {climb:?}");
        assert!(both.0.min(both.1) > 0.25 * (both.0 + both.1), "both ways {both:?}");
        assert!((lifted.0 - climb.0).abs() < 1.0 && (lifted.1 - climb.1).abs() < 1.0, "lifted to: {lifted:?}, one way {climb:?}");
    }

    /// Every link refused, so each pass and each finish ring round an island is come down to: with a
    /// wide shank fast only where all of it is clear, or where the tool has run. With no such place in
    /// the air the first way down is at the plunge feed too.
    #[test]
    fn with_a_wide_shank_every_way_down_is_fast_only_where_it_is_clear() {
        let kernel = solidcraft_kernel::backend::Solidcore;
        let one = |x0: f64, y0: f64, x1: f64, y1: f64| Region2 { outer: rect(x0, y0, x1, y1), holes: vec![] };
        let (r, ae) = (5.0, 1.5);
        // Stock 100 by 60 with an island in it, open on all four sides.
        let islands = |off: f64| rect(40.0 - off, 25.0 - off, 60.0 + off, 35.0 + off).reversed();
        let tc = vec![Region2 { outer: rect(-15.0, -15.0, 115.0, 75.0), holes: vec![islands(r)] }];
        let material = vec![Region2 { outer: rect(0.0, 0.0, 100.0, 60.0), holes: vec![islands(0.0)] }];
        let air = kernel.region_boolean(&tc, &[one(-r - 0.01, -r - 0.01, 105.01, 65.01)], BoolOp::Cut, 1e-6).unwrap();
        let entry = Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
        let feeds = Feeds {
            spindle_rpm: 8000.0,
            cutting: 1000.0,
            plunge: 300.0,
            ramp: 500.0,
            coolant: Default::default(),
            feed_plane: None,
            light_cuts: 1.5,
            both_ways: false,
            link: None,
        };
        let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
        for (what, land) in [("a strip", vec![one(110.0, -15.0, 115.0, 75.0)]), ("nowhere", vec![one(300.0, 0.0, 310.0, 10.0)])] {
            crate::pocket::REFUSE_LINKS.with(|c| c.set(true));
            let (style, kept) = (FrontStyle::default(), Kept::default());
            let ways = (Some(&air[..]), Some(&land[..]));
            let area = Area::ToolCentre(&tc);
            let made =
                clear_level_landing(&kernel, area, Some(&material), cutter, -6.0, ae, &feeds, &entry, style, Stop::NEVER, &|_| {}, None, ways, &kept);
            crate::pocket::REFUSE_LINKS.with(|c| c.set(false));
            let moves = made.expect("a path").moves;
            let (mut been, mut downs, mut fast): (Vec<Vec2>, usize, usize) = Default::default();
            for m in moves.windows(2) {
                let (a, b) = (Vec2::new(m[0].to[0], m[0].to[1]), Vec2::new(m[1].to[0], m[1].to[1]));
                if m[1].to[2] > -5.99 {
                    continue;
                }
                if m[0].to[2] > -5.99 {
                    downs += 1;
                    let slow = m[0].to[2] > -0.01 && m[1].kind != solidcraft_cam_model::MoveKind::Rapid && m[1].feed <= feeds.plunge + 1e-9;
                    let clear = depth_in(&crate::place::Places::new(&land[0]), &boundary_segs(&land), b) >= -1e-9;
                    let was = been.iter().any(|p| p.dist(b) <= 0.3);
                    assert!(slow || clear || was, "{what}: fast down at {b:?}, way down {downs}");
                    fast += usize::from(!slow);
                }
                let n = (a.dist(b) / 0.5).ceil().max(1.0) as usize;
                been.extend((0..=n).map(|i| a.lerp(b, i as f64 / n as f64)));
            }
            assert!(downs > 3 && fast > 0, "{what}: {downs} ways down, {fast} fast");
        }
    }

    #[test]
    fn the_quick_look_for_a_post_never_calls_standing_stock_cut() {
        // Stock from x 10 to 10 + w, cut to its far edge by one pass there, by a tool of radius 5:
        // past w = 10 a strip w - 10 wide stands down the middle.
        let kernel = solidcraft_kernel::backend::Solidcore;
        let (prev, r) = ([Region2 { outer: rect(0.0, 0.0, 10.0, 60.0), holes: vec![] }], 5.0);
        let mut quick = 0;
        for (w, stands) in [(4.0, false), (8.0, false), (9.9, false), (10.1, true), (12.0, true)] {
            let next = [Region2 { outer: rect(0.0, 0.0, 10.0 + w, 60.0), holes: vec![] }];
            let swept = boundary_segs(&[prev[0].clone(), next[0].clone()]);
            for at in (0..13).flat_map(|i| (0..5).map(move |j| Vec2::new(10.0 + w * f64::from(j) / 4.0, 5.0 * f64::from(i)))) {
                let exact = uncut_area_near(&kernel, &next, &prev, &swept, at, r, 2.0 * r).unwrap();
                let cut = plainly_cut(&prev, &next, &swept, &swept, at, r);
                assert!(!cut || exact <= POST_LEAST, "{w} at {at:?}: {exact} mm2 stands");
                quick += usize::from(cut);
                assert!(stands || exact <= POST_LEAST, "{w} at {at:?}: {exact} mm2 stands");
            }
        }
        // And it is of use: it settles every look at 4 and 8, all but the closest fit.
        assert!(quick >= 130, "{quick} settled");
    }

    #[test]
    fn a_left_turn_between_passes_moves_is_rounded_to_the_radius_asked() {
        // A square corner: the rounding touches each line one radius back from the corner.
        let a = Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(10.0, 0.0) };
        let b = Seg2::Line { a: Vec2::new(10.0, 0.0), b: Vec2::new(10.0, 10.0) };
        let (a2, arc, b2) = fillet_left(a, b, 1.0).unwrap();
        assert!(a2.end().dist(Vec2::new(9.0, 0.0)) < 1e-9 && b2.start().dist(Vec2::new(10.0, 1.0)) < 1e-9);
        let Seg2::Arc { center, radius, sweep, .. } = arc else { panic!("{arc:?}") };
        assert!(center.dist(Vec2::new(9.0, 1.0)) < 1e-9 && (radius - 1.0).abs() < 1e-12 && (sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert!(arc.start().dist(a2.end()) < 1e-9 && arc.end().dist(b2.start()) < 1e-9);
        // A right turn (into the stock) and a corner too short for the radius are left.
        let right = Seg2::Line { a: Vec2::new(10.0, 0.0), b: Vec2::new(10.0, -10.0) };
        assert!(fillet_left(a, right, 1.0).is_none());
        let short = Seg2::Line { a: Vec2::new(10.0, 0.0), b: Vec2::new(10.0, 0.5) };
        assert!(fillet_left(a, short, 1.0).is_none());
        // A line into an arc turning off it (a front leaving a wall): the rounding meets both.
        let off = Seg2::Arc { center: Vec2::new(10.0, 10.0), radius: 10.0, start: -std::f64::consts::FRAC_PI_2, sweep: 1.0 };
        let wall = Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(10.0, 0.0) };
        assert!(fillet_left(wall, off, 1.0).is_none(), "tangent already: no turn to round");
        let steep = Seg2::Arc { center: Vec2::new(5.0, 10.0), radius: (25.0f64 + 100.0).sqrt(), start: (-10.0f64).det_atan2(5.0), sweep: 0.8 };
        let (w2, arc, s2) = fillet_left(wall, steep, 0.6).unwrap();
        assert!(arc.start().dist(w2.end()) < 1e-9 && arc.end().dist(s2.start()) < 1e-9);
        let (ta, tb) = (arc.end_tangent().normalized().unwrap(), s2.start_tangent().normalized().unwrap());
        assert!(ta.dot(tb) > 1.0 - 1e-9, "the rounding runs on into the arc");
    }

    /// A strip of stock with the air all along one side is no slot; a slot whose one wall ends part
    /// way, or with air on the left at one end and the right at the other, still is.
    #[test]
    fn a_narrow_strip_is_open_only_with_air_along_nearly_all_of_the_same_side() {
        let one = |outer: Loop2| Region2 { outer, holes: vec![] };
        let strip = one(rect(0.0, 0.0, 40.0, 2.0));
        let axis = long_axis(&strip);
        let below = |x0: f64, x1: f64| one(rect(x0, -5.0, x1, 0.2));
        let above = |x0: f64, x1: f64| one(rect(x0, 1.8, x1, 7.0));
        let open = |air: &[Region2]| open_sided(&solidcraft_kernel::backend::Solidcore, &strip, &axis, air).unwrap();
        assert!(open(&[below(-1.0, 41.0)]));
        assert!(open(&[above(-1.0, 41.0)]));
        assert!(open(&[below(6.0, 41.0)]), "nearly all of it");
        assert!(!open(&[below(-1.0, 25.0)]), "one wall ends part way");
        assert!(!open(&[below(-1.0, 21.0), above(19.0, 41.0)]), "half on either side");
        assert!(!open(&[]));
        // The axis in the stock at two of the places only: too few to say.
        let ring = Region2 { outer: rect(0.0, 0.0, 40.0, 2.0), holes: vec![rect(10.0, 0.5, 38.0, 1.5).reversed()] };
        assert!(!open_sided(&solidcraft_kernel::backend::Solidcore, &ring, &axis, &[below(-1.0, 41.0)]).unwrap());
    }

    /// A way round an island between its ends and middle can cross a strip of stock not cut yet:
    /// it was looked at in three places and run at the link feed through it (row 39 of the SurfCAM
    /// comparison).
    #[test]
    fn a_way_over_a_strip_of_stock_between_its_middle_and_its_end_is_not_a_fast_one() {
        let swept = |strip: f64| [rect(-1.0, -1.0, 24.0, 1.0), rect(24.0 + strip, -1.0, 41.0, 1.0)].map(|outer| Region2 { outer, holes: vec![] });
        let way = [Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(40.0, 0.0) }];
        assert!(!hug_swept(&solidcraft_kernel::backend::Solidcore, &swept(2.0), &way).unwrap());
        assert!(!hug_swept(&solidcraft_kernel::backend::Solidcore, &swept(0.6), &way).unwrap());
        assert!(hug_swept(&solidcraft_kernel::backend::Solidcore, &swept(0.0), &way).unwrap());
    }

    /// Beside a pass that starts in a corner: down on a pass already run, never through the wall.
    #[test]
    fn a_crumb_in_a_corner_is_entered_from_a_pass_already_run() {
        let k = solidcraft_kernel::backend::Solidcore;
        // An L: its inside corner at 10, 10. The pass ran up to it along the bottom leg.
        let l = Region2 {
            outer: Loop2::polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 10.0), (10.0, 10.0), (10.0, 20.0), (0.0, 20.0)].map(|(x, y)| Vec2::new(x, y))),
            holes: vec![],
        };
        let q = Vec2::new(9.0, 11.0);
        let run = |x0: f64, x1: f64, y: f64| Seg2::Line { a: Vec2::new(x0, y), b: Vec2::new(x1, y) };
        let from = |ran: &[Seg2], reach: f64| pass_beside(&k, ran, std::slice::from_ref(&l), q, reach).unwrap();
        // Nearest is 10.5, 9.9, whose way to the crumb clips the corner; the pass's end does not.
        assert_eq!(from(&[run(10.5, 14.0, 9.9), run(5.0, 9.0, 9.0)], 5.0), Some(Vec2::new(9.0, 9.0)));
        assert_eq!(from(&[run(10.5, 14.0, 9.9)], 5.0), None);
        assert_eq!(from(&[run(5.0, 9.0, 9.0)], 1.5), None);
        assert_eq!(from(&[], 5.0), None);
    }

    /// The way down beside a pass: on the pass's start where that is over cut floor, else on the cut
    /// floor nearest it, straight across from there; never through what the way must stay out of.
    #[test]
    fn a_pass_beside_cut_floor_is_entered_from_that_floor() {
        let k = solidcraft_kernel::backend::Solidcore;
        let one = |x0: f64, x1: f64| [Region2 { outer: rect(x0, -10.0, x1, 10.0), holes: vec![] }];
        let (cut, all) = (one(0.0, 10.0), one(0.0, 30.0));
        let on = Vec2::new(5.0, 1.0);
        assert_eq!(floor_beside(&k, &cut, &all, on, 5.0).unwrap(), Some(on));
        let beside = floor_beside(&k, &cut, &all, Vec2::new(12.0, 3.0), 5.0).unwrap().unwrap();
        // A hair inside the cut floor's edge (`nearest_inside`), not on it.
        assert!(beside.x <= 10.0 && beside.dist(Vec2::new(10.0, 3.0)) < 0.05, "{beside:?}");
        // A gap the way across would leave the area through: no way down there.
        let apart = [one(0.0, 11.0), one(11.5, 30.0)].concat();
        assert_eq!(floor_beside(&k, &cut, &apart, Vec2::new(12.0, 3.0), 5.0).unwrap(), None);
        assert_eq!(floor_beside(&k, &[], &all, on, 5.0).unwrap(), None);
        // Farther across than asked: the way there would be a cut of its own.
        assert_eq!(floor_beside(&k, &cut, &all, Vec2::new(12.0, 3.0), 1.5).unwrap(), None);
    }

    /// On a very big block Stop waited for every pass left to be made ready to
    /// measure (9 s, a blank saved 157 in long, 2026-12-24).
    #[test]
    fn a_stop_is_heard_before_a_pass_is_made_ready_to_measure() {
        let stopped = std::sync::atomic::AtomicBool::new(true);
        // The radius is no use, which is only found once the work has begun.
        let got = measure_front(&solidcraft_kernel::backend::Solidcore, &Laid::new(&[], 0.0), &[], 0, &[], 0.0, 1.0, Stop::on(&stopped));
        assert!(matches!(got, Err(ToolpathError::Cancelled)), "{got:?}");
    }

    #[test]
    fn the_entry_is_found_deep_in_the_piece_by_exact_distances() {
        // A square: the middle, half the side deep.
        let square = Region2 { outer: rect(0.0, 0.0, 40.0, 40.0), holes: vec![] };
        let found = deepest_point(&square, 3.0, Stop::NEVER).unwrap();
        let (c, d) = found[0];
        assert!(c.dist(Vec2::new(20.0, 20.0)) < 0.5 && (d - 20.0).abs() < 0.5, "{c:?} {d}");
        assert!(found.iter().all(|&(p, d)| (depth_in(&crate::place::Places::new(&square), &square.outer.segs, p) - d).abs() < 1e-12));
        // A long strip: the middle of its centre line, not an end of it.
        let strip = Region2 { outer: rect(0.0, 0.0, 200.0, 4.0), holes: vec![] };
        let (c, d) = deepest_point(&strip, 1.0, Stop::NEVER).unwrap()[0];
        assert!((c.x - 100.0).abs() < 2.0 && (d - 2.0).abs() < 0.1, "{c:?} {d}");
        // A plate with a round island in the middle: beside the island, never in it.
        let plate = Region2 { outer: rect(0.0, 0.0, 100.0, 60.0), holes: vec![Loop2::circle(Vec2::new(50.0, 30.0), 20.0).reversed()] };
        for (c, d) in deepest_point(&plate, 3.0, Stop::NEVER).unwrap() {
            assert!(c.dist(Vec2::new(50.0, 30.0)) > 20.0 + d - 1e-9 && d > 10.0, "{c:?} {d}");
        }
        // The helix radius: the first that fits; none fits a strip narrower than the smallest.
        assert_eq!(entry(&strip, 1.0, Ways::of(&[3.0, 1.5]), Stop::NEVER).unwrap().1, 1.5);
        let narrow = Region2 { outer: rect(0.0, 0.0, 200.0, 2.0), holes: vec![] };
        assert!(matches!(entry(&narrow, 1.0, Ways::of(&[3.0, 1.5]), Stop::NEVER), Err(ToolpathError::NoEntry { .. })));
    }

    /// Three spots of cut floor round a place, each a hair nearer it than the round: no circle of the round
    /// goes over the middle, nor to it from any of the spots. That is no floor to cut before the rest.
    #[test]
    fn a_crumb_the_round_leaves_far_from_the_front_is_no_part_of_it() {
        let round = 3.0;
        let spots: Vec<Region2> = [60.0f64, 180.0, 300.0]
            .map(|a| Region2 { outer: Loop2::circle(Vec2::from_angle(a.to_radians()) * round, 0.02 * round), holes: vec![] })
            .to_vec();
        let middle = |of: &[Region2]| of.iter().any(|g| g.outer.contains(Vec2::new(0.0, 0.0)));
        let closed = crate::close::closed(&spots, round).expect("an exact closing");
        assert!(closed.len() == 4 && middle(&closed), "{} pieces", closed.len());
        assert_eq!(beside_the_front(closed, &spots).len(), 3);
        let piece = [Region2 { outer: rect(-20.0, -20.0, 40.0, 40.0), holes: vec![] }];
        let mut walls = ThinWalls { half: 0.0, least: 1.0, room: None, sides: None, piece_closed: None };
        let kernel = solidcraft_kernel::backend::Solidcore;
        let ((next, _), ..) = settled(&kernel, (spots.clone(), Vec::new()), &[], &piece, &mut walls, round, Stop::NEVER).unwrap();
        assert!(next.len() == 3 && !middle(&next), "{} pieces", next.len());
    }
}
