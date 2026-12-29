//! 2D chamfer: a pointed tool (chamfer mill, spot drill, countersink) runs round the top edges
//! of a region and cuts a chamfer of a given width into them.
//!
//! The tool is a cone of half angle `a` (half its included tip angle) from a flat of radius `f` at
//! its tip (0 for a sharp one). With its tip `h` below the top face and its axis `d` from an edge,
//! the cone meets the top face on a circle of radius `f + h tan a`, so it cuts `f + h tan a - d`
//! into the part there, and it meets the edge's wall `(d - f) / tan a` above its tip. For a chamfer
//! `w` wide whose wall leg ends `tip_offset` above the tip (so the tip never rides the corner):
//!
//! - `h = w / tan a + tip_offset` and `d = f + tip_offset * tan a`,
//!
//! so the tool centre runs on the region grown by `d` (exact, through [`crate::offset`]). Every
//! loop of the region is chamfered: the outer one from outside, each hole from inside it. A hole
//! picked on its own comes as an *opening* (the area its loop encloses, material outside): the
//! tool centre runs on the opening shrunk by `d`, inside it.
//!
//! A hole narrower than `2d` across, or a notch narrower than `2d`, has no room for the tool
//! centre: growing the region closes it and that edge goes unchamfered. It is left uncut and
//! named, one [`FindingKind::TooNarrow`] per loop (George, 2026-12-05: cut what is safe, name the
//! rest); refused only when no edge at all can be chamfered. An edge is reached when its middle
//! lies within `d` of the tool's path (exact: it must not be inside the grown region shrunk by a
//! little more than `d`).
//!
//! The tip goes `w / tan a + tip_offset` below the top face. The model carries no wall heights
//! yet, so an edge whose wall is shorter than that (a shallow step, thin sheet) has its floor cut
//! by the tip; check the depth against the part until it does. Each loop is entered straight down
//! at the start of its lead, a little off its edge, and led on and off by an arc where there is room
//! ([`crate::comp::leads_at`]), else straight down beside the edge.

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{EdgeProfile, Finding, FindingKind, Move, Tool, ToolKind};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{check_regions, restart_loop, split_full_circles};
use crate::offset::offset_regions_until;
use crate::open_chain::{self, OpenChain};
use crate::{Feeds, Loop2, Stop, ToolpathError};

/// How much farther than the centre offset (mm) an edge may be from the tool's path before it
/// counts as unreached: rounding, not geometry.
const REACH_SLACK: f64 = 1e-6;

/// How far (mm) the part's section just under a picked edge may be from the edge itself: read a hair lower
/// and to the body's own tolerance, on a chamfer already modelled too.
const READ_OFF: f64 = 0.05;

/// Edges nearer in height than this (mm) are at one level.
const SAME_LEVEL: f64 = 1e-3;

/// How near a picked edge a point is on it (mm).
const ON_EDGE: f64 = 1e-6;

/// How many places along each piece of a way on or off are held against the edges not picked.
const LEAD_LOOKS: usize = 16;

/// How far `p` is from the nearest side of `regions` (infinite with none).
fn distance_to_sides(regions: &[Region2], p: Vec2) -> f64 {
    regions.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min)
}

/// Heights the chamfer uses (absolute Z).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChamferHeights {
    /// The top face the edges are on.
    pub top: f64,
    pub retract: f64,
    pub clearance: f64,
}

/// The tip depth below the top and the tool-centre offset from the edges for a chamfer `width`
/// wide with the tip `tip_offset` below the chamfer's wall leg, for a tool of half angle
/// `half_angle` and cutting radius `radius` whose tip is a flat of radius `flat` ([`tip_flat`]).
pub fn chamfer_geometry(width: f64, tip_offset: f64, half_angle: f64, radius: f64, flat: f64) -> Result<(f64, f64), ToolpathError> {
    if !(width.is_finite() && width > 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer width", value: width });
    }
    if !(tip_offset.is_finite() && tip_offset >= 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer tip offset", value: tip_offset });
    }
    if !(half_angle.is_finite() && half_angle > 1e-3 && half_angle < std::f64::consts::FRAC_PI_2 - 1e-3) {
        return Err(ToolpathError::Parameter { name: "tool tip angle", value: 2.0 * half_angle });
    }
    if !(flat.is_finite() && flat >= 0.0) {
        return Err(ToolpathError::Parameter { name: "tool tip flat", value: flat });
    }
    let t = half_angle.tan();
    let depth = width / t + tip_offset;
    let offset = flat + tip_offset * t;
    // The cone must still be cutting where it meets the top face.
    if flat + depth * t > radius + 1e-9 {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    Ok((depth, offset))
}

/// How far below the picked edges `tool`'s tip goes at the lowest, cutting `profile` of `width`. `None`:
/// it can't cut that, which the toolpath says itself.
pub fn tip_depth(tool: &Tool, profile: EdgeProfile, width: f64, tip_offset: f64) -> Option<f64> {
    let radius = tool.diameter / 2.0;
    match tool.tip_angle {
        Some(tip) if profile.is_chamfer() => chamfer_geometry(width, tip_offset, tip / 2.0, radius, tip_flat(tool)).ok().map(|(depth, _)| depth),
        // The last step is down the wall, however fine the steps are.
        _ => edge_steps(profile, width, width / 2.0, radius, tool.corner_radius).ok()?.0.last().map(|s| s.depth),
    }
}

/// The way on and off beside a picked edge, and the picked bodies' metal it keeps off
/// ([`crate::Geometry::beside`]).
#[derive(Clone, Copy)]
pub struct WaysOn<'a> {
    pub comp: &'a crate::comp::Comp,
    pub beside: &'a [crate::fixtures::OwnSection],
    /// The width of the chamfer already on the model there: the part's own outline just under the top is
    /// that much farther from the pass.
    pub modelled: f64,
}

