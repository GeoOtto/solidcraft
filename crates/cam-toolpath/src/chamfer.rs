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
//! and a tip flat of radius `f` moves the tool out by `f` at the same depth ([`chamfer_geometry`]),
//!
//! so the tool centre runs on the region grown by `d` (exact, through [`crate::offset`]). Every
//! loop of the region is chamfered: the outer one from outside, each hole from inside it. The
//! edge picks of `Strategy::Chamfer2d` are not honoured yet: give the region whose loops are all
//! to be chamfered.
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
//! by the tip; check the depth against the part until it does. Each loop is entered with a plunge
//! beside its edge (a lead-in arc is a later addition).

use cad_values::Region2;
use solidcraft_cam_model::{Finding, FindingKind, Move, Tool};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::geom2::{check_regions, restart_loop, split_full_circles};
use crate::offset::offset_regions_until;
use crate::{Feeds, Stop, ToolpathError};

/// How much farther than the centre offset (mm) an edge may be from the tool's path before it
/// counts as unreached: rounding, not geometry.
const REACH_SLACK: f64 = 1e-6;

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
/// `half_angle`, cutting radius `radius` and tip flat of radius `tip_radius` (0: a sharp point).
///
/// The cone leaves the flat at radius `f = tip_radius`, so it is at radius `f + z tan a` at
/// height `z` above the tip. The wall leg ends `tip_offset` above the tip, where the cone meets
/// the wall: `d = f + tip_offset tan a`. The top face is `h` above the tip, where the cone is at
/// `f + h tan a = d + width`: `h = width / tan a + tip_offset`, the same depth as for a sharp
/// point, the tool only further out by the flat.
pub fn chamfer_geometry(width: f64, tip_offset: f64, half_angle: f64, radius: f64, tip_radius: f64) -> Result<(f64, f64), ToolpathError> {
    if !(width.is_finite() && width > 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer width", value: width });
    }
    if !(tip_offset.is_finite() && tip_offset >= 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer tip offset", value: tip_offset });
    }
    let t = cone(half_angle, radius, tip_radius)?;
    let depth = width / t + tip_offset;
    let offset = tip_radius + tip_offset * t;
    // The cone must still be cutting where it meets the top face.
    if tip_radius + depth * t > radius + 1e-9 {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    Ok((depth, offset))
}

/// The tip depth below the top for a chamfer `width` wide cut with the tool's axis on the edge
/// (a trace), for a tool of half angle `half_angle`, cutting radius `radius` and tip flat of
/// radius `tip_radius`. The cone meets the top face at `tip_radius + h tan a = width`, so `h =
/// (width - tip_radius) / tan a`; the flat leaves a land `tip_radius` wide at that depth beside
/// the edge. A chamfer not wider than the flat cannot be cut that way: refused by name.
pub fn edge_chamfer_depth(width: f64, half_angle: f64, radius: f64, tip_radius: f64) -> Result<f64, ToolpathError> {
    if !(width.is_finite() && width > 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer width", value: width });
    }
    let t = cone(half_angle, radius, tip_radius)?;
    if width <= tip_radius {
        return Err(ToolpathError::Parameter { name: "chamfer width (not wider than half the tool's tip flat)", value: width });
    }
    if width > radius + 1e-9 {
        return Err(ToolpathError::ToolDoesNotFit);
    }
    Ok((width - tip_radius) / t)
}

/// `tan a` for a cone of half angle `half_angle` and the given radii, refusing values that are
/// no cone.
fn cone(half_angle: f64, radius: f64, tip_radius: f64) -> Result<f64, ToolpathError> {
    if !(half_angle.is_finite() && half_angle > 1e-3 && half_angle < std::f64::consts::FRAC_PI_2 - 1e-3) {
        return Err(ToolpathError::Parameter { name: "tool tip angle", value: 2.0 * half_angle });
    }
    if !(tip_radius.is_finite() && tip_radius >= 0.0 && tip_radius < radius) {
        return Err(ToolpathError::Parameter { name: "tool tip diameter", value: 2.0 * tip_radius });
    }
    Ok(half_angle.tan())
}

/// The radius of `tool`'s tip flat (0 when it has none or none is given).
pub fn tip_radius(tool: &Tool) -> f64 {
    tool.tip_diameter.unwrap_or(0.0) / 2.0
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
    let (depth, offset) = chamfer_geometry(width, tip_offset, tip / 2.0, tool.diameter / 2.0, tip_radius(tool))?;
    let centre = offset_regions_until(kernel, regions, offset, stop)?;
    let mut findings = Vec::new();
    let mut first_unreached = None;
    if offset > 0.0 {
        // Every edge must have the tool centre within `d` of it: an edge point the region grown
        // by `d` and shrunk by a little more than `d` still holds is farther than that from the
        // tool's path (a hole or notch the growing closed). Each edge is judged at its middle;
        // corners, which a round path never reaches exactly, are not.
        let unreached = offset_regions_until(kernel, &centre, -(offset + REACH_SLACK), stop)?;
        for region in regions {
            for lp in region.loops() {
                'segs: for seg in &lp.segs {
                    let at = seg.mid();
                    for u in &unreached {
                        if kernel.region_place(u, at).map_err(ToolpathError::kernel)? == RegionPlace::Inside {
                            findings.push(Finding { at: [at.x, at.y, top], kind: FindingKind::TooNarrow { needs: 2.0 * offset } });
                            first_unreached.get_or_insert(ToolpathError::TooNarrow { x: at.x, y: at.y, needs: 2.0 * offset });
                            break 'segs;
                        }
                    }
                }
            }
        }
    }
    if centre.is_empty() {
        return Err(first_unreached.unwrap_or(ToolpathError::ToolDoesNotFit));
    }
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
    Ok((path.finish(clearance), findings))
}
