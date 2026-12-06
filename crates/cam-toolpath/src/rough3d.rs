//! 3D adaptive roughing (George, 2026-12-05: "3D adaptive roughing first"): the part is sliced at
//! levels a stepdown apart, and each level is cleared with the 2D adaptive clearing
//! ([`crate::adaptive::clear_level`]) inside the region where the whole tool, holder included,
//! may stand at that height ([`waterline::level`]), held off the part by its stock to leave.
//!
//! Every level's area is proved on the exact faces with the tool grown by a margin, so each move
//! the clearing makes in it stands at least that margin off the part; a level's area lies inside
//! the one above it, so its entry from the level above is clear too. Links rise above the whole
//! part. Every level's moves, with the link into it, are proved again ([`verify`]) before they are
//! kept: an avoided face is a hard rule (George, 2026-12-06). A level that can't be cleared, or
//! whose moves fail that proof, is left out and named as a finding; the rest is still made.

use solidcraft_cam_model::{Finding, FindingKind, Move};
use solidcraft_cam_surface::{Part3d, Stack, SurfaceError, verify::verify, waterline};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;

use crate::adaptive::{Area, Entry, FrontStyle, clear_level};
use crate::outline::regions_of;
use crate::remaining::{Remaining, section_of, to_clear};
use crate::{Cutter, Feeds, Region2, Seg2, Stop, ToolpathError};

/// How far a level's outline stands in from the exact one, in cells: it is traced along the cells
/// and straightened inside them ([`waterline::level`]), so it steps in and out by up to a cell's
/// diagonal. The fit may leave out that much more.
const STEPS: f64 = 1.5;

/// Most levels one operation may make.
pub const MAX_LEVELS: usize = 2000;

/// Most material a rest level may leave on a floor an earlier operation cut, mm (Verify Vera,
/// 2026-12-06: at most this or a quarter of the stepdown, so the finisher's load stays small).
pub const MAX_FLOOR_SKIN: f64 = 0.25;

/// What a 3D adaptive roughing asks for, in the toolpath frame (mm, radians).
#[derive(Clone, Debug, PartialEq)]
pub struct Rough3d {
    /// The stock's top: the first level's entry comes down from here.
    pub top: f64,
    /// The lowest level.
    pub bottom: f64,
    pub stepdown: f64,
    /// Radial width of cut (at most the tool's radius).
    pub ae: f64,
    /// How far a level's area may stand inside the exact one (never outside it).
    pub tolerance: f64,
    pub ramp_angle: Option<f64>,
    pub helix_diameter: Option<f64>,
    /// Asked link heights: links rise to these or above the whole part, whichever is higher.
    pub retract_height: f64,
    pub clearance_height: f64,
    pub style: FrontStyle,
}

/// The moves and what the strategy has to say about them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roughed {
    pub moves: Vec<Move>,
    pub findings: Vec<Finding>,
}