/// The radius of the flat at `tool`'s tip, 0 for a sharp one. A center drill's tip diameter is its
/// pilot's, no flat, as Simulate draws it.
pub fn tip_flat(tool: &Tool) -> f64 {
    if tool.kind == ToolKind::CenterDrill {
        return 0.0;
    }
    tool.tip_diameter.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0) / 2.0
}

/// Chamfer moves round every loop of `regions` with `tool` (which needs a tip angle), and a
/// finding at each loop with an edge the tool cannot reach (left uncut).
#[allow(clippy::too_many_arguments)]
pub fn chamfer<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    tool: &Tool,
    width: f64,
    tip_offset: f64,
    heights: ChamferHeights,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    chamfer_with_openings(kernel, regions, &[], tool, width, tip_offset, heights, feeds, stop)
}

/// [`chamfer`] of `regions` (material inside, chamfered from outside) and `openings` (holes
/// picked on their own: the area each loop encloses, material outside, chamfered from inside).
/// An opening narrower than `2d` across has no room for the tool centre: a
/// [`FindingKind::TooNarrow`], as for a hole of a region.
#[allow(clippy::too_many_arguments)]
pub fn chamfer_with_openings<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    openings: &[Region2],
    tool: &Tool,
    width: f64,
    tip_offset: f64,
    heights: ChamferHeights,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    chamfer_around(kernel, regions, openings, &[], tool, width, tip_offset, heights, None, (None, None), feeds, stop)
}

/// [`chamfer_with_openings`] among fixtures (cam-plan "Plan - Fixture keep-out", path
/// following): with `keep` (whose bands reach up to `heights.retract`, raised over the fixtures
/// by the caller), a loop clear of `K` at the chamfer's depth all the way round, its leads too, is cut
/// on them; any other is cut where it leaves `K`, entered straight down, and each stretch left out is named by one
/// [`FindingKind::FixtureBlocked`] with its length. `chains` are edges picked on their own, each
/// cut from its first end to its last from its air side ([`open_chain::edge_path`]). `comp` is the
/// compensation at the control; `leads` the way on and off each loop where that is off
/// ([`crate::comp::plain_leads`]).
#[allow(clippy::too_many_arguments)]
pub fn chamfer_around<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    openings: &[Region2],
    chains: &[OpenChain],
    tool: &Tool,
    width: f64,
    tip_offset: f64,
    heights: ChamferHeights,
    keep: Option<&crate::fixtures::KeepOut>,
    (comp, leads): (Option<WaysOn<'_>>, Option<WaysOn<'_>>),
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_regions(regions)?;
    check_regions(openings)?;
    if regions.is_empty() && openings.is_empty() && chains.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let Some(tip) = tool.tip_angle else {
        return Err(ToolpathError::Parameter { name: "tool tip angle (none)", value: f64::NAN });
    };
    let ChamferHeights { top, retract, clearance } = heights;
    if !(top.is_finite() && retract.is_finite() && clearance.is_finite() && retract > top && clearance >= retract) {
        return Err(ToolpathError::Parameter { name: "chamfer heights", value: retract });
    }
    let (depth, offset) = chamfer_geometry(width, tip_offset, tip / 2.0, tool.diameter / 2.0, tip_flat(tool))?;
    let mut clock = solidcraft_cam_surface::stage_times::Clock::new("2D chamfer");
    let mut findings = Vec::new();
    let (paths, centres) = centre_paths(kernel, regions, openings, chains, (offset, width + offset), top, &mut findings, stop)?;
    end_round_notes(chains, past_end(width + offset, offset), top, &mut findings);
    clock.lap("the passes beside the edges");
    let z = top - depth;
    let fence = match keep {
        Some(k) => k.at_edges(kernel, z, Some(top))?,
        None => Vec::new(),
    };
    clock.lap("what is in the way");
    let mut blocked = Vec::new();
    let mut path = Path::new(*feeds);
    path.section("chamfer", true);
    let mut log = crate::comp::CompLog::default();
    // The cone's radius `up` from the tip, and its body's over that.
    let wide = |up: f64| (tip_flat(tool) + up * (tip / 2.0).tan()).min(tool.diameter / 2.0);
    let steps = (offset, width + offset);
    let room = |l| LeadRoom::new(kernel, l, &centres, &fence, (regions, openings, chains), steps).beside(l, (top, z), wide);
    let leads = leads.filter(|_| comp.is_none()).map(room);
    let comp = comp.map(|c| (c.comp, room(c)));
    // The first place the lead's arc has no room, and the radius asked for.
    let mut straight = None;
    let outer = crate::contour::CentreLoops { loops: Vec::new(), keep: Some((centres.around, RegionPlace::Outside)), entry: None };
    let within = crate::contour::CentreLoops { loops: Vec::new(), keep: Some((centres.inside, RegionPlace::Inside)), entry: None };
    for cp in paths {
        stop.check()?;
        let led = leads.as_ref().map(|l| l.led(&cp, stop)).transpose()?;
        if let Some(room) = &leads {
            straight = straight.or_else(|| room.no_arc(led.as_ref().and_then(Option::as_ref), &cp));
        }
        if let Some(Led { on, segs, off }) = led.flatten() {
            if let Some(p) = on.first().or(segs.first()).map(|s| s.start()) {
                path.retract_and_enter(p, z, retract, clearance);
                crate::comp::cut_plain(&mut path, &on, &segs, &off, z);
            }
            continue;
        }
        let segs = cp.segs(None);
        if !fence.is_empty() {
            if comp.is_some() {
                log.lifted.get_or_insert_with(|| segs.first().map_or([0.0, 0.0, z], |s| [s.start().x, s.start().y, z]));
            }
            crate::clip::cut_outside(kernel, &mut path, &segs, cp.closed(), z, retract, clearance, &fence, &mut blocked, stop)?;
            continue;
        }
        let Some(p) = segs.first().map(|s| s.start()) else { continue };
        match (&comp, &cp) {
            (Some((c, room)), CentrePath::Round(lp, place)) => {
                let kept = if *place == RegionPlace::Inside { &within } else { &outer };
                if let Some((segs, leads)) =
                    crate::contour::comp_start(kernel, lp, kept, c, c.tool_radius, |pieces, p| room.off_metal(pieces, p, &lp.segs))?
                {
                    crate::comp::cut(&mut path, &segs, &leads, z, z, None, (retract, clearance), false)?;
                    continue;
                }
                log.missed(kept, lp, z);
            }
            (Some(_), CentrePath::Along(..)) => {
                log.open.get_or_insert([p.x, p.y, z]);
            }
            (None, _) => {}
        }
        path.retract_and_enter(p, z, retract, clearance);
        path.segs_at(&segs, z);
    }
    clock.lap("the leads and the cuts");
    clock.report();
    for (fixture, length, p) in blocked {
        findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::FixtureBlocked { fixture, length } });
    }
    findings.extend(log.findings());
    findings.extend(no_arc_note(straight, z));
    Ok((path.finish(clearance), findings))
}

