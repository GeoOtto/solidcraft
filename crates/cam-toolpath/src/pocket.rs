//! 2D pocket: offset clearing. At each depth the tool runs the rings of the region shrunk by the
//! tool radius plus the stock to leave, then by one more stepover each ring, innermost first, so
//! it starts in the middle and works out to the wall. Islands are holes of the region and are
//! cleared round the same way.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, Move, Passes};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::{Path, v3};
use crate::comp::{self, Comp, CompLog};
use crate::contour::CentreLoops;
use crate::geom2::{TOL, check_regions, line_hits_seg, nearest_start, restart_loop, split_full_circles};
use crate::offset::{BOOLEAN_TOLERANCE, boundary_band, offset_regions_until};
use crate::{Cutter, Feeds, MAX_LEVELS, Stop, ToolpathError, check_passes, depth_levels};
use crate::{blend, link};

/// Pocket moves clearing `regions` (pocket floors, islands as holes), climb milling.
///
/// Each separate part of the tool-centre region (two pockets, or a pocket an island splits) is
/// cleared on its own, innermost ring first, before the next. Every descent into material goes
/// down the ramp when `passes.ramp_angle` is set, the first one and any after a retract alike;
/// without a ramp angle it plunges. Links between rings stay down when the straight link stays
/// inside the tool-centre region; such a link cuts up to one stepover of uncut material at full
/// depth (2D adaptive is the strategy that keeps the engagement constant). When it does not,
/// the link is routed through the rings already cut, or through the level above, and stays down
/// when that is no slower than a lift ([`crate::link`]).
pub fn pocket<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    feeds: &Feeds,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    pocket_with(kernel, regions, cutter, passes, feeds, false, None, stop).map(|(moves, _)| moves)
}

