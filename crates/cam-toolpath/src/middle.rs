//! What an inside contour's passes leave standing in the middle of its floor.
//!
//! The passes start as far in as the typed number and stepover put the first one, so the tool can go
//! round a spot narrower than itself and never touch it. A wider middle is left on purpose as often
//! as not (a window cut out in one piece), and nothing is said of it.

use cad_values::{Loop2, Region2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::offset::offset_regions_until;
use crate::remaining::{Remaining, combine, section_of};
use crate::{Cutter, Stop, ToolpathError, face};

/// Said where the passes go round a spot narrower than the tool.
pub const MIDDLE_LEFT_NOTE: &str =
    "A spot {} wide is left standing in the middle: no pass goes over it. Add a roughing pass, or make the stepover smaller";

/// Heights over the floor (mm) under which the stock standing there is the floor itself.
const OVER_FLOOR: f64 = 1e-3;
/// How closely the stock is read (mm).
const READ: f64 = 0.05;

/// The widest spot inside `innermost`, the tool centre's loops on the pass nearest the middle, that
/// the tool goes round at depth `z` and never over, narrower than the tool. `stock`: what stood
/// before and its top, where it is known; a spot with nothing on it is not one.
pub(crate) fn left_standing<K: Regions>(
    kernel: &K,
    innermost: &[Loop2],
    cutter: Cutter,
    z: f64,
    stock: Option<&dyn Remaining>,
    stop: Stop,
) -> Result<Option<Finding>, ToolpathError> {
    // A loop the other way round goes about metal that stays.
    if innermost.is_empty() || innermost.iter().any(|lp| lp.signed_area() <= 0.0) {
        return Ok(None);
    }
    let flat = cutter.radius - cutter.corner.clamp(0.0, cutter.radius);
    let mut spots = Vec::new();
    for lp in innermost {
        let round = [Region2 { outer: lp.clone(), holes: Vec::new() }];
        spots.extend(offset_regions_until(kernel, &round, -flat, stop)?);
    }
    let mut widest: Option<(Vec2, f64)> = None;
    for spot in spots {
        let (a, b) = face::regions_bounds(std::slice::from_ref(&spot))?;
        let (at, width) = (Vec2::new(0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])), (b[0] - a[0]).min(b[1] - a[1]));
        if width <= READ || width >= 2.0 * cutter.radius || widest.is_some_and(|(_, w)| w >= width) {
            continue;
        }
        if let Some(stock) = stock {
            let low = z + stock.floor_skin().max(0.0) + OVER_FLOOR;
            let Some(top) = stock.top().filter(|t| *t > low) else { continue };
            if combine(kernel, &section_of(stock, low, top, READ)?, std::slice::from_ref(&spot), BoolOp::Intersect)?.is_empty() {
                continue;
            }
        }
        widest = Some((at, width));
    }
    Ok(widest.map(|(p, width)| Finding { at: [p.x, p.y, z], kind: FindingKind::note(MIDDLE_LEFT_NOTE, &[width]) }))
}