/// Where the tool centre may run for an edge pass: outside `around` (the picked regions grown)
/// and inside `inside` (the picked openings shrunk).
#[derive(Default)]
struct Centres {
    around: Vec<Region2>,
    inside: Vec<Region2>,
}

/// An orange note at each end of `chains` where the edge goes on smoothly: the tool's round cuts
/// `past` it, since the tool can't stop there without that (Verify Vera, 2026-12-23).
fn end_round_notes(chains: &[OpenChain], past: f64, top: f64, findings: &mut Vec<Finding>) {
    if !(past.is_finite() && past > REACH_SLACK) {
        return;
    }
    for p in chains.iter().flat_map(open_chain::smooth_ends).flatten() {
        let text = "The picked edge goes on smoothly past this end, so the tool's round also cuts {} of what comes next. Pick that edge too, or check that it can stay";
        findings.push(Finding { at: [p.x, p.y, top], kind: FindingKind::note(text, &[past]) });
    }
}

/// The note at the first place (and the radius asked for) where a lead's arc had no room.
fn no_arc_note(straight: Option<(Vec2, f64)>, z: f64) -> Option<Finding> {
    let (p, radius) = straight?;
    let text = "The lead radius of {} does not fit beside this edge, so the tool goes on or off it straight there. A smaller lead radius may fit";
    Some(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[radius]) })
}

/// A flat, bull or ball end mill's radius `up` from its tip.
fn radius_at(radius: f64, corner: f64, up: f64) -> f64 {
    let c = corner.min(radius);
    let h = (c - up).max(0.0).min(c);
    radius - c + (c * c - h * h).max(0.0).sqrt()
}

/// How far along the edge a tool cuts past the point it stops beside: its axis `offset` from the
/// edge and its radius `radius` at the top face.
fn past_end(radius: f64, offset: f64) -> f64 {
    let offset = offset.max(0.0);
    (radius * radius - offset * offset).max(0.0).sqrt()
}

/// One path of the tool's centre at one step.
enum CentrePath {
    /// Round a whole loop, the tool's centre kept outside the grown regions or inside a shrunk
    /// opening.
    Round(Loop2, RegionPlace),
    /// Along edges picked on their own, from end to end, and which of the picked runs they are.
    Along(Vec<Seg2>, usize),
}

impl CentrePath {
    fn closed(&self) -> bool {
        matches!(self, Self::Round(..))
    }

    /// The path's segments; a loop starts at its point nearest `near`, or its own start.
    fn segs(&self, near: Option<Vec2>) -> Vec<Seg2> {
        match self {
            Self::Round(lp, _) => {
                let (i, t) = near.map_or((0, 0.0), |p| crate::contour::nearest_on(lp, p));
                split_full_circles(restart_loop(lp, i, t))
            }
            Self::Along(segs, _) => segs.clone(),
        }
    }
}

fn closest(edge: &Seg2, p: Vec2) -> Vec2 {
    edge.point_at(edge.closest_param(p))
}

/// One path with its way on and off: pieces that may be empty, end to end with it.
struct Led {
    on: Vec<Seg2>,
    segs: Vec<Seg2>,
    off: Vec<Seg2>,
}

