//! 2D pocket: offset clearing. At each depth the tool runs the rings of the region shrunk by the
//! tool radius plus the stock to leave, then by one more stepover each ring, innermost first, so
//! it starts in the middle and works out to the wall. Islands are holes of the region and are
//! cleared round the same way.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Leads, Move, Passes};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::{Path, v3};
use crate::contour::{LeadPair, lead_at, wants_lead};
use crate::engagement::{engagement, side_cut_angle};
use crate::geom2::{TOL, check_regions, line_hits_seg, nearest_start, restart_loop, split_full_circles};
use crate::link;
use crate::offset::{BOOLEAN_TOLERANCE, boundary_band, offset_regions_until};
use crate::{Cutter, Feeds, MAX_LEVELS, Stop, ToolpathError, check_passes, depth_levels};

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
    let levels = depth_levels(passes)?;
    let wall = wall_leads(kernel, &plan, cutter, passes, stop)?;
    // Each wall loop's own peak engagement, measured once (the rings are the same every level).
    let mut peaks: Vec<((usize, usize), f64)> = Vec::new();
    let mut path = Path::new(*feeds);
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        let note = match plan.stepover_used {
            s if s < passes.stepover => format!(" (stepover {s:.3} mm, so no floor is left)"),
            _ => String::new(),
        };
        path.section(&format!("depth {}{note}", i + 1), i + 1 == levels.len());
        for (pn, part) in order.iter().enumerate() {
            for (n, (ring, lp)) in part.iter().enumerate() {
                stop.check()?;
                let here = path.pos().map(|p| Vec2::new(p[0], p[1]));
                let start = here.map(|p| nearest_start(lp, p)).unwrap_or(0);
                let segs = split_full_circles(restart_loop(lp, start, 0.0));
                let Some(p) = segs.first().map(|s| s.start()) else { continue };
                let at = path.pos().map(|q| q[2]);
                // At this level already (a ring after the first of a part): stay down if the
                // link stays inside the region this ring bounds. Inside it, everything but the
                // one stepover band next to this ring is cut, so the link never buries the tool
                // deeper than one stepover; the whole tool-centre region would let a link slot
                // through rings not cut yet (Bench Ben on #145).
                let bounded = plan.rings.get(*ring).map(|r| r.1.as_slice()).unwrap_or(&[]);
                // The wall ring, reached staying down, comes on and off the wall on its leads
                // where one fits and cuts no harder than the ring itself ([`wall_lead`]).
                let lead = match (&wall, *ring, n > 0, at) {
                    (Some(w), 0, true, Some(zq)) if (zq - z).abs() <= TOL => {
                        let peak = match peaks.iter().find(|e| e.0 == (pn, n)) {
                            Some(e) => e.1,
                            None => {
                                let v = w.ring_peak(kernel, lp, cutter.radius)?;
                                peaks.push(((pn, n), v));
                                v
                            }
                        };
                        wall_lead(kernel, w, lp, start, cutter.radius, true, peak)?
                    }
                    _ => None,
                };
                if let Some(WallLead { segs, pair, .. }) = &lead {
                    let to = pair.ins.first().or(segs.first()).map(|s| s.start()).unwrap_or(p);
                    let linked = match here {
                        Some(h) => link_inside(kernel, bounded, h, to)?,
                        None => false,
                    };
                    let there = if linked {
                        path.line(v3(to, z), feeds.cutting);
                        true
                    } else {
                        match plan.rings.get(ring + 1) {
                            Some((_, swept)) if plan.stepover_used <= cutter.radius => {
                                stay_down(kernel, &mut path, swept, Some(bounded), to, z, passes, feeds)?
                            }
                            _ => false,
                        }
                    };
                    if there {
                        path.segs_at(&pair.ins, z);
                        path.segs_at(segs, z);
                        path.segs_at(&pair.outs, z);
                        continue;
                    }
                }
                if n > 0
                    && let (Some(h), Some(zq)) = (here, at)
                    && (zq - z).abs() <= TOL
                    && link_inside(kernel, bounded, h, p)?
                {
                    path.line(v3(p, z), feeds.cutting);
                    path.segs_at(&segs, z);
                    continue;
                }
                // Or routed through the rings inside this one, all cut by now (innermost first),
                // its first and last legs inside the region this ring bounds (so across the one
                // stepover band only), when that beats a lift. Only at a stepover within the tool
                // radius, where the swept rings' region grown by the radius is surely cut.
                if n > 0
                    && plan.stepover_used <= cutter.radius
                    && let Some((_, swept)) = plan.rings.get(ring + 1)
                    && stay_down(kernel, &mut path, swept, Some(bounded), p, z, passes, feeds)?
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
                    path.line(v3(p, z_above), feeds.cutting);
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
    Ok(path.finish(passes.clearance_height))
}

/// What the wall ring's leads need: their shape, the material the wall ring cuts (the floor the
/// tool reaches less what the inner rings swept), and the ring's straight side cut.
pub(crate) struct WallLeads {
    pub leads: Leads,
    /// The wall ring's tool-centre region: every lead stays inside it.
    pub wall: Vec<Region2>,
    pub band: Vec<Region2>,
    /// The ring's straight side cut (radians); a lead may take up to the larger of this and the
    /// ring's own peak ([`WallLeads::ring_peak`]).
    pub limit: f64,
}

/// A wall ring's lead as [`wall_lead`] finds it: the ring restarted where the lead meets it, the
/// arc on and off, and the worst engagement measured on each arc-on segment (radians).
pub(crate) struct WallLead {
    pub segs: Vec<Seg2>,
    pub pair: LeadPair,
    pub worst: Vec<f64>,
}

/// How much more than the ring's own peak (radians) a lead's engagement may measure: rounding,
/// not geometry.
const LEAD_ENGAGE_SLACK: f64 = 1e-3;

/// The wall ring's leads for a pocket with `passes.leads` (George, 2026-12-07: arc on and arc
/// off), or `None`: no leads asked, no inner ring, or a stepover above the tool radius (then the
/// inner rings' sweep is not surely everything inside the wall ring's band). With `None` the
/// pocket is exactly as before.
///
/// Vera's condition (arc plan, 2026-12-07): the tool along the whole lead stays inside what the
/// inner rings swept, plus what the wall ring cuts, and takes no more engagement than the
/// ring's straight side cut. The lead's centre stays inside the wall ring's tool-centre region,
/// so it removes nothing the pocket wouldn't; its engagement is measured exactly against the
/// band left for the wall ring, every eighth of the tool radius along it.
pub(crate) fn wall_leads<K: Regions>(
    kernel: &K,
    plan: &Rings,
    cutter: Cutter,
    passes: &Passes,
    stop: Stop,
) -> Result<Option<WallLeads>, ToolpathError> {
    let Some(leads) = passes.leads.filter(wants_lead) else { return Ok(None) };
    let (Some(wall), Some(inner)) = (plan.rings.first(), plan.rings.get(1)) else { return Ok(None) };
    if plan.stepover_used > cutter.radius {
        return Ok(None);
    }
    let limit = side_cut_angle(plan.stepover_used.min(cutter.radius), cutter.radius);
    WallLeads::new(kernel, leads, wall.1.clone(), &inner.1, cutter.radius, limit, stop).map(Some)
}

impl WallLeads {
    /// Leads of shape `leads` onto a wall ring whose tool-centre region is `wall`, after the
    /// tool centre has swept all of `swept`, held to engagement `limit` (radians).
    pub(crate) fn new<K: Regions>(
        kernel: &K,
        leads: Leads,
        wall: Vec<Region2>,
        swept: &[Region2],
        radius: f64,
        limit: f64,
        stop: Stop,
    ) -> Result<WallLeads, ToolpathError> {
        let reach = offset_regions_until(kernel, &wall, radius, stop)?;
        let swept = offset_regions_until(kernel, swept, radius, stop)?;
        let band = kernel.region_boolean(&reach, &swept, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
        Ok(WallLeads { leads, wall, band, limit })
    }

    /// The peak engagement of the wall ring loop `lp` itself against the band it cuts, measured
    /// as a lead's is ([`engagement_along`]): at an inside corner the ring bites more than its
    /// straight side cut, and a lead may bite as much (Vera, #244 ruling, 2026-12-07).
    pub(crate) fn ring_peak<K: Regions>(&self, kernel: &K, lp: &Loop2, radius: f64) -> Result<f64, ToolpathError> {
        Ok(engagement_along(kernel, &self.band, &lp.segs, radius, f64::INFINITY)?.map_or(0.0, |w| w.into_iter().fold(0.0, f64::max)))
    }
}

/// The wall ring loop `lp` restarted where its lead goes and the lead, or `None` when no lead
/// fits: tried at the ring's start `start` (nearest where the tool is), the middle of that
/// segment, and the middle of the ring's longest segment, each with the lead shrunk as a
/// contour shrinks it; a lead whose engagement measures anywhere over the larger of the ring's
/// straight side cut and `ring_peak` (the ring's own peak, at its inside corners) is not taken.
///
/// Vera's ruling on #244 (2026-12-07): the lead's tool stays inside what the inner rings swept
/// plus the wall ring's band (its centre stays in the wall ring's tool-centre region, so it
/// only takes, a little earlier, what the ring takes), and peaks no higher than the ring does.
/// An arc on, coming tangent into a full-stepover band, turns its front toward the wall while
/// still going in, so it measures over a straight side cut; a ring with no inside corner (a
/// round pocket) peaks at its straight side cut, so there only the arc off is taken (at the
/// ring's start): it leaves into what the ring has just cut. That is no Note: the ring starts
/// as it would without leads.
///
/// With `elsewhere` false, only the ring's start is tried (a ring whose slowed stretches are
/// measured from its start).
pub(crate) fn wall_lead<K: Regions>(
    kernel: &K,
    w: &WallLeads,
    lp: &Loop2,
    start: usize,
    radius: f64,
    elsewhere: bool,
    ring_peak: f64,
) -> Result<Option<WallLead>, ToolpathError> {
    let allowed = w.limit.max(ring_peak) + LEAD_ENGAGE_SLACK;
    let longest = lp.segs.iter().enumerate().max_by(|a, b| a.1.length().total_cmp(&b.1.length())).map(|(i, _)| i).unwrap_or(0);
    let mut off_only = None;
    let tries: &[(usize, f64)] = if elsewhere { &[(start, 0.0), (start, 0.5), (longest, 0.5)] } else { &[(start, 0.0)] };
    for &(i, t) in tries {
        let segs = split_full_circles(restart_loop(lp, i, t));
        let Some(pair) = lead_at(kernel, &segs, &w.wall, RegionPlace::Inside, w.leads)? else { continue };
        if let Some(worst) = engagement_along(kernel, &w.band, &pair.ins, radius, allowed)? {
            return Ok(Some(WallLead { segs, pair, worst }));
        }
        if off_only.is_none() && i == start && t == 0.0 && !pair.outs.is_empty() {
            off_only = Some(WallLead { segs, pair: LeadPair { ins: Vec::new(), outs: pair.outs }, worst: Vec::new() });
        }
    }
    Ok(off_only)
}

/// The tool's worst engagement on each of `segs` against `material`, measured exactly every
/// eighth of the tool radius (both ends of every segment included, each with its own
/// direction), or `None` as soon as one measures over `limit`.
fn engagement_along<K: Regions>(kernel: &K, material: &[Region2], segs: &[Seg2], radius: f64, limit: f64) -> Result<Option<Vec<f64>>, ToolpathError> {
    let step = radius / 8.0;
    let mut out = Vec::with_capacity(segs.len());
    for seg in segs {
        let n = ((seg.length() / step).ceil() as usize).clamp(2, 4096);
        let mut worst: f64 = 0.0;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let a = engagement(kernel, material, seg.point_at(t), radius, Some(seg.derivative(t)))?;
            if a > limit {
                return Ok(None);
            }
            worst = worst.max(a);
        }
        out.push(worst);
    }
    Ok(Some(out))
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
    let Some(at) = path.pos() else { return Ok(false) };
    if (at[2] - z).abs() > TOL {
        return Ok(false);
    }
    let budget = link::stay_down_budget(passes.retract_height - z, feeds.cutting, feeds.plunge);
    let Some(points) = link::route(kernel, swept, ends, Vec2::new(at[0], at[1]), to, budget)? else { return Ok(false) };
    for q in points {
        path.line(v3(q, z), feeds.cutting);
    }
    Ok(true)
}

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
