//! 2D contour: the tool runs round the boundary of a region, outside it, inside it or on it,
//! at every depth level, entering by a tangent lead arc or a ramp along the contour.
//!
//! **Wear compensation** ([`contour_comp`], cam-plan "Plan - Cutter compensation"): the path is
//! still the nominal tool centre, and each loop at each level is entered and left on a straight
//! lead perpendicular to the middle of its longest straight segment, on the free side, `lead`
//! long, with a compensation marker before each: on (`Left`, the tool's side along climb motion
//! with M03) before the lead-in, off before the lead-out. The control then moves the wall by the
//! wear in its D register. A loop with no straight segment, or no room for the lead on its free
//! side, or a contour on the boundary (no side to compensate), runs uncompensated as Computer
//! would, and is named as a [`FindingKind::Uncompensated`] finding (George's rule: make the
//! toolpath, name the problem). With a ramp angle, each level is reached by zigzagging down along
//! the lead before compensation turns on (the lead is clear of the part); without one, by a
//! plunge at the lead's free end, as Computer's lead arcs do.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{CompSide, Finding, FindingKind, Move, Passes, Side};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{TOL, arc_meets_seg, check_regions, line_hits_seg, restart_loop, split_full_circles};
use crate::offset::offset_regions_until;
use crate::{Cutter, Feeds, Stop, ToolpathError, check_passes, depth_levels};

/// Contour moves round `regions` (the area the chosen edges enclose) on `side`, climb milling.
pub fn contour<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    feeds: &Feeds,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    contour_with(kernel, regions, cutter, side, passes, feeds, None, stop).map(|(moves, _)| moves)
}

/// The shortest straight compensation lead (mm): the Haas post's default minimum (0.1 in).
pub const COMP_LEAD_MIN: f64 = 2.54;

/// [`contour`] with wear compensation: every loop it can is cut between compensation markers on
/// straight leads `max(lead_radius, COMP_LEAD_MIN)` long; the others run uncompensated, each named.
pub fn contour_comp<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let lead = if passes.lead_radius.is_finite() { passes.lead_radius.max(COMP_LEAD_MIN) } else { COMP_LEAD_MIN };
    contour_with(kernel, regions, cutter, side, passes, feeds, Some(lead), stop)
}

#[allow(clippy::too_many_arguments)]
fn contour_with<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    feeds: &Feeds,
    comp: Option<f64>,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let paths = centre_loops(kernel, regions, cutter, side, passes.radial_stock_to_leave, stop)?;
    let levels = depth_levels(passes)?;
    let last = levels.last().copied().unwrap_or(passes.bottom);
    let mut path = Path::new(*feeds);
    let mut findings = Vec::new();
    for lp in &paths.loops {
        // Wear compensation: a straight lead on the free side, if the loop has room for one.
        let straight = match comp {
            Some(length) => {
                let found = straight_lead(kernel, lp, &paths, length)?;
                if found.is_none() {
                    let at = lp.segs.first().map_or(Vec2::new(0.0, 0.0), |s| s.start());
                    findings.push(Finding { at: [at.x, at.y, last], kind: FindingKind::Uncompensated });
                }
                found
            }
            None => None,
        };
        let (segs, lead) = match &straight {
            Some((segs, _)) => (segs.clone(), None),
            None => start_and_lead(kernel, lp, &paths, passes.lead_radius)?,
        };
        let mut z_above = passes.top;
        for (i, &z) in levels.iter().enumerate() {
            stop.check()?;
            path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
            let p = segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
            if let Some((_, q)) = straight {
                // Down beside the loop at the lead's free end, compensation on along the lead,
                // round, off along the same lead back out.
                match passes.ramp_angle {
                    // Zigzag down along the lead itself (clear of the part, uncompensated), so the
                    // ramp angle holds here too and no level is entered by plunging into stock.
                    Some(angle) => {
                        path.retract_and_enter(q, z_above, passes.retract_height, passes.clearance_height);
                        zigzag_down(&mut path, q, p, z_above, z, angle)?;
                    }
                    None => path.retract_and_enter(q, z, passes.retract_height, passes.clearance_height),
                }
                path.compensation(Some(CompSide::Left));
                path.line([p.x, p.y, z], feeds.cutting);
                path.segs_at(&segs, z);
                path.compensation(None);
                path.line([q.x, q.y, z], feeds.cutting);
                z_above = z;
                continue;
            }
            match (passes.ramp_angle, lead) {
                (Some(angle), _) => {
                    path.retract_and_enter(p, z_above, passes.retract_height, passes.clearance_height);
                    let rest = path.ramp_on_loop(&segs, z_above, z, angle);
                    path.segs_at(&rest, z);
                }
                (None, Some((lead_in, lead_out))) => {
                    path.retract_and_enter(lead_in.start(), z, passes.retract_height, passes.clearance_height);
                    path.segs_at(&[lead_in], z);
                    path.segs_at(&segs, z);
                    path.segs_at(&[lead_out], z);
                }
                (None, None) => {
                    path.retract_and_enter(p, z, passes.retract_height, passes.clearance_height);
                    path.segs_at(&segs, z);
                }
            }
            z_above = z;
        }
    }
    Ok((path.finish(passes.clearance_height), findings))
}