/// Why no toolpath was made.
#[derive(Debug, thiserror::Error)]
pub enum Rough3dError {
    #[error(transparent)]
    Surface(#[from] SurfaceError),
    #[error(transparent)]
    Toolpath(#[from] ToolpathError),
}

/// The level heights from the top down: a stepdown apart, the last at `bottom`.
pub fn levels(top: f64, bottom: f64, stepdown: f64) -> Result<Vec<f64>, Rough3dError> {
    for (name, v) in [("top", top), ("bottom", bottom), ("stepdown", stepdown)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    if !(stepdown > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepdown", value: stepdown }.into());
    }
    if !(bottom < top) {
        return Err(ToolpathError::Parameter { name: "bottom (below the top)", value: bottom }.into());
    }
    let n = ((top - bottom) / stepdown).ceil();
    if !(n <= MAX_LEVELS as f64) {
        return Err(ToolpathError::TooManyPasses.into());
    }
    let n = (n as usize).max(1);
    // Within a micron of the bottom, the last level is the bottom itself.
    Ok((1..=n).map(|k| if k == n { bottom } else { top - stepdown * k as f64 }).filter(|z| *z >= bottom).collect())
}

/// The XY box of the regions (arcs by their whole circle).
fn extent(regions: &[Region2]) -> Option<([f64; 2], [f64; 2])> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut add = |x: f64, y: f64, r: f64| {
        lo = [lo[0].min(x - r), lo[1].min(y - r)];
        hi = [hi[0].max(x + r), hi[1].max(y + r)];
    };
    for reg in regions {
        for lp in reg.loops() {
            for s in &lp.segs {
                match s {
                    Seg2::Line { a, b } => {
                        add(a.x, a.y, 0.0);
                        add(b.x, b.y, 0.0);
                    }
                    Seg2::Arc { center, radius, .. } => add(center.x, center.y, *radius),
                    _ => return None,
                }
            }
        }
    }
    (lo[0] <= hi[0] && lo[1] <= hi[1] && lo.iter().chain(&hi).all(|v| v.is_finite())).then_some((lo, hi))
}

/// 3D adaptive roughing of `part` with `stack` (the tool and its stock to leave, groups included)
/// inside `boundary` (regions the tool's centre may be in, in the toolpath frame's XY).
///
/// `remaining`: the material the operations before left (rest roughing), or `None` to clear
/// everything inside the stock. With it, each level clears only where the cutter could touch
/// that material ([`crate::remaining::to_clear`]) and measures engagement against it; levels
/// above its top are skipped. It never turns a feed into a rapid or keeps the tool down.
///
/// `surface_stop` ends it at the next level or search once its flag is set, and is told the
/// fraction of the levels done.
#[allow(clippy::too_many_arguments)]
pub fn rough<K: Regions>(
    kernel: &K,
    part: &Part3d,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    surface_stop: solidcraft_cam_surface::Stop<'_>,
) -> Result<Roughed, Rough3dError> {
    if !(s.tolerance.is_finite() && s.tolerance > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: s.tolerance }.into());
    }
    for (name, v) in [("retract height", s.retract_height), ("clearance height", s.clearance_height)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    let zs = levels(s.top, s.bottom, s.stepdown)?;
    let Some((lo, hi)) = extent(boundary) else {
        return Err(ToolpathError::NoGeometry.into());
    };
    let stop = match surface_stop.flag() {
        Some(f) => Stop::on(f),
        None => Stop::NEVER,
    };
    // Every move in a level's area stands at least `margin` off the part, so the last check, which
    // resolves to a quarter of the tolerance, can prove it.
    let margin = 0.5 * s.tolerance;
    // The level's outline is fitted with lines and arcs that may take in up to `slack` past it,
    // so it is worked out for the tool widened by that as well: any point within `slack` of a
    // proved one is still `margin` off the part. The kernel's fronts refuse some outlines; a
    // coarser fit, on an outline worked out for a tool widened by more, is then tried.
    let slacks = [s.tolerance, 2.0 * s.tolerance];
    // Cells no finer than the kernel takes, and fine enough that the area stands within about the
    // tolerance of the exact one.
    let cell = s.tolerance.max(waterline::MIN_SEGMENT);
    // Links above the whole part, with room for the tool grown by its stock below the tip.
    let above = part.bounds().map_or(f64::NEG_INFINITY, |b| b.max[2] + stack.below_tip() + s.tolerance);
    let retract = s.retract_height.max(above).max(s.top + s.tolerance);
    let clearance = s.clearance_height.max(retract);

    let mut out = Roughed::default();
    let mut from = s.top;
    // The last level done (cleared, or with nothing to cut): a level reads the material left from
    // its height up to there, so a ledge left between two levels is cleared, and measured, at the
    // lower one, and so is what a level that could not be cleared left.
    let mut done_at: Option<f64> = None;
    let count = zs.len().max(1);
    for (k, z) in zs.into_iter().enumerate() {
        stop.check()?;
        surface_stop.report(k as f64 / count as f64);
        let band_top = done_at;
        // Rest roughing: only where the cutter could touch the material left in this level's band.
        let (rest, material) = match remaining {
            None => (None, None),
            Some(r) => {
                let Some(top) = r.top() else { continue };
                if z > top + s.tolerance {
                    done_at = Some(z);
                    continue;
                }
                let high = band_top.unwrap_or(s.top.max(top)).max(z);
                // A floor cut at this height before shows as a skin up to `floor_skin` above it,
                // so the band is read from there. The skin only decides which band is read: the
                // area, the engagement, every rapid and every stay-down still come from that
                // section alone, so it can only make the level cut less. Capped, so it never
                // leaves more than MAX_FLOOR_SKIN or a quarter of the stepdown as a floor layer
                // (a coarser stock grid then clears its skin again in the air, which is safe).
                let skin = r.floor_skin();
                if !(skin.is_finite() && skin >= 0.0) {
                    return Err(ToolpathError::Parameter { name: "stock floor skin", value: skin }.into());
                }
                let skin = skin.min(MAX_FLOOR_SKIN).min(0.25 * s.stepdown);
                let section = section_of(r, (z + skin).min(high), high, s.tolerance)?;
                let rest = to_clear(kernel, boundary, &section, cutter.radius)?;
                if rest.is_empty() {
                    done_at = Some(z);
                    continue;
                }
                (Some(rest), Some(section))
            }
        };
        let bounds = rest.as_deref().unwrap_or(boundary);
        let (at_lo, at_hi) = extent(bounds).unwrap_or((lo, hi));
        let entry = Entry {
            from,
            ramp_angle: s.ramp_angle,
            helix_diameter: s.helix_diameter,
            retract_height: retract,
            clearance_height: clearance,
            radial_stock: 0.0,
        };
        let mut left_at = None;
        let mut unsafe_at = None;
        let mut cleared = false;
        for (k, &slack) in slacks.iter().enumerate() {
            let grown = stack.widened(margin + slack);
            let level = waterline::level(part, &grown, z - margin - slack, at_lo, at_hi, cell, s.tolerance, surface_stop)?;
            if k == 0
                && let Some(&p) = level.unsettled.first()
            {
                out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
            }
            let Some(first) = level.loops.iter().find(|lp| !lp.is_empty()).map(|lp| lp[0]) else {
                // No room for the tool at this height: nothing to cut here.
                cleared = true;
                break;
            };
            left_at = Some(first);
            let here = regions_of(&level.loops, slack, STEPS * cell);
            let Ok(area) = kernel.region_boolean(&here, bounds, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE) else { continue };
            if area.is_empty() {
                cleared = true;
                break;
            }
            match clear_level(kernel, Area::ToolCentre(&area), material.as_deref(), cutter, z, s.ae, feeds, &entry, s.style, stop) {
                Ok((moves, findings)) => {
                    // Every move of the level is proved before it is kept (George: avoided faces
                    // are never touched). A level that fails is tried again with the coarser
                    // outline, then left and named, so the rest of the toolpath is still made.
                    let start = out.moves.last().map(|m| m.to);
                    match verify(part, stack, None, &moves, start, s.tolerance, surface_stop) {
                        Ok(()) => {}
                        Err(SurfaceError::Unsafe { x, y, z: uz, .. }) => {
                            unsafe_at = Some([x, y, uz]);
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    }
                    out.moves.extend(moves);
                    out.findings.extend(findings);
                    from = z;
                    cleared = true;
                    break;
                }
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(e @ ToolpathError::Parameter { .. }) => return Err(e.into()),
                // A kernel refusal or a piece too small: try a coarser outline.
                Err(_) => {}
            }
        }
        // A level no outline could clear is left and named; the levels below still come down
        // from the last one cleared.
        if cleared {
            done_at = Some(z);
        } else if let Some(p) = unsafe_at {
            out.findings.push(Finding { at: p, kind: FindingKind::Unreached });
        } else if let Some(p) = left_at {
            out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
        }
    }
    surface_stop.report(1.0);
    Ok(out)
}