/// Where the ways on and off at one depth have room.
struct LeadRoom<'a, K> {
    kernel: &'a K,
    leads: &'a crate::comp::Comp,
    fence: &'a [(String, Vec<Region2>)],
    /// The side the tool centre may go beside a loop: outside the grown regions and what the fence
    /// holds, inside each shrunk opening.
    outer: crate::contour::CentreLoops,
    within: crate::contour::CentreLoops,
    chains: &'a [OpenChain],
    /// Every outline of the picks, for the ends of the open runs.
    outline: Vec<Seg2>,
    /// The tool centre's offset from the edge, and the tool's radius at the top face.
    offset: f64,
    reach: f64,
    /// The outlines of the metal beside the edges, each with the tool's radius at its height.
    beside: Vec<(Seg2, f64)>,
    /// The width of the chamfer already on the model.
    modelled: f64,
}

impl<'a, K: Regions> LeadRoom<'a, K> {
    fn new(
        kernel: &'a K,
        ways: WaysOn<'a>,
        centres: &Centres,
        fence: &'a [(String, Vec<Region2>)],
        (regions, openings, chains): (&[Region2], &[Region2], &'a [OpenChain]),
        (offset, reach): (f64, f64),
    ) -> Self {
        let mut around = centres.around.clone();
        around.extend(fence.iter().flat_map(|(_, regions)| regions.iter().cloned()));
        let kept = |keep: Vec<Region2>, place| crate::contour::CentreLoops { loops: Vec::new(), keep: Some((keep, place)), entry: None };
        let mut outline = Vec::new();
        if !chains.is_empty() {
            let areas = regions.iter().chain(openings).chain(chains.iter().map(|c| &c.area));
            outline.extend(areas.flat_map(|r| r.loops()).flat_map(|l| l.segs.iter().copied()));
        }
        let (outer, within) = (kept(around, RegionPlace::Outside), kept(centres.inside.clone(), RegionPlace::Inside));
        LeadRoom { kernel, leads: ways.comp, fence, outer, within, chains, outline, offset, reach, beside: Vec::new(), modelled: 0.0 }
    }

    /// With the metal beside edges at `top` that `ways` holds to keep off, for a tip at `z` and a tool
    /// `wide(h)` in radius `h` over it.
    fn beside(mut self, ways: WaysOn<'_>, (top, z): (f64, f64), wide: impl Fn(f64) -> f64) -> Self {
        self.modelled = if ways.modelled.is_finite() { ways.modelled.max(0.0) } else { 0.0 };
        for s in ways.beside.iter().filter(|s| s.over.is_some_and(|o| (o - top).abs() < SAME_LEVEL) && s.top > z) {
            let radius = wide(s.top - z);
            self.beside.extend(s.regions.iter().flat_map(|r| r.loops()).flat_map(|l| &l.segs).map(|e| (*e, radius)));
        }
        self
    }

    /// Whether `pieces`, on or off at `p` of the run `along`, cut no metal beside it that the run itself
    /// doesn't come as near.
    fn off_metal(&self, pieces: &[Seg2], p: Vec2, along: &[Seg2]) -> bool {
        self.beside.iter().all(|(edge, radius)| {
            let need = radius.min(edge.distance_to(p)) - REACH_SLACK;
            pieces.iter().all(|s| crate::grow::seg_gap(s, edge) >= need)
                || along.iter().any(|s| crate::grow::seg_gap(s, edge) <= self.offset.abs() + self.modelled + READ_OFF)
        })
    }

    /// `cp` with its way on and off. `None`: no room for either, or what the fence holds is in the
    /// way of some of it.
    fn led(&self, cp: &CentrePath, stop: Stop) -> Result<Option<Led>, ToolpathError> {
        let led = match cp {
            CentrePath::Round(lp, place) => {
                let kept = if *place == RegionPlace::Inside { &self.within } else { &self.outer };
                // Smaller where metal beside the edge leaves no room for the whole of it anywhere.
                let mut start = None;
                for share in [1.0, 0.5, 0.25] {
                    let comp = crate::comp::Comp { radius: self.leads.radius * share, straight: self.leads.straight * share, ..*self.leads };
                    start =
                        crate::contour::comp_start(self.kernel, lp, kept, &comp, comp.tool_radius, |pieces, p| self.off_metal(pieces, p, &lp.segs))?;
                    if start.is_some() || self.beside.is_empty() {
                        break;
                    }
                }
                start.map(|(segs, l)| {
                    let p = segs.first().map_or(l.start, |s| s.start());
                    Led { on: l.on(p), off: l.off(p), segs }
                })
            }
            CentrePath::Along(segs, i) => {
                let picked = self.chains.get(*i).map_or(&[][..], |c| &c.chain);
                let (on, off) =
                    crate::comp::open_leads(segs, self.leads, |pieces, p| self.clears(pieces, p, picked) && self.off_metal(pieces, p, segs));
                Some(Led { on, segs: segs.clone(), off }).filter(|l| !(l.on.is_empty() && l.off.is_empty()))
            }
        };
        let Some(led) = led else { return Ok(None) };
        if !self.fence.is_empty() {
            let all: Vec<Seg2> = [&led.on, &led.segs, &led.off].into_iter().flatten().copied().collect();
            if !crate::clip::runs(self.kernel, &all, false, self.fence, stop)?.iter().all(|r| r.kept()) {
                return Ok(None);
            }
        }
        Ok(Some(led))
    }

    /// Where `cp` starts, and the radius asked for, when the arc on or off has no room in `led`.
    fn no_arc(&self, led: Option<&Led>, cp: &CentrePath) -> Option<(Vec2, f64)> {
        let arc = |pieces: &[Seg2]| pieces.iter().any(|s| matches!(s, Seg2::Arc { .. }));
        let whole = led.is_some_and(|l| arc(&l.on) && (arc(&l.off) || !self.leads.lead_out_arc));
        // In a round hole a lead is as small as the hole makes it; nothing to say.
        let hole = matches!(cp, CentrePath::Round(lp, RegionPlace::Inside) if lp.segs.iter().all(|s| matches!(s, Seg2::Arc { .. })));
        if whole || hole || self.leads.radius <= REACH_SLACK {
            return None;
        }
        let at = led.and_then(|l| l.segs.first()).copied().or_else(|| cp.segs(None).first().copied())?;
        Some((at.start(), self.leads.radius))
    }

    /// Whether the straight from `a` to `b` stays on the side the tool centre may go beside a loop.
    fn between(&self, cp: &CentrePath, a: Vec2, b: Vec2) -> bool {
        let CentrePath::Round(lp, place) = cp else { return false };
        let kept = if *place == RegionPlace::Inside { &self.within } else { &self.outer };
        let straight = Seg2::Line { a, b };
        let mut sides = kept.keep.iter().flat_map(|(regions, _)| regions).flat_map(|r| r.loops()).flat_map(|l| &l.segs);
        a.dist(b) <= ON_EDGE || (!sides.any(|s| crate::grow::seg_gap(&straight, s) <= ON_EDGE) && self.off_metal(&[straight], b, &lp.segs))
    }

    /// Whether `pieces`, on or off at the end `p` of a run along `picked`, stay off every outline:
    /// no nearer one than `p` is, or than the tool's radius at the top face, and no edge that wasn't picked
    /// is cut past what the tool's round at `p` already takes.
    fn clears(&self, pieces: &[Seg2], p: Vec2, picked: &[Seg2]) -> bool {
        let on_picked = |q: Vec2| picked.iter().any(|s| s.distance_to(q) < ON_EDGE);
        let points: Vec<Vec2> = pieces.iter().flat_map(|s| (0..=LEAD_LOOKS).map(|k| s.point_at(k as f64 / LEAD_LOOKS as f64))).collect();
        self.outline.iter().all(|edge| {
            // From over the part the way off crosses the picked edge itself.
            let crossed = self.offset < REACH_SLACK && on_picked(closest(edge, p));
            let need = self.reach.min(edge.distance_to(p)) - REACH_SLACK;
            (crossed || pieces.iter().all(|s| crate::grow::seg_gap(s, edge) >= need))
                && points.iter().all(|a| {
                    let q = closest(edge, *a);
                    on_picked(q) || a.dist(q) >= self.reach - REACH_SLACK || p.dist(q) <= self.reach + REACH_SLACK
                })
        })
    }
}

/// The paths of [`centre_loops`], then one along each of `chains`. A chain the tool's centre does
/// not fit beside is a [`FindingKind::TooNarrow`] and the rest are cut; refused only when nothing
/// is left. With them, where a loop's centre may run. The centre goes `offset` from the edges;
/// `reach` is the tool's radius at the top face, which an open chain's end keeps off the next edge.
#[allow(clippy::too_many_arguments)]
fn centre_paths<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    openings: &[Region2],
    chains: &[OpenChain],
    (offset, reach): (f64, f64),
    top: f64,
    findings: &mut Vec<Finding>,
    stop: Stop,
) -> Result<(Vec<CentrePath>, Centres), ToolpathError> {
    let mut refused = None;
    let mut paths = Vec::new();
    let mut centres = Centres::default();
    if !(regions.is_empty() && openings.is_empty()) {
        let said = findings.len();
        match centre_loops(kernel, regions, openings, offset, top, findings, stop) {
            Ok(c) => {
                // Climb: round the grown regions the part is on the tool's right, so every loop
                // runs reversed (the outer one clockwise, each hole counter-clockwise); inside an
                // opening the part is outside the loop, so it runs as it is.
                let around = c.around.iter().flat_map(|r| r.loops().map(|lp| CentrePath::Round(lp.reversed(), RegionPlace::Outside)));
                let inside = c.inside.iter().flat_map(|r| r.loops().map(|lp| CentrePath::Round(lp.clone(), RegionPlace::Inside)));
                paths.extend(around.chain(inside));
                centres = c;
            }
            Err(e @ (ToolpathError::TooNarrow { .. } | ToolpathError::ToolDoesNotFit)) if !chains.is_empty() => {
                // The loops are left out and the runs still cut: said at the first loop when
                // nothing says it yet.
                let first = regions.iter().chain(openings).flat_map(|r| r.outer.segs.first()).next();
                if let Some(at) = first.filter(|_| findings.len() == said).map(|g| g.mid()) {
                    findings.push(Finding { at: [at.x, at.y, top], kind: FindingKind::TooNarrow { needs: 2.0 * offset.abs() } });
                }
                refused = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    for (i, oc) in chains.iter().enumerate() {
        stop.check()?;
        let segs = match open_chain::edge_path(kernel, oc, offset, stop) {
            Ok(segs) => open_chain::off_next_edge(oc, segs, reach, past_end(reach, offset)),
            Err(ToolpathError::ToolDoesNotFit) => Vec::new(),
            Err(e) => return Err(e),
        };
        // Every picked edge must have the path within `offset` of its middle, as a loop's must.
        let missed = oc.chain.iter().map(|g| g.mid()).find(|at| {
            let gap = segs.iter().map(|g| g.distance_to(*at)).fold(f64::INFINITY, f64::min);
            gap > offset.abs() + REACH_SLACK
        });
        if let Some(at) = missed {
            let needs = 2.0 * offset.abs();
            findings.push(Finding { at: [at.x, at.y, top], kind: FindingKind::TooNarrow { needs } });
            refused.get_or_insert(ToolpathError::TooNarrow { x: at.x, y: at.y, needs });
        }
        if !segs.is_empty() {
            paths.push(CentrePath::Along(segs, i));
        }
    }
    if paths.is_empty() { Err(refused.unwrap_or(ToolpathError::NoGeometry)) } else { Ok((paths, centres)) }
}

/// The tool-centre loops, in cutting order and direction, for a tool centre `offset` (mm) from
/// the edges of `regions` (outward) and `openings` (inward); negative runs the centre over the
/// part's side of the edge. An edge the centre can't come within `offset` of gets a
/// [`FindingKind::TooNarrow`] in `findings`; refused only when no loop is left.
fn centre_loops<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    openings: &[Region2],
    offset: f64,
    top: f64,
    findings: &mut Vec<Finding>,
    stop: Stop,
) -> Result<Centres, ToolpathError> {
    let centre = offset_regions_until(kernel, regions, offset, stop)?;
    let mut first_unreached = None;
    if offset > REACH_SLACK {
        // Every edge must have the tool centre within `d` of it: an edge point farther than a
        // little more than `d` from the tool's path (a hole or notch the growing closed) is not
        // reached. Measured straight to the path's sides, which is what the region grown by `d`
        // and shrunk by a little more than `d` held, without the booleans (Sam, 2026-12-10: that
        // shrink was most of a chamfer's time). Each edge is judged at its middle; corners,
        // which a round path never reaches exactly, are not.
        for region in regions {
            for lp in region.loops() {
                for seg in &lp.segs {
                    stop.check()?;
                    let at = seg.mid();
                    if distance_to_sides(&centre, at) > offset + REACH_SLACK {
                        findings.push(Finding { at: [at.x, at.y, top], kind: FindingKind::TooNarrow { needs: 2.0 * offset } });
                        first_unreached.get_or_insert(ToolpathError::TooNarrow { x: at.x, y: at.y, needs: 2.0 * offset });
                        break;
                    }
                }
            }
        }
    }
    // Each opening: the tool centre on the opening shrunk by `d`. An edge is reached when its
    // middle lies within `d` of that path (inside the shrunk opening grown by a little more).
    let mut inside: Vec<Region2> = Vec::new();
    for opening in openings {
        stop.check()?;
        // No tip offset: the tool centre runs on the opening's edge itself, which it reaches by
        // construction. Growing by the slack alone would hand the kernel bands far too thin to
        // read (the Generate thread's 6 mm hole with tip offset 0).
        if offset.abs() <= REACH_SLACK {
            inside.push(opening.clone());
            continue;
        }
        // The centre over the part's side: the opening grown, which reaches every edge.
        if offset < 0.0 {
            inside.extend(offset_regions_until(kernel, std::slice::from_ref(opening), -offset, stop)?);
            continue;
        }
        let shrunk = offset_regions_until(kernel, std::slice::from_ref(opening), -offset, stop)?;
        for seg in &opening.outer.segs {
            // On the opening's edge, so outside the shrunk opening: reached when within a little
            // more than `d` of its sides (none when the tool does not fit).
            let at = seg.mid();
            if distance_to_sides(&shrunk, at) > offset + REACH_SLACK {
                findings.push(Finding { at: [at.x, at.y, top], kind: FindingKind::TooNarrow { needs: 2.0 * offset } });
                first_unreached.get_or_insert(ToolpathError::TooNarrow { x: at.x, y: at.y, needs: 2.0 * offset });
                break;
            }
        }
        inside.extend(shrunk);
    }
    if centre.is_empty() && inside.is_empty() {
        return Err(first_unreached.unwrap_or(ToolpathError::ToolDoesNotFit));
    }
    Ok(Centres { around: centre, inside })
}

/// The most steps a stepped edge takes; past it the steps are spread evenly and a note says what
/// ridge is left instead (Verify Vera, 2026-12-21).
pub const MAX_EDGE_STEPS: usize = 500;

/// One step of a stepped edge: the tool centre's offset from the edge (mm, positive away from
/// the part) and the tip's depth below the top face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeStep {
    pub offset: f64,
    pub depth: f64,
}

/// The steps that cut `profile` of size `width` on an edge with a tool of radius `radius` and
/// corner radius `corner` (a ball: `corner == radius`; a flat end mill: 0), top leg first, each
/// within `cusp` of the next, and the ridge actually left (above `cusp` only when
/// [`MAX_EDGE_STEPS`] capped the count).
///
/// In the edge's cross-section the part is `x <= 0, z <= 0` (the wall at `x = 0`, the top at
/// `z = 0`). A chamfer's face runs from `(-w, 0)` to `(0, -w)` with normal `(1, 1)/sqrt 2`; a
/// round's from angle 90° to 0° on the circle of radius `w` about `(-w, -w)`. The tool's corner
/// touches the face at `P` with normal `n`: its corner circle's centre is `P + rc n`, the tool's
/// axis `radius - rc` farther out, and its tip `rc` below that centre. Both the tool and what is
/// left of the part are convex there, so a touch at one point is a cut with no gouge.
///
/// Spacing: a corner of radius `rc` on a face of curvature `1/R` (0 on a chamfer) leaves a ridge
/// `h` between touches `L` apart along the face with `L = 2 sqrt(2 r h - h^2)`, `r = rc R/(rc+R)`.
/// A sharp corner (`rc` = 0) leaves stair steps: on the chamfer the ridge is half the step, so
/// `L = 2 cusp`; on a round, the steps are sized so the stair's ridge stays within `cusp`.
pub fn edge_steps(profile: EdgeProfile, width: f64, cusp: f64, radius: f64, corner: f64) -> Result<(Vec<EdgeStep>, f64), ToolpathError> {
    if !(width.is_finite() && width > 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer width", value: width });
    }
    if !(cusp.is_finite() && cusp > 0.0 && cusp < width) {
        return Err(ToolpathError::Parameter { name: "chamfer cusp (must be above 0 and below the width)", value: cusp });
    }
    if !(radius.is_finite() && radius > 0.0 && corner.is_finite() && corner >= 0.0 && corner <= radius + 1e-9) {
        return Err(ToolpathError::Parameter { name: "tool corner radius", value: corner });
    }
    let rc = corner.min(radius);
    // The angle a step turns through on the face, and the face's length in those units.
    let (length, curvature) = match profile {
        EdgeProfile::Chamfer => (width * std::f64::consts::SQRT_2, 0.0),
        EdgeProfile::Radius => (width * std::f64::consts::FRAC_PI_2, 1.0 / width),
    };
    let ridge_of = |l: f64| -> f64 {
        if rc <= 1e-9 {
            match profile {
                // Stair steps on 45°: the ridge is half the step.
                EdgeProfile::Chamfer => l / 2.0,
                // Sharp corner on a round: the chord's sagitta plus the stair it leaves.
                EdgeProfile::Radius => l / 2.0 + l * l * curvature / 8.0,
            }
        } else {
            let r = if curvature > 0.0 { rc / (1.0 + rc * curvature) } else { rc };
            let half = (l / 2.0).min(r);
            r - (r * r - half * half).max(0.0).sqrt()
        }
    };
    // The longest step whose ridge stays within `cusp` (the ridge grows with the step).
    let (mut lo, mut hi) = (0.0, length);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if ridge_of(mid) <= cusp { lo = mid } else { hi = mid }
    }
    let step = lo.max(length / MAX_EDGE_STEPS as f64);
    let n = ((length / step).ceil() as usize).clamp(1, MAX_EDGE_STEPS);
    let left = ridge_of(length / n as f64);
    let steps = (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            // Contact point and normal, top leg (t = 0) to wall leg (t = 1).
            let (p, nrm) = match profile {
                EdgeProfile::Chamfer => {
                    let h = std::f64::consts::FRAC_1_SQRT_2;
                    ((-width * (1.0 - t), -width * t), (h, h))
                }
                EdgeProfile::Radius => {
                    let a = std::f64::consts::FRAC_PI_2 * (1.0 - t);
                    let (sa, ca) = (a.sin(), a.cos());
                    ((-width + width * ca, -width + width * sa), (ca, sa))
                }
            };
            EdgeStep { offset: p.0 + rc * nrm.0 + (radius - rc), depth: -(p.1 + rc * nrm.1 - rc) }
        })
        .collect();
    Ok((steps, left))
}

