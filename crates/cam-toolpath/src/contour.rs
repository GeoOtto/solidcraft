//! 2D contour: the tool runs round the boundary of a region, outside it, inside it or on it,
//! at every depth level, entering by a tangent lead arc or a ramp along the contour.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Move, Passes, Side};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{TOL, check_regions, restart_loop, split_full_circles};
use crate::offset::offset_regions;
use crate::{Cutter, Feeds, ToolpathError, check_passes, depth_levels};

/// Contour moves round `regions` (the area the chosen edges enclose) on `side`, climb milling.
pub fn contour<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    cutter: Cutter,
    side: Side,
    passes: &Passes,
    feeds: &Feeds,
) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let paths = centre_loops(kernel, regions, cutter, side, passes.radial_stock_to_leave)?;
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    for lp in &paths.loops {
        let (segs, lead) = start_and_lead(kernel, lp, &paths, passes.lead_radius)?;
        let mut z_above = passes.top;
        for (i, &z) in levels.iter().enumerate() {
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
pub fn centre_loops<K: Regions>(kernel: &K, regions: &[Region2], cutter: Cutter, side: Side, stock: f64) -> Result<CentreLoops, ToolpathError> {
    let d = cutter.radius + stock;
    if d <= 0.0 && side != Side::On {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: stock });
    }
    match side {
        Side::Outside => {
            let grown = offset_regions(kernel, regions, d)?;
            // Round the outside clockwise: the part is on the right.
            let loops = grown.iter().map(|r| r.outer.reversed()).collect();
            Ok(CentreLoops { loops, keep: Some((grown, RegionPlace::Outside)) })
        }
        Side::Inside => {
            let shrunk = offset_regions(kernel, regions, -d)?;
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
        let probes = [lead_in.start(), lead_in.mid(), lead_out.mid(), lead_out.end(), c];
        let mut fits = true;
        for q in probes {
            for region in keep {
                let at = kernel.region_place(region, q).map_err(ToolpathError::kernel)?;
                let ok = match place {
                    RegionPlace::Outside => at == RegionPlace::Outside,
                    _ => true,
                };
                fits &= ok;
            }
            if *place == RegionPlace::Inside {
                let mut inside_any = false;
                for region in keep {
                    inside_any |= kernel.region_place(region, q).map_err(ToolpathError::kernel)? == RegionPlace::Inside;
                }
                fits &= inside_any;
            }
        }
        if fits {
            return Ok((segs, Some((lead_in, lead_out))));
        }
        rho /= 2.0;
    }
    Ok((segs, None))
}
