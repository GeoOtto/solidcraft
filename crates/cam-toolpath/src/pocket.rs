//! 2D pocket: offset clearing. At each depth the tool runs the rings of the region shrunk by the
//! tool radius plus the stock to leave, then by one more stepover each ring, innermost first, so
//! it starts in the middle and works out to the wall. Islands are holes of the region and are
//! cleared round the same way.

use cad_values::{Loop2, Region2, Vec2};
use solidcraft_cam_model::{Move, Passes};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::{Path, v3};
use crate::geom2::{TOL, check_regions, line_hits_seg, nearest_start, restart_loop, split_full_circles};
use crate::offset::offset_regions;
use crate::{Cutter, Feeds, MAX_LEVELS, ToolpathError, check_passes, depth_levels};

/// Pocket moves clearing `regions` (pocket floors, islands as holes), climb milling.
pub fn pocket<K: Regions>(kernel: &K, regions: &[Region2], cutter: Cutter, passes: &Passes, feeds: &Feeds) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let rings = rings(kernel, regions, cutter, passes)?;
    let Some(allowed) = rings.first().map(|r| r.1.clone()) else {
        return Err(ToolpathError::ToolDoesNotFit);
    };
    let order = cutting_order(&rings);
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    let mut z_above = passes.top;
    for (i, &z) in levels.iter().enumerate() {
        path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
        for (n, lp) in order.iter().enumerate() {
            let here = path.pos().map(|p| Vec2::new(p[0], p[1]));
            let start = here.map(|p| nearest_start(lp, p)).unwrap_or(0);
            let segs = split_full_circles(restart_loop(lp, start, 0.0));
            let Some(p) = segs.first().map(|s| s.start()) else { continue };
            // The level the tool is at when it links: the floor just cut, or the one above.
            let link_z = if n == 0 { z_above } else { z };
            let stay = match (here, path.pos()) {
                (Some(h), Some(pos)) if (pos[2] - link_z).abs() <= TOL => link_inside(kernel, &allowed, h, p)?,
                _ => false,
            };
            if stay {
                path.line(v3(p, link_z), feeds.cutting);
            } else {
                path.retract_and_enter(p, link_z, passes.retract_height, passes.clearance_height);
            }
            if n == 0 {
                match passes.ramp_angle {
                    Some(angle) => {
                        let rest = path.ramp_on_loop(&segs, z_above, z, angle);
                        path.segs_at(&rest, z);
                        continue;
                    }
                    None => path.line(v3(p, z), feeds.plunge),
                }
            }
            path.segs_at(&segs, z);
        }
        z_above = z;
    }
    Ok(path.finish(passes.clearance_height))
}

/// The clearing rings: `(offset distance, regions)` from the wall ring inward, every one
/// non-empty. Errors when the tool does not fit at all.
pub fn rings<K: Regions>(kernel: &K, regions: &[Region2], cutter: Cutter, passes: &Passes) -> Result<Vec<(f64, Vec<Region2>)>, ToolpathError> {
    let s = passes.stepover;
    if !(s.is_finite() && s > 0.0 && s <= 2.0 * cutter.radius) {
        return Err(ToolpathError::Parameter { name: "stepover", value: s });
    }
    let first = cutter.radius + passes.radial_stock_to_leave;
    if first <= 0.0 {
        return Err(ToolpathError::Parameter { name: "radial stock to leave", value: passes.radial_stock_to_leave });
    }
    let mut out = Vec::new();
    for k in 0..MAX_LEVELS {
        let d = first + s * k as f64;
        let shrunk = offset_regions(kernel, regions, -d)?;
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

/// Every ring's loops, innermost ring first; in a ring, each region's outer loop then its holes.
fn cutting_order(rings: &[(f64, Vec<Region2>)]) -> Vec<Loop2> {
    rings.iter().rev().flat_map(|(_, regions)| regions.iter().flat_map(|r| r.loops().cloned())).collect()
}

/// Whether the straight move `a`-`b` stays inside the tool-centre region `allowed` (so the tool
/// stays down for it without touching a wall): it crosses no loop of it and its points between
/// are inside.
fn link_inside<K: Regions>(kernel: &K, allowed: &[Region2], a: Vec2, b: Vec2) -> Result<bool, ToolpathError> {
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