/// A chamfer or edge round cut in steps with any tool that is not pointed (George, 2026-12-21:
/// "2d chamfer be able to use a BM and create the steps required to make that chamfer at that
/// size and also be able to do a radius"): the steps of [`edge_steps`], each one loop round every
/// edge at its own offset and depth, top step first, climb. A step's loops follow the last step's
/// down without lifting when they are as many and start close; otherwise each is entered as in
/// [`chamfer_around`]. Among fixtures each step is cut where it leaves `keep` at its depth. With
/// `leads` each step goes on and off beside the edge ([`crate::comp::plain_leads`]) where there is
/// room, and round a loop the tool goes down to the next one there, clear of the edge.
#[allow(clippy::too_many_arguments)]
pub fn chamfer_stepped<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    openings: &[Region2],
    chains: &[OpenChain],
    tool: &Tool,
    profile: EdgeProfile,
    width: f64,
    cusp: f64,
    heights: ChamferHeights,
    keep: Option<&crate::fixtures::KeepOut>,
    leads: Option<WaysOn<'_>>,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_regions(regions)?;
    check_regions(openings)?;
    if regions.is_empty() && openings.is_empty() && chains.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let ChamferHeights { top, retract, clearance } = heights;
    if !(top.is_finite() && retract.is_finite() && clearance.is_finite() && retract > top && clearance >= retract) {
        return Err(ToolpathError::Parameter { name: "chamfer heights", value: retract });
    }
    if tool.tip_angle.is_some() {
        return Err(ToolpathError::Parameter { name: "pointed tool (an edge round needs a ball, bull or flat end mill)", value: width });
    }
    let radius = tool.diameter / 2.0;
    let (steps, left) = edge_steps(profile, width, cusp, radius, tool.corner_radius)?;
    let mut findings = Vec::new();
    let mut narrow = Vec::new();
    let mut blocked = Vec::new();
    let mut path = Path::new(*feeds);
    path.section("chamfer", true);
    // The last step's loop ends, to follow down without lifting.
    let mut ends: Vec<Vec2> = Vec::new();
    // Where the tool stood after each: past its way off, where it had one.
    let mut stood: Vec<Option<[f64; 3]>> = Vec::new();
    // The first place the lead's arc has no room, the radius asked for, and the height there.
    let mut straight = None;
    // How far a loop may start from the last one's end and still be followed down: a little more
    // than the step itself (the steps are centres `step` apart at most).
    let reach = steps.windows(2).map(|w| (w[1].offset - w[0].offset).hypot(w[1].depth - w[0].depth)).fold(0.0, f64::max) + 1e-6;
    for s in &steps {
        stop.check()?;
        narrow.clear();
        let at_top = (s.offset, radius_at(radius, tool.corner_radius, s.depth));
        let (paths, centres) = centre_paths(kernel, regions, openings, chains, at_top, top, &mut narrow, stop)?;
        let z = top - s.depth;
        let fence = match keep {
            Some(k) => k.at_edges(kernel, z, Some(top))?,
            None => Vec::new(),
        };
        let follow = fence.is_empty() && paths.len() == ends.len();
        let wide = |up: f64| radius_at(radius, tool.corner_radius, up);
        let room = leads.map(|l| LeadRoom::new(kernel, l, &centres, &fence, (regions, openings, chains), at_top).beside(l, (top, z), wide));
        let mut next_ends = Vec::new();
        let mut next_stood = Vec::new();
        for (i, cp) in paths.iter().enumerate() {
            let led = room.as_ref().map(|r| r.led(cp, stop)).transpose()?;
            if let Some(room) = &room {
                straight = straight.or_else(|| room.no_arc(led.as_ref().and_then(Option::as_ref), cp).map(|(p, radius)| (p, radius, z)));
            }
            if let Some(room) = &room
                && let Some(Led { on, segs, off }) = led.flatten()
                && let Some(p) = on.first().or(segs.first()).map(|s| s.start())
            {
                // From this path's own last way off to its next way on, beside the edge. From another
                // path's there may be metal between.
                let near = reach + 2.0 * (room.leads.radius + room.leads.straight.max(room.leads.radius));
                match path.pos() {
                    Some([x, y, was])
                        if follow
                            && stood.get(i) == Some(&path.pos())
                            && (was - z).abs() <= reach
                            && p.dist(Vec2::new(x, y)) <= near
                            && room.between(cp, Vec2::new(x, y), p) =>
                    {
                        path.line([p.x, p.y, z], path.plunge_feed());
                    }
                    _ => path.retract_and_enter(p, z, retract, clearance),
                }
                crate::comp::cut_plain(&mut path, &on, &segs, &off, z);
                next_ends.push(segs.last().map_or(p, |s| s.end()));
                next_stood.push(path.pos());
                continue;
            }
            let segs = cp.segs(follow.then(|| ends[i]));
            let Some(p) = segs.first().map(|s| s.start()) else { continue };
            if !fence.is_empty() {
                crate::clip::cut_outside(kernel, &mut path, &segs, cp.closed(), z, retract, clearance, &fence, &mut blocked, stop)?;
                continue;
            }
            match path.pos() {
                Some(at) if follow && Vec2::new(at[0], at[1]).dist(p) <= reach && (at[2] - z).abs() <= reach => {
                    path.line([p.x, p.y, z], path.plunge_feed())
                }
                _ => path.retract_and_enter(p, z, retract, clearance),
            }
            path.segs_at(&segs, z);
            next_ends.push(segs.last().map_or(p, |s| s.end()));
            next_stood.push(path.pos());
        }
        (ends, stood) = (next_ends, next_stood);
    }
    let past = steps.iter().map(|s| past_end(radius_at(radius, tool.corner_radius, s.depth), s.offset)).fold(0.0, f64::max);
    end_round_notes(chains, past, top, &mut findings);
    if let Some((p, radius, z)) = straight {
        findings.extend(no_arc_note(Some((p, radius)), z));
    }
    // A narrow spot is named once, as the deepest step (the widest offset) found it.
    findings.append(&mut narrow);
    for (fixture, length, p) in blocked {
        findings.push(Finding { at: [p.x, p.y, top], kind: FindingKind::FixtureBlocked { fixture, length } });
    }
    let moves = path.finish(clearance);
    if tool.corner_radius <= 1e-9 {
        let at = moves.iter().find(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Rapid)).map_or([0.0, 0.0, top], |m| m.to);
        findings.push(Finding { at, kind: FindingKind::note(format!("Flat end mill: the edge is cut in {} stair steps", steps.len()), &[]) });
    }
    if left > cusp * (1.0 + 1e-6) {
        let at = moves.iter().find(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Rapid)).map_or([0.0, 0.0, top], |m| m.to);
        findings.push(Finding {
            at,
            kind: FindingKind::note(format!("Edge cut in {} steps, the most allowed: the ridge left is {{}}, not {{}}", steps.len()), &[left, cusp]),
        });
    }
    Ok((moves, findings))
}