/// [`pocket`], with `blend` asking for passes that blend from the wall to the islands in each part
/// with islands ([`crate::blend`], George 2026-12-10): one pass in from the islands first, out to
/// the wall, the islands' own loops last; every pass within the stepover of what was cut before
/// it, the straight links between them no longer than the stepover. A part where that can't be had is cut in rings.
///
/// Under cutter compensation at the control when `comp` is set ([`crate::comp`]), the part is
/// always cut in rings, so what the leads start on is known to be cut:
/// each loop of the wall ring (the pocket's wall and each island's) is cut at every depth on its
/// compensation leads, which start inside the ring, where the rings inside it have cut; the tool
/// feeds there at depth when the straight link stays inside the region, else it comes down at
/// the lead's start (a zigzag along it with a ramp angle). A wall loop with no room for its leads
/// is cut as [`pocket`] cuts it and named. The rings inside the wall are never compensated.
pub fn pocket_with<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    feeds: &Feeds,
    blend: bool,
    comp: Option<&Comp>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let plan = rings(kernel, regions, cutter, passes, stop)?;
    let Some(allowed) = plan.rings.first().map(|r| r.1.clone()) else {
        return Err(ToolpathError::ToolDoesNotFit);
    };
    let order = cutting_order(kernel, &plan.rings)?;
    let parts = part_passes(&plan, order, cutter.radius, blend && comp.is_none(), stop)?;
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    let mut log = CompLog::default();
    let wall = CentreLoops { loops: Vec::new(), keep: Some((allowed.clone(), RegionPlace::Inside)), entry: None };
    // Inside the wall ring the next ring in leaves one stepover uncut at the wall: the lead's
    // straight reaches past it, so the tool comes down where the rings inside have cut (Bench
    // Ben on #406).
    let strip = if plan.rings.len() > 1 { plan.stepover_used } else { 0.0 };
    let comp = comp.map(|c| Comp { straight: c.straight.max(strip + TOL), ..*c });
    let comp = comp.as_ref();
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        let note = match plan.stepover_used {
            s if s < passes.stepover => format!(" (stepover {s:.3} mm, so no floor is left)"),
            _ => String::new(),
        };
        path.section(&format!("depth {}{note}", i + 1), i + 1 == levels.len());
        for (blended, part) in &parts {
            // Rings: the innermost first, out to the wall. Blended: one pass in from the islands
            // first, out to the wall, then the islands' own loops last as a light pass (Bench Ben
            // and Vera on the plan: neither the wall's nor an island's finish pass slots).
            let last = part.len().saturating_sub(1);
            let ks: Vec<usize> = if *blended { (0..last).rev().chain([last]).collect() } else { (0..part.len()).rev().collect() };
            let cut = ks.into_iter().flat_map(|k| part[k].loops.iter().map(move |lp| (k, lp)));
            for (n, (ring, lp)) in cut.enumerate() {
                stop.check()?;
                let here = path.pos().map(|p| Vec2::new(p[0], p[1]));
                // The wall ring under compensation: on its leads.
                if ring == 0
                    && let Some(c) = comp
                {
                    match crate::contour::comp_start(kernel, lp, &wall, c, cutter.radius)? {
                        Some((segs, leads)) => {
                            let at = path.pos().map(|q| q[2]);
                            let there = match (here, at) {
                                (Some(h), Some(zq)) if (zq - z).abs() <= TOL => link_inside(kernel, &allowed, h, leads.start)?,
                                _ => false,
                            };
                            // Coming down at the lead's start: only on cut stock, unless it
                            // ramps down along the straight.
                            if !there && passes.ramp_angle.is_none() && dist_to_loop(lp, leads.start) < strip - TOL {
                                log.missed(&wall, lp, z);
                            } else {
                                if there {
                                    path.line(v3(leads.start, z), feeds.cutting);
                                }
                                comp::cut(
                                    &mut path,
                                    &segs,
                                    &leads,
                                    z_above,
                                    z,
                                    passes.ramp_angle,
                                    (passes.retract_height, passes.clearance_height),
                                    there,
                                )?;
                                continue;
                            }
                        }
                        None => log.missed(&wall, lp, z),
                    }
                }
                let start = here.map(|p| nearest_start(lp, p)).unwrap_or(0);
                let segs = split_full_circles(restart_loop(lp, start, 0.0));
                let Some(p) = segs.first().map(|s| s.start()) else { continue };
                let at = path.pos().map(|q| q[2]);
                // At this level already (a ring after the first of a part): stay down if the
                // link stays inside the region this ring bounds. Inside it, everything but the
                // one stepover band next to this ring is cut, so the link never buries the tool
                // deeper than one stepover; the whole tool-centre region would let a link slot
                // through rings not cut yet (Bench Ben on #145).
                // Blended: straight across to the next pass, no longer than the stepover and
                // crossing neither the wall's loop nor an island's; it cuts no more than the pass.
                if *blended
                    && n > 0
                    && let (Some(h), Some(zq)) = (here, at)
                    && (zq - z).abs() <= TOL
                    && h.dist(p) <= plan.stepover_used + TOL
                    && !part
                        .first()
                        .into_iter()
                        .chain(part.last())
                        .flat_map(|w| w.loops.iter())
                        .flat_map(|l| l.segs.iter())
                        .any(|sg| line_hits_seg(h, p, sg))
                {
                    path.line(v3(p, z), feeds.cutting);
                    path.segs_at(&segs, z);
                    continue;
                }
                let bounded = part.get(ring).map(|r| r.bounded.as_slice()).unwrap_or(&[]);
                if !*blended
                    && n > 0
                    && let (Some(h), Some(zq)) = (here, at)
                    && (zq - z).abs() <= TOL
                    && or_lift(link_inside(kernel, bounded, h, p))?
                {
                    path.tagged(solidcraft_cam_model::MoveRole::Link, |path| path.line(v3(p, z), feeds.cutting));
                    path.segs_at(&segs, z);
                    continue;
                }
                // Or routed through the rings inside this one, all cut by now (innermost first),
                // its first and last legs inside the region this ring bounds (so across the one
                // stepover band only), when that beats a lift. Only at a stepover within the tool
                // radius, where the swept rings' region grown by the radius is surely cut.
                if !*blended
                    && n > 0
                    && plan.stepover_used <= cutter.radius
                    && let Some(swept) = part.get(ring + 1).map(|r| r.bounded.as_slice())
                    && or_lift(stay_down(kernel, &mut path, swept, Some(bounded), p, z, passes, feeds))?
                {
                    path.segs_at(&segs, z);
                    continue;
                }
                // Otherwise come to the loop's start on the floor above (already cleared there),
                // then down into the material.
                let linked = match (here, at) {
                    (Some(h), Some(zq)) if (zq - z_above).abs() <= TOL => link_inside(kernel, &allowed, h, p)?,
                    _ => false,
                };
                if linked {
                    path.tagged(solidcraft_cam_model::MoveRole::Link, |path| path.line(v3(p, z_above), feeds.cutting));
                } else if !(plan.stepover_used <= cutter.radius && stay_down(kernel, &mut path, &allowed, None, p, z_above, passes, feeds)?) {
                    // The level above is all cut (at a stepover within the tool radius), so a
                    // route anywhere in the tool-centre region keeps the tool in cut material.
                    path.retract_and_enter(p, z_above, passes.retract_height, passes.clearance_height);
                }
                match passes.ramp_angle {
                    Some(angle) => {
                        let rest = path.ramp_on_loop(&segs, z_above, z, angle);
                        path.segs_at(&rest, z);
                    }
                    None => {
                        path.line(v3(p, z), feeds.plunge);
                        path.segs_at(&segs, z);
                    }
                }
            }
        }
        z_above = z;
    }
    Ok((path.finish(passes.clearance_height), log.findings()))
}

