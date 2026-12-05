//! 2D chamfer: a pointed tool (chamfer mill, spot drill, countersink) runs round the top edges
//! of a region and cuts a chamfer of a given width into them.
//!
//! The tool is a cone of half angle `a` (half its included tip angle) from a sharp tip. With its
//! tip `h` below the top face and its axis `d` from an edge, the cone meets the top face on a
//! circle of radius `h tan a`, so it cuts `h tan a - d` into the part there, and it meets the
//! edge's wall `d / tan a` above its tip. For a chamfer `w` wide whose wall leg ends `tip_offset`
//! above the tip (so the tip never rides the corner):
//!
//! - `h = w / tan a + tip_offset` and `d = tip_offset * tan a`,
//!
//! so the tool centre runs on the region grown by `d` (exact, through [`crate::offset`]). Every
//! loop of the region is chamfered: the outer one from outside, each hole from inside it.

use cad_values::Region2;
use solidcraft_cam_model::{Move, Tool};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{check_regions, restart_loop, split_full_circles};
use crate::offset::offset_regions_until;
use crate::{Feeds, Stop, ToolpathError};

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
/// `half_angle` and cutting radius `radius`.
pub fn chamfer_geometry(width: f64, tip_offset: f64, half_angle: f64, radius: f64) -> Result<(f64, f64), ToolpathError> {
    if !(width.is_finite() && width > 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer width", value: width });
    }
    if !(tip_offset.is_finite() && tip_offset >= 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer tip offset", value: tip_offset });
    }
    if !(half_angle.is_finite() && half_angle > 1e-3 && half_angle < std::f64::consts::FRAC_PI_2 - 1e-3) {
        return Err(ToolpathError::Parameter { name: "tool tip angle", value: 2.0 * half_angle });
    }
    let t = half_angle.tan();
    let depth = width / t + tip_offset;
    let offset = tip_offset * t;
    // The cone must still be cutting where it meets the top face.
    if depth * t > radius + 1e-9 {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    Ok((depth, offset))
}

/// Chamfer moves round every loop of `regions` with `tool` (which needs a tip angle).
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
) -> Result<Vec<Move>, ToolpathError> {
    check_regions(regions)?;
    if regions.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let Some(tip) = tool.tip_angle else {
        return Err(ToolpathError::Parameter { name: "tool tip angle (none)", value: f64::NAN });
    };
    let ChamferHeights { top, retract, clearance } = heights;
    if !(top.is_finite() && retract.is_finite() && clearance.is_finite() && retract > top && clearance >= retract) {
        return Err(ToolpathError::Parameter { name: "chamfer heights", value: retract });
    }
    let (depth, offset) = chamfer_geometry(width, tip_offset, tip / 2.0, tool.diameter / 2.0)?;
    let centre = offset_regions_until(kernel, regions, offset, stop)?;
    let z = top - depth;
    let mut path = Path::new(*feeds);
    path.section("chamfer", true);
    for region in &centre {
        for lp in region.loops() {
            stop.check()?;
            // Climb: the part on the tool's right, so every loop of the grown region runs
            // reversed (the outer one clockwise, each hole counter-clockwise).
            let segs = split_full_circles(restart_loop(&lp.reversed(), 0, 0.0));
            let Some(p) = segs.first().map(|s| s.start()) else { continue };
            path.retract_and_enter(p, z, retract, clearance);
            path.segs_at(&segs, z);
        }
    }
    Ok(path.finish(clearance))
}
