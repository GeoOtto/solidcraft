//! 2D contour: the tool runs round the boundary of a region, outside it, inside it or on it,
//! at every depth level, entering by a tangent lead arc or a ramp along the contour.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Move, Passes, Side};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{TOL, arc_meets_seg, check_regions, restart_loop, split_full_circles};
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
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let paths = centre_loops(kernel, regions, cutter, side, passes.radial_stock_to_leave, stop)?;
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    for lp in &paths.loops {
        let (segs, lead) = start_and_lead(kernel, lp, &paths, passes.lead_radius, cutter.radius)?;
        let mut z_above = passes.top;
        for (i, &z) in levels.iter().enumerate() {
            stop.check()?;
            path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
            let p = segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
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
    Ok(path.finish(passes.clearance_height))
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

/// Where a contour starts, best first: its corners, so the mark the lead leaves on the wall sits
/// at a corner rather than in the middle of a face (George, 2026-12-07). A corner is a joint
/// where the path turns by at least [`CORNER_TURN`], or the middle of an arc of at least that
/// sweep no wider than twice the tool radius (the arc a tool centre runs round an outside
/// corner, or a small fillet). The sharpest turn comes first; the middle of the longest segment
/// comes last, for a loop with no corner (a circle).
fn starts(lp: &Loop2, tool_radius: f64) -> Vec<(usize, f64)> {
    let n = lp.segs.len();
    let mut corners: Vec<(f64, usize, f64)> = Vec::new();
    for (i, seg) in lp.segs.iter().enumerate() {
        let prev = &lp.segs[(i + n - 1) % n];
        if let (Some(a), Some(b)) = (prev.end_tangent().normalized(), seg.start_tangent().normalized()) {
            let turn = a.dot(b).clamp(-1.0, 1.0).acos();
            if turn >= CORNER_TURN {
                corners.push((turn, i, 0.0));
            }
        }
        if let Seg2::Arc { radius, sweep, .. } = seg
            && sweep.abs() >= CORNER_TURN
            && *radius <= 2.0 * tool_radius + TOL
        {
            corners.push((sweep.abs(), i, 0.5));
        }
    }
    corners.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<(usize, f64)> = corners.into_iter().map(|(_, i, t)| (i, t)).collect();
    let longest = lp.segs.iter().enumerate().max_by(|a, b| a.1.length().total_cmp(&b.1.length())).map(|(i, _)| i).unwrap_or(0);
    out.push((longest, 0.5));
    out
}

/// The least turn (radians) that makes a corner to start a contour at: 30°.
pub const CORNER_TURN: f64 = std::f64::consts::FRAC_PI_6;

/// `lp` restarted at its first start ([`starts`]) where a lead of at most `radius` fits on the
/// free side, with the lead-in and lead-out arcs there; with no lead wanted, or none fitting
/// anywhere, restarted at its first start with no lead.
fn start_and_lead<K: Regions>(
    kernel: &K,
    lp: &Loop2,
    paths: &CentreLoops,
    radius: f64,
    tool_radius: f64,
) -> Result<(Vec<Seg2>, Option<(Seg2, Seg2)>), ToolpathError> {
    let candidates = starts(lp, tool_radius);
    let restart = |(i, t): (usize, f64)| split_full_circles(restart_loop(lp, i, t));
    let first = candidates.first().copied().unwrap_or((0, 0.5));
    if restart(first).is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let (Some((keep, place)), true) = (&paths.keep, radius > TOL) else {
        return Ok((restart(first), None));
    };
    for &c in &candidates {
        let segs = restart(c);
        if let Some(lead) = lead_at(kernel, &segs, keep, *place, radius)? {
            return Ok((segs, Some(lead)));
        }
    }
    Ok((restart(first), None))
}

/// The lead-in and lead-out arcs (at most `radius`, halved up to three times to fit) at the start
/// of `segs`, on the free side, meeting no loop of `keep` but where they touch the contour.
fn lead_at<K: Regions>(kernel: &K, segs: &[Seg2], keep: &[Region2], place: RegionPlace, radius: f64) -> Result<Option<(Seg2, Seg2)>, ToolpathError> {
    let Some(first) = segs.first() else {
        return Ok(None);
    };
    let p = first.start();
    let Some(d) = first.start_tangent().normalized() else {
        return Ok(None);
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
            return Ok(Some((lead_in, lead_out)));
        }
        rho /= 2.0;
    }
    Ok(None)
}