/// Each part's passes, the wall's first, and whether they blend: today's offset rings (each ring's regions, every part's,
/// as the region it bounds, and this part's loops of it), or, for a part with islands, the passes
/// that blend from its wall to its islands ([`blend`]) when they can be made and cover its floor.
fn part_passes(
    plan: &Rings,
    order: Vec<Vec<(usize, Loop2)>>,
    r: f64,
    blend: bool,
    stop: Stop,
) -> Result<Vec<(bool, Vec<blend::Pass>)>, ToolpathError> {
    let wall = plan.rings.first().map(|w| w.1.as_slice()).unwrap_or(&[]);
    let mut out = Vec::with_capacity(order.len());
    for (j, list) in order.into_iter().enumerate() {
        if blend
            && let Some(piece) = wall.get(j)
            && !piece.holes.is_empty()
            && let Some(blended) = blend::passes(piece, r, plan.stepover_used, 0.0, 0.0, 0.0, stop)?
        {
            out.push((true, blended));
            continue;
        }
        let mut rings: Vec<blend::Pass> =
            plan.rings.iter().map(|(_, regions)| blend::Pass { bounded: regions.clone(), ..blend::Pass::default() }).collect();
        for (k, lp) in list {
            if let Some(ring) = rings.get_mut(k) {
                ring.loops.push(lp);
            }
        }
        out.push((false, rings));
    }
    Ok(out)
}

/// The clearing rings of a pocket and the stepover they are spaced at.
pub struct Rings {
    /// `(offset distance, regions)` from the wall ring inward, every one non-empty.
    pub rings: Vec<(f64, Vec<Region2>)>,
    /// The stepover used: the one asked for, or the tool radius when that left floor uncut.
    pub stepover_used: f64,
}

/// The clearing rings of `regions` for `cutter`.
///
/// Rings one stepover `s` apart clear the whole floor when `s` is at most the tool radius `r`:
/// a point between two rings is within `s` of the outer one (it is not in the next erosion), and
/// a point inside the innermost ring is within `s` of it (the next erosion is empty). Above `r`
/// sharp ring corners and a wide middle can leave floor uncut, so for `s > r` the rings' cover
/// is checked exactly (the floor the tool reaches minus the radius-`r` bands round every ring)
/// and, when anything is left, the rings are made again at `s = r`.
pub fn rings<K: Regions>(kernel: &K, regions: &[Region2], cutter: Cutter, passes: &Passes, stop: Stop) -> Result<Rings, ToolpathError> {
    let s = passes.stepover;
    if !(s.is_finite() && s > 0.0 && s <= 2.0 * cutter.radius) {
        return Err(ToolpathError::Parameter { name: "stepover", value: s });
    }
    if cutter.radius + passes.radial_stock_to_leave <= 0.0 {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: passes.radial_stock_to_leave });
    }
    let rings = rings_at(kernel, regions, cutter, passes.radial_stock_to_leave, s, stop)?;
    if s <= cutter.radius || leftover(kernel, &rings, cutter.radius, stop)? <= LEFTOVER_AREA {
        return Ok(Rings { rings, stepover_used: s });
    }
    let rings = rings_at(kernel, regions, cutter, passes.radial_stock_to_leave, cutter.radius, stop)?;
    Ok(Rings { rings, stepover_used: cutter.radius })
}

/// Uncut floor below this area (mm²) is rounding at coincident boundaries, not floor.
const LEFTOVER_AREA: f64 = 1e-4;

