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
//! by the tip; check the depth against the part until it does. Each loop is entered with a plunge
//! beside its edge, or on the operation's arc on and arc off when it has them.

use cad_values::Region2;
use solidcraft_cam_model::{Finding, FindingKind, Leads, Move, Tool};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::contour::{CentreLoops, start_and_lead};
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
    chamfer_around(kernel, regions, openings, tool, width, tip_offset, heights, None, None, feeds, stop)
}

/// [`chamfer_with_openings`] among fixtures (cam-plan "Plan - Fixture keep-out", path
/// following): with `keep` (whose bands reach up to `heights.retract`, raised over the fixtures
/// by the caller), each loop is cut where it leaves `K` at the chamfer's depth, entered straight
/// down, and each stretch left out is named by one [`FindingKind::FixtureBlocked`] with its
/// length.
///
/// With `leads` (George, 2026-12-07: arc on and arc off), each loop starts where a lead fits off
/// the part (a corner first, as a contour does) and is entered and left on it; a loop with no
/// room for one, or whose lead would reach a fixture, goes straight down beside its edge.
#[allow(clippy::too_many_arguments)]
pub fn chamfer_around<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    openings: &[Region2],
    tool: &Tool,
    width: f64,
    tip_offset: f64,
    heights: ChamferHeights,
    keep: Option<&crate::fixtures::KeepOut>,
    leads: Option<Leads>,
    feeds: &Feeds,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    check_regions(regions)?;
    if let Some(l) = &leads
        && !(l.radius.is_finite() && l.radius >= 0.0 && l.straight.is_finite() && l.straight >= 0.0)
    {
        return Err(ToolpathError::Parameter { name: "lead arc radius or straight run", value: l.radius });
    }
    if let Some(l) = &leads
        && !(l.sweep.is_finite() && l.sweep > 0.0 && l.sweep <= std::f64::consts::PI)
    {
        return Err(ToolpathError::Parameter { name: "lead arc sweep", value: l.sweep });
    }
    let leads = leads.filter(crate::contour::wants_lead);
    check_regions(openings)?;
    if regions.is_empty() && openings.is_empty() {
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
    let mut findings = Vec::new();
    let mut first_unreached = None;
    if offset > REACH_SLACK {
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
    // Each opening: the tool centre on the opening shrunk by `d`. An edge is reached when its
    // middle lies within `d` of that path (inside the shrunk opening grown by a little more).
    let mut inside: Vec<Region2> = Vec::new();
    for opening in openings {
        stop.check()?;
        // No tip offset: the tool centre runs on the opening's edge itself, which it reaches by
        // construction. Growing by the slack alone would hand the kernel bands far too thin to
        // read (the Generate thread's 6 mm hole with tip offset 0).
        if offset <= REACH_SLACK {
            inside.push(opening.clone());
            continue;
        }
        let shrunk = offset_regions_until(kernel, std::slice::from_ref(opening), -offset, stop)?;
        let reach = if shrunk.is_empty() { Vec::new() } else { offset_regions_until(kernel, &shrunk, offset + REACH_SLACK, stop)? };
        for seg in &opening.outer.segs {
            let at = seg.mid();
            let mut reached = false;
            for r in &reach {
                if kernel.region_place(r, at).map_err(ToolpathError::kernel)? != RegionPlace::Outside {
                    reached = true;
                    break;
                }
            }
            if !reached {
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
    let z = top - depth;
    let fence = match keep {
        Some(k) => k.at(kernel, z)?,
        None => Vec::new(),
    };
    let mut blocked = Vec::new();
    let mut path = Path::new(*feeds);
    path.section("chamfer", true);
    // Climb: round the grown regions the part is on the tool's right, so every loop runs reversed
    // (the outer one clockwise, each hole counter-clockwise); inside an opening the part is
    // outside the loop, so it runs as it is.
    // With leads, each family's loops know the side the tool centre must stay on for its lead:
    // off the grown regions, inside the shrunk openings.
    let families = [
        CentreLoops {
            loops: centre.iter().flat_map(|r| r.loops().map(|lp| lp.reversed())).collect(),
            keep: Some((centre.clone(), RegionPlace::Outside)),
            entry: None,
        },
        CentreLoops {
            loops: inside.iter().flat_map(|r| r.loops().cloned()).collect(),
            keep: Some((inside.clone(), RegionPlace::Inside)),
            entry: None,
        },
    ];
    let tool_radius = tool.diameter / 2.0;
    for (family, lp) in families.iter().flat_map(|f| f.loops.iter().map(move |lp| (f, lp))) {
        stop.check()?;
        let (segs, lead) = match leads {
            Some(l) => start_and_lead(kernel, lp, family, l, tool_radius)?,
            None => (split_full_circles(restart_loop(lp, 0, 0.0)), None),
        };
        let lead = match lead {
            Some(pair) if fence.is_empty() => Some(pair),
            Some(pair)
                if crate::clip::runs(kernel, &segs, true, &fence)?.iter().all(|r| r.dropped.is_none())
                    && crate::clip::clear_of(kernel, &pair.all(), &fence)? =>
            {
                Some(pair)
            }
            _ => None,
        };
        if let Some(pair) = lead {
            path.retract_and_enter(pair.start(), z, retract, clearance);
            path.segs_at(&pair.ins, z);
            path.segs_at(&segs, z);
            path.segs_at(&pair.outs, z);
            continue;
        }
        if !fence.is_empty() {
            crate::clip::cut_loop_outside(kernel, &mut path, &segs, z, retract, clearance, &fence, &mut blocked)?;
            continue;
        }
        let Some(p) = segs.first().map(|s| s.start()) else { continue };
        path.retract_and_enter(p, z, retract, clearance);
        path.segs_at(&segs, z);
    }
    for (fixture, length, p) in blocked {
        findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::FixtureBlocked { fixture, length } });
    }
    Ok((path.finish(clearance), findings))
}