/// Down from `z_from` to `z_to` back and forth along the line `q`-`p`, starting and ending at
/// `q`, never steeper than `angle`: an even number of legs, each dropping the same height. An
/// angle so shallow that it needs more than [`MAX_ZIGZAG_LEGS`] legs is refused by name.
fn zigzag_down(path: &mut Path, q: Vec2, p: Vec2, z_from: f64, z_to: f64, angle: f64) -> Result<(), ToolpathError> {
    let drop = z_from - z_to;
    if drop <= TOL {
        path.line([q.x, q.y, z_to], path.feeds().plunge);
        return Ok(());
    }
    let legs = drop / (q.dist(p) * angle.tan());
    if !(legs.is_finite() && legs <= MAX_ZIGZAG_LEGS as f64) {
        return Err(ToolpathError::Parameter { name: "ramp angle (too shallow to zigzag down the compensation lead)", value: angle });
    }
    let mut legs = (legs.ceil() as usize).max(1);
    legs += legs % 2;
    let step = drop / legs as f64;
    let ramp = path.feeds().ramp;
    for k in 1..=legs {
        let at = if k % 2 == 1 { p } else { q };
        path.line([at.x, at.y, z_from - step * k as f64], ramp);
    }
    Ok(())
}

/// The most back-and-forth legs a zigzag down a compensation lead may take.
pub const MAX_ZIGZAG_LEGS: usize = 2000;

/// `lp` restarted at the middle of its longest straight segment, and the free end of a straight
/// lead `length` long square to it there, when the lead stays clear of the kept-out region (it
/// meets it only where it touches the loop). `None`: no straight segment, no side, or no room.
fn straight_lead<K: Regions>(kernel: &K, lp: &Loop2, paths: &CentreLoops, length: f64) -> Result<Option<(Vec<Seg2>, Vec2)>, ToolpathError> {
    let Some((keep, place)) = &paths.keep else { return Ok(None) };
    let longest = lp
        .segs
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s, Seg2::Line { .. }))
        .max_by(|a, b| a.1.length().total_cmp(&b.1.length()))
        .map(|(i, _)| i);
    let Some(i) = longest else { return Ok(None) };
    let segs = split_full_circles(restart_loop(lp, i, 0.5));
    let Some(first) = segs.first() else { return Ok(None) };
    let p = first.start();
    let Some(d) = first.start_tangent().normalized() else { return Ok(None) };
    // Material is on the right of climb motion, so the free side is the left.
    let q = p + d.perp() * length;
    for region in keep {
        for l in region.loops() {
            if l.segs.iter().any(|s| line_hits_seg(q, p, s)) {
                return Ok(None);
            }
        }
    }
    let mut inside_any = false;
    for region in keep {
        inside_any |= kernel.region_place(region, q).map_err(ToolpathError::kernel)? == RegionPlace::Inside;
    }
    let free = match place {
        RegionPlace::Outside => !inside_any,
        _ => inside_any,
    };
    Ok(free.then_some((segs, q)))
}