fn rings_at<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    stock: f64,
    s: f64,
    stop: Stop,
) -> Result<Vec<(f64, Vec<Region2>)>, ToolpathError> {
    let first = cutter.radius + stock;
    let mut out = Vec::new();
    for k in 0..MAX_LEVELS {
        stop.check()?;
        let d = first + s * k as f64;
        let shrunk = offset_regions_until(kernel, regions, -d, stop)?;
        if shrunk.is_empty() {
            if out.is_empty() {
                return Err(ToolpathError::ToolDoesNotFit);
            }
            return Ok(out);
        }
        out.push((d, shrunk));
    }
    Err(ToolpathError::TooManyPasses)
}

/// The area of the floor the tool can reach (the wall ring's region grown by `r`) that no ring
/// passes within `r` of.
pub fn leftover<K: Regions>(kernel: &K, rings: &[(f64, Vec<Region2>)], r: f64, stop: Stop) -> Result<f64, ToolpathError> {
    let Some(wall) = rings.first() else { return Ok(0.0) };
    let reach = offset_regions_until(kernel, &wall.1, r, stop)?;
    let mut covered = Vec::new();
    for (_, ring) in rings {
        let band = boundary_band(kernel, ring, r, stop)?;
        stop.check()?;
        covered = if covered.is_empty() {
            band
        } else {
            kernel.region_boolean(&covered, &band, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?
        };
    }
    let left = kernel.region_boolean(&reach, &covered, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    Ok(left.iter().map(|r| r.area()).sum())
}

/// The loops to cut, part by part, each with its ring's index: each part of the wall ring's
/// region with every ring inside it, innermost ring first; in a ring, each region's outer loop
/// then its holes.
fn cutting_order<K: Regions>(kernel: &K, rings: &[(f64, Vec<Region2>)]) -> Result<Vec<Vec<(usize, Loop2)>>, ToolpathError> {
    let Some((_, parts)) = rings.first() else { return Ok(Vec::new()) };
    let mut order: Vec<Vec<(usize, Loop2)>> = vec![Vec::new(); parts.len()];
    for (k, (_, regions)) in rings.iter().enumerate().rev() {
        for (j, region) in regions.iter().enumerate() {
            let part = if k == 0 { j } else { part_of(kernel, parts, region)? };
            if let Some(list) = order.get_mut(part) {
                list.extend(region.loops().cloned().map(|lp| (k, lp)));
            }
        }
    }
    Ok(order)
}

/// Which of `parts` holds `region` (an inner ring: every point of it is inside one part).
fn part_of<K: Regions>(kernel: &K, parts: &[Region2], region: &Region2) -> Result<usize, ToolpathError> {
    let Some(q) = region.outer.segs.first().map(|s| s.start()) else { return Ok(0) };
    for (j, part) in parts.iter().enumerate() {
        if kernel.region_place(part, q).map_err(ToolpathError::kernel)? != RegionPlace::Outside {
            return Ok(j);
        }
    }
    Ok(0)
}

/// A link the kernel can't judge (it refuses some many-sided blended loops) is not taken: the
/// tool lifts instead.
fn or_lift(linked: Result<bool, ToolpathError>) -> Result<bool, ToolpathError> {
    match linked {
        Err(ToolpathError::Kernel(_)) => Ok(false),
        other => other,
    }
}

/// Feeds from the tool's point to `to` at height `z` along a route inside `swept` (tool centres
/// already swept at `z`; the first and last legs inside `ends` when given), when the tool is down at
/// `z` and the route is no longer than a lift's plunge-feed descent is slow
/// ([`link::stay_down_budget`]). Whether it did.
#[allow(clippy::too_many_arguments)]
pub(crate) fn stay_down<K: Regions>(
    kernel: &K,
    path: &mut Path,
    swept: &[Region2],
    ends: Option<&[Region2]>,
    to: Vec2,
    z: f64,
    passes: &Passes,
    feeds: &Feeds,
) -> Result<bool, ToolpathError> {
    stay_down_within(kernel, path, swept, ends, to, z, passes, feeds, 0.0, false, None)
}

/// [`stay_down`], routing up to `at_least` (mm) even where a lift would be quicker (and with
/// `legs_only`, as [`link::route_legs`]): 2D adaptive
/// keeps the tool down through cleared floor wherever it can (George 2026-12-16, "keep the tool
/// in the cut as much as possible").
#[allow(clippy::too_many_arguments)]
pub(crate) fn stay_down_within<K: Regions>(
    kernel: &K,
    path: &mut Path,
    swept: &[Region2],
    ends: Option<&[Region2]>,
    to: Vec2,
    z: f64,
    passes: &Passes,
    feeds: &Feeds,
    at_least: f64,
    legs_only: bool,
    split: Option<SweptSplit<'_>>,
) -> Result<bool, ToolpathError> {
    let Some(at) = path.pos() else { return Ok(false) };
    if (at[2] - z).abs() > TOL {
        return Ok(false);
    }
    let budget = link::stay_down_budget(passes.retract_height - z, feeds.cutting, feeds.plunge).max(at_least);
    let Some(points) = link::route_legs(kernel, swept, ends, Vec2::new(at[0], at[1]), to, budget, legs_only)? else { return Ok(false) };
    let Some(split) = split else {
        path.tagged(solidcraft_cam_model::MoveRole::Link, |path| {
            for q in points {
                path.line(v3(q, z), feeds.cutting);
            }
        });
        return Ok(true);
    };
    if !split.allows(Vec2::new(at[0], at[1]), &points)? {
        return Ok(false);
    }
    for q in points {
        link_to(kernel, path, split, q, z)?;
    }
    Ok(true)
}

/// Where a link may run fast: `swept`, the tool-centre region the tool has already swept at
/// this depth, while the centre is `gap` or more inside it (so the whole tool is clear of the
/// stock and the walls there), `fast` the free feed and `cut` the cutting feed for the rest.
#[derive(Clone, Copy)]
pub(crate) struct SweptSplit<'a> {
    pub swept: &'a [Region2],
    pub gap: f64,
    pub fast: f64,
    pub cut: f64,
    /// What the link takes of the stock off that floor; `None` where all of it is cut.
    pub bite: Option<crate::bite::Bite<'a>>,
}

#[cfg(test)]
thread_local! {
    /// Refuse every link between passes, so each is lifted to.
    pub(crate) static REFUSE_LINKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl SweptSplit<'_> {
    /// Whether the straight links from `a` through `points` may run: see
    /// [`crate::bite::Bite::steps_in`].
    pub(crate) fn allows(&self, a: Vec2, points: &[Vec2]) -> Result<bool, ToolpathError> {
        let Some(bite) = &self.bite else { return Ok(true) };
        #[cfg(test)]
        if REFUSE_LINKS.with(std::cell::Cell::get) {
            return Ok(false);
        }
        let mut from = a;
        let way: Vec<Seg2> = points
            .iter()
            .map(|&q| {
                let s = Seg2::Line { a: from, b: q };
                from = q;
                s
            })
            .collect();
        bite.steps_in(&way)
    }
}

/// A straight link from where `path` is to `to` at `z`: at the cutting feed off the wall it
/// leaves, at `split.fast` over its longest stretch clear of everything, and at the cutting feed
/// again before it can touch (a link stepping into the next pass takes its bite at the cutting
/// feed, never at the link's: Verify Vera, 2026-12-22).
pub(crate) fn link_to<K: Regions>(kernel: &K, path: &mut Path, split: SweptSplit<'_>, to: Vec2, z: f64) -> Result<(), ToolpathError> {
    let clear = match path.pos() {
        Some(at) => {
            let a = Vec2::new(at[0], at[1]);
            clear_stretch(kernel, split.swept, split.gap, a, to)?.map(|(s, e)| (a, s, e))
        }
        None => None,
    };
    // Into the pass it takes its bite as a pass does: slower where that is more than the load.
    let rest = path.pos().map(|at| {
        let a = Vec2::new(at[0], at[1]);
        [Seg2::Line { a: clear.map_or(a, |(a, _, e)| a.lerp(to, e)), b: to }]
    });
    let slowed = match (&split.bite, &rest) {
        (Some(bite), Some(rest)) if clear.is_none_or(|(_, _, e)| e < 1.0) => bite.slowed(rest)?,
        _ => Vec::new(),
    };
    path.tagged(solidcraft_cam_model::MoveRole::Link, |p| {
        if let Some((a, s, e)) = clear {
            if s > 0.0 {
                p.line(v3(a.lerp(to, s), z), split.cut);
            }
            if e >= 1.0 {
                p.line(v3(to, z), split.fast);
                return;
            }
            p.line(v3(a.lerp(to, e), z), split.fast);
        }
        match &rest {
            Some(rest) if !slowed.is_empty() => p.segs_at_slowed(rest, z, &slowed),
            _ => p.line(v3(to, z), split.cut),
        }
    });
    Ok(())
}

/// The shortest stretch of a link worth a change of feed, mm.
const SHORTEST_CLEAR: f64 = 0.5;

/// How finely [`clear_stretch`] steps along a link where it runs near the edge of the swept
/// floor, mm: the link is never more than half of this nearer the edge than it was measured, which
/// the measuring adds to the gap.
const CLEAR_STEP: f64 = 0.02;

/// The longest stretch of the straight move `a`-`b`, as shares of it, along which the centre is
/// inside `swept` and `gap` or more from its edges; `None` when there is none over
/// [`SHORTEST_CLEAR`].
pub(crate) fn clear_stretch<K: Regions>(kernel: &K, swept: &[Region2], gap: f64, a: Vec2, b: Vec2) -> Result<Option<(f64, f64)>, ToolpathError> {
    let whole = a.dist(b);
    if !(whole > SHORTEST_CLEAR && gap.is_finite()) {
        return Ok(None);
    }
    let gap = gap.max(0.0) + CLEAR_STEP / 2.0;
    // Edges farther than this from the link's box never matter: from there on the measured
    // distance only has to be more than the gap for long steps.
    let far = gap + LONGEST_STEP;
    let low = Vec2::new(a.x.min(b.x) - far, a.y.min(b.y) - far);
    let high = Vec2::new(a.x.max(b.x) + far, a.y.max(b.y) + far);
    let near: Vec<&Seg2> = swept
        .iter()
        .flat_map(|r| r.loops())
        .flat_map(|l| &l.segs)
        .filter(|s| {
            let k = crate::trim::seg_box(s);
            k[0] <= high.x && k[1] <= high.y && k[2] >= low.x && k[3] >= low.y
        })
        .collect();
    let off = |t: f64| {
        let q = a.lerp(b, t);
        near.iter().fold(far, |d, s| d.min(s.distance_to(q)))
    };
    // Steps no longer than the distance to spare: nothing between two of them can be too near.
    let mut stretches: Vec<(f64, f64)> = Vec::new();
    let (mut t, mut from) = (0.0_f64, None);
    loop {
        let spare = off(t) - gap;
        if spare >= 0.0 {
            from.get_or_insert(t);
        } else if let Some(s) = from.take() {
            // The step before this one was still clear.
            stretches.push((s, t - CLEAR_STEP / whole));
        }
        if t >= 1.0 {
            break;
        }
        t = (t + spare.abs().max(CLEAR_STEP) / whole).min(1.0);
    }
    if let Some(s) = from {
        stretches.push((s, 1.0));
    }
    stretches.retain(|(s, e)| (e - s) * whole > SHORTEST_CLEAR);
    stretches.sort_by(|x, y| (y.1 - y.0).total_cmp(&(x.1 - x.0)));
    // No edge is crossed along a stretch, so it is inside when its middle is.
    for (s, e) in stretches {
        let mid = a.lerp(b, (s + e) / 2.0);
        for region in swept {
            if kernel.region_place(region, mid).map_err(ToolpathError::kernel)? == RegionPlace::Inside {
                return Ok(Some((s, e)));
            }
        }
    }
    Ok(None)
}

/// The longest step [`clear_stretch`] takes along a link, mm.
const LONGEST_STEP: f64 = 5.0;

/// Whether the straight move `a`-`b` stays inside the tool-centre region `allowed` (so the tool
/// stays down for it without touching a wall): it crosses no loop of it and its points between
/// are inside.
pub(crate) fn link_inside<K: Regions>(kernel: &K, allowed: &[Region2], a: Vec2, b: Vec2) -> Result<bool, ToolpathError> {
    if a.dist(b) <= TOL {
        return Ok(true);
    }
    for region in allowed {
        for lp in region.loops() {
            if lp.segs.iter().any(|s| line_hits_seg(a, b, s)) {
                return Ok(false);
            }
        }
    }
    for t in [0.25, 0.5, 0.75] {
        let q = a.lerp(b, t);
        let mut inside = false;
        for region in allowed {
            inside |= kernel.region_place(region, q).map_err(ToolpathError::kernel)? != RegionPlace::Outside;
        }
        if !inside {
            return Ok(false);
        }
    }
    Ok(true)
}

/// How far `q` is from the nearest point of `lp`.
fn dist_to_loop(lp: &Loop2, q: Vec2) -> f64 {
    lp.segs.iter().map(|seg| seg.point_at(seg.closest_param(q)).dist(q)).fold(f64::INFINITY, f64::min)
}
