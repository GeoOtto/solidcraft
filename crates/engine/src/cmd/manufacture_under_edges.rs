//! What a 2D contour along picked edges cuts into where its Bottom goes under a shelf, a floor or a
//! slope of the same part beside them. Only the faces near the picks that look up between the Bottom
//! and the lowest pick are read: reading a big part at each of its heights there took minutes.

use solidcraft_cam_surface::Stop;
use solidcraft_cam_toolpath::fixtures::{OwnSection, PART_TOUCH, corner_heights};
use solidcraft_cam_toolpath::lowest_cut;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Side, Strategy, Tool};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel_api::Seg2;
use solidcraft_math::prelude::*;

use super::manufacture_looks::{Looks, looks_of};
use super::manufacture_toolpath::{Frame, STOPPED, THIN_SLAB, arr, box_in, dot, face_outlines, section_clear, section_clearance, stopped};
use super::manufacture_true_shape as true_shape;

/// The most heights a part is cut across at for its slopes and rounds, the lowest first: that is where
/// they reach out farthest.
const MOST_READS: usize = 12;

/// The upward faces of the bodies `picked` that a contour along `sides`, its picked edges seen from
/// above, may come over with its Bottom under them. `heights` are those edges'. None for a cut on the
/// line, or where the Bottom is not under the picks. A slope that can't be read is left to Simulate:
/// everyday contours on a loose part would all carry a red line for it.
#[allow(clippy::too_many_arguments)]
pub(super) fn under_edges(
    st: &ModelState,
    frame: &Frame,
    tool: &Tool,
    strategy: &Strategy,
    picked: &[String],
    heights: &[f64],
    sides: &[Seg2],
    stop: Stop<'_>,
) -> Result<Vec<OwnSection>, String> {
    let Strategy::Contour2d { passes, side, stepovers, finish_passes, finish_stepover, .. } = strategy else { return Ok(Vec::new()) };
    let (bottom, pick) = (lowest_cut(passes), heights.iter().copied().fold(f64::INFINITY, f64::min));
    if *side == Side::On || !pick.is_finite() || bottom >= pick - PART_TOUCH {
        return Ok(Vec::new());
    }
    let leads = passes.leads.as_ref().map_or(tool.diameter, |l| l.radius + l.straight);
    let rough = f64::from(stepovers.saturating_sub(1)) * passes.stepover.max(0.0);
    let reach = tool.diameter + passes.radial_stock_to_leave.max(0.0) + f64::from(*finish_passes) * finish_stepover.max(0.0) + rough + leads;
    let near: Vec<_> = sides.iter().map(|s| s.bounds()).collect();
    let beside = |min: [f64; 3], max: [f64; 3]| {
        near.iter().any(|b| b.min.x <= max[0] + reach && b.max.x >= min[0] - reach && b.min.y <= max[1] + reach && b.max.y >= min[1] - reach)
    };
    let mut out = Vec::new();
    let mut seen: Vec<&String> = Vec::new();
    for name in picked {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        let Some(b) = st.body(name).filter(|b| !b.body.is_mesh()) else { continue };
        let Some(boxes) = b.body.face_boxes() else { continue };
        let clear = section_clearance(b);
        let mut across: Vec<f64> = Vec::new();
        for (face, bx) in boxes.iter().enumerate() {
            if stopped(stop) {
                return Err(STOPPED.to_string());
            }
            let (min, max) = box_in(frame, bx);
            if max[2] <= bottom + PART_TOUCH || min[2] >= pick - THIN_SLAB || !beside(min, max) {
                continue;
            }
            let surface = true_shape::face_surface(&b.body, face);
            if let Some(FaceSurface::Plane { normal, point }) = &surface {
                let up = dot(arr(normal.vec()), frame.z);
                if up > 1.0 - 1e-9 {
                    let z = frame.height(*point);
                    if z > bottom + PART_TOUCH && z < pick - PART_TOUCH {
                        let regions = face_outlines(frame, b, face, z).unwrap_or_default();
                        out.extend((!regions.is_empty()).then(|| OwnSection { name: b.name.clone(), regions, bottom: z, top: z, over: None }));
                    }
                    continue;
                }
                // Looking down, or a wall that leans out less over its height than counts as a cut.
                if up * (max[2] - min[2]) < PART_TOUCH {
                    continue;
                }
            }
            if matches!(surface, Some(FaceSurface::Cylinder { axis, .. }) if dot(arr(axis.vec()), frame.z).abs() > 1.0 - 1e-9) {
                continue;
            }
            let looks = looks_of(&b.body, face, surface.as_ref(), frame, min, max);
            if matches!(looks, Looks::Down | Looks::Upright) {
                continue;
            }
            let (low, high) = (min[2].max(bottom), max[2].min(pick));
            let height = high - low;
            if height < THIN_SLAB {
                continue;
            }
            let inset = (height * 0.25).min(1e-3_f64.max(clear));
            across.push(low + inset);
            // Up the cutter's own corner, which a fillet of the same size doesn't meet.
            across.extend(corner_heights(tool.round_end()).into_iter().map(|h| bottom + h).filter(|z| *z > low + inset && *z < high - inset));
            // One that turns over reaches out farthest somewhere up it.
            if looks == Looks::Either {
                across.extend([0.25, 0.5, 0.75].map(|part| low + part * height));
            }
        }
        across.sort_by(f64::total_cmp);
        across.dedup_by(|z, below| *z - *below < THIN_SLAB.max(clear));
        for z in across.into_iter().take(MOST_READS) {
            if stopped(stop) {
                return Err(STOPPED.to_string());
            }
            let regions = section_clear(frame, b, &[z]).unwrap_or_default();
            out.extend((!regions.is_empty()).then(|| OwnSection { name: b.name.clone(), regions, bottom: z, top: z, over: None }));
        }
    }
    Ok(out)
}
