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
        let (segs, lead) = start_and_lead(kernel, lp, &paths, passes.lead_radius)?;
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

/// Contour moves with several passes (Fusion's "multiple stepovers" and "finishing passes"):
/// at every depth, `stepovers` roughing passes `passes.stepover` apart, working in toward the
/// edge; then, at the final depth only, `finish_passes` passes `finish_stepover` apart, the last
/// one on the edge less the radial stock. Each pass is entered as [`contour`] enters its loops.
/// With one roughing pass and no finishing pass this is [`contour`].
#[allow(clippy::too_many_arguments)]
pub fn contour_passes<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    stepovers: u32,
    finish_passes: u32,
    finish_stepover: f64,
    feeds: &Feeds,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    if stepovers == 1 && finish_passes == 0 {
        return contour(kernel, regions, cutter, side, passes, feeds, stop);
    }
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if !(1..=MAX_PASSES).contains(&stepovers) || finish_passes > MAX_PASSES {
        return Err(ToolpathError::TooManyPasses);
    }
    if stepovers > 1 && !(passes.stepover.is_finite() && passes.stepover > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepover", value: passes.stepover });
    }
    if !(finish_stepover.is_finite() && finish_stepover >= 0.0) || (finish_passes > 1 && finish_stepover <= 0.0) {
        return Err(ToolpathError::Parameter { name: "finishing stepover", value: finish_stepover });
    }
    if side == Side::On {
        return Err(ToolpathError::Unsupported("several passes on a contour run on the edge (no side to step toward)"));
    }
    let stock = passes.radial_stock_to_leave;
    let finish_band = f64::from(finish_passes) * finish_stepover;
    // Stock left by each pass, outermost first.
    let rough: Vec<f64> = (0..stepovers).rev().map(|k| stock + finish_band + f64::from(k) * passes.stepover).collect();
    let finish: Vec<f64> = (0..finish_passes).rev().map(|j| stock + f64::from(j) * finish_stepover).collect();
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    let last = levels.len();
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        let finishing = i + 1 == last && finish.is_empty();
        path.section(&format!("depth {}", i + 1), finishing);
        for &left in &rough {
            pass_round(kernel, &mut path, regions, cutter, side, left, passes, z_above, z, false, stop)?;
        }
        z_above = z;
    }
    if let Some(&z) = levels.last()
        && !finish.is_empty()
    {
        // The finishing band stands the whole height of the wall: enter on a lead from the
        // roughed side when one fits, else down a ramp from the top, else as contour does.
        path.section("finish", true);
        for &left in &finish {
            pass_round(kernel, &mut path, regions, cutter, side, left, passes, passes.top, z, true, stop)?;
        }
    }
    Ok(path.finish(passes.clearance_height))
}

/// Most roughing (or finishing) passes a contour takes (as `doc` caps them).
pub const MAX_PASSES: u32 = 50;

/// One pass round every loop of `regions` on `side`, leaving `left`, at `z`, entered from
/// `z_above` by a ramp along the loop, or a lead arc (first, when `lead_first`), or straight
/// down.
#[allow(clippy::too_many_arguments)]
fn pass_round<K: Regions>(
    kernel: &K,
    path: &mut Path,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    left: f64,
    passes: &Passes,
    z_above: f64,
    z: f64,
    lead_first: bool,
    stop: Stop,
) -> Result<(), ToolpathError> {
    let paths = centre_loops(kernel, regions, cutter, side, left, stop)?;
    for lp in &paths.loops {
        stop.check()?;
        let (segs, lead) = start_and_lead(kernel, lp, &paths, passes.lead_radius)?;
        let p = segs.first().map(|s| s.start()).unwrap_or(Vec2::new(0.0, 0.0));
        // A lead arc when asked first, or when there is no ramp to come down on.
        let ramp = passes.ramp_angle.filter(|_| z_above > z && !(lead_first && lead.is_some()));
        match (ramp, lead) {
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
            _ => {
                path.retract_and_enter(p, z, passes.retract_height, passes.clearance_height);
                path.segs_at(&segs, z);
            }
        }
    }
    Ok(())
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