/// The tool-centre loops of a contour, oriented for climb milling (material on the tool's
/// right), and the region the tool centre may not enter for its leads.
pub struct CentreLoops {
    pub loops: Vec<Loop2>,
    /// The tool centre must stay `Outside` (outside contours) or `Inside` (inside contours) this
    /// region; `None` for a contour on the boundary.
    pub keep: Option<(Vec<Region2>, RegionPlace)>,
}

/// The loops the tool centre follows for a contour on `side` of `regions`, leaving `stock`.
pub fn centre_loops<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    stock: f64,
    stop: Stop,
) -> Result<CentreLoops, ToolpathError> {
    let d = cutter.radius + stock;
    if d <= 0.0 && side != Side::On {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: stock });
    }
    match side {
        Side::Outside => {
            let grown = offset_regions_until(kernel, regions, d, stop)?;
            // Round the outside clockwise: the part is on the right.
            let loops = grown.iter().map(|r| r.outer.reversed()).collect();
            Ok(CentreLoops { loops, keep: Some((grown, RegionPlace::Outside)) })
        }
        Side::Inside => {
            let shrunk = offset_regions_until(kernel, regions, -d, stop)?;
            if shrunk.is_empty() {
                return Err(ToolpathError::ToolDoesNotFit);
            }
            // Outer loops counter-clockwise and holes clockwise already put the wall on the right.
            let loops = shrunk.iter().flat_map(|r| r.loops().cloned()).collect();
            Ok(CentreLoops { loops, keep: Some((shrunk, RegionPlace::Inside)) })
        }
        Side::On => Ok(CentreLoops { loops: regions.iter().flat_map(|r| r.loops().cloned()).collect(), keep: None }),
    }
}

/// How near `p` (mm) a lead arc may meet the contour: they touch there, and a tangent meeting
/// comes back from the circle-line maths as two points up to the square root of rounding apart.
const TOUCH: f64 = 1e-3;

/// `lp` restarted at the middle of its longest segment, and the lead-in and lead-out arcs there
/// when a lead of at most `radius` fits on the free side.
fn start_and_lead<K: Regions>(kernel: &K, lp: &Loop2, paths: &CentreLoops, radius: f64) -> Result<(Vec<Seg2>, Option<(Seg2, Seg2)>), ToolpathError> {
    let longest = lp.segs.iter().enumerate().max_by(|a, b| a.1.length().total_cmp(&b.1.length())).map(|(i, _)| i).unwrap_or(0);
    let segs = split_full_circles(restart_loop(lp, longest, 0.5));
    let Some(first) = segs.first() else {
        return Err(ToolpathError::NoGeometry);
    };
    let (Some((keep, place)), true) = (&paths.keep, radius > TOL) else {
        return Ok((segs, None));
    };
    let p = first.start();
    let Some(d) = first.start_tangent().normalized() else {
        return Ok((segs, None));
    };
    let free = d.perp();
    let mut rho = radius;
    for _ in 0..4 {
        let c = p + free * rho;
        let lead_in = Seg2::Arc { center: c, radius: rho, start: (-d).angle(), sweep: std::f64::consts::FRAC_PI_2 };
        let lead_out = Seg2::Arc { center: c, radius: rho, start: (-free).angle(), sweep: std::f64::consts::FRAC_PI_2 };
        // Exact: neither arc meets a loop of the kept-out region except where it touches the
        // contour at `p`, and the lead-in's middle lies on the free side.
        let mut fits = true;
        'loops: for region in keep {
            for lp in region.loops() {
                for seg in &lp.segs {
                    let meets = arc_meets_seg(&lead_in, seg).into_iter().chain(arc_meets_seg(&lead_out, seg));
                    if meets.into_iter().any(|q| q.dist(p) > TOUCH) {
                        fits = false;
                        break 'loops;
                    }
                }
            }
        }
        if fits {
            let q = lead_in.mid();
            let mut inside_any = false;
            for region in keep {
                inside_any |= kernel.region_place(region, q).map_err(ToolpathError::kernel)? == RegionPlace::Inside;
            }
            fits = match place {
                RegionPlace::Outside => !inside_any,
                _ => inside_any,
            };
        }
        if fits {
            return Ok((segs, Some((lead_in, lead_out))));
        }
        rho /= 2.0;
    }
    Ok((segs, None))
}
