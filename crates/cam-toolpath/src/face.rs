//! Facing: zig-zag rows across a rectangle at each depth, each row running past the stock by
//! the tool radius plus a clearance so the cutter leaves the material fully at both ends.
//! Zig-zag means every other row is conventional rather than climb milling, the usual trade for
//! facing (no return rapids).

use cad_values::Region2;
use solidcraft_cam_model::{Move, Passes, Stock};
use solidcraft_math::Aabb2;
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::{Cutter, Feeds, MAX_LEVELS, ToolpathError, check_passes, depth_levels};

/// How far past the tool's edge each row runs beyond the area (mm).
pub const RUN_OUT: f64 = 2.0;

/// An axis-aligned rectangle in the frame's XY plane: `(min, max)`.
pub type Rect = ([f64; 2], [f64; 2]);

/// The stock's outline seen from +Z. A dovetail tenon is the bottom of the box, narrowed inside
/// it (its foot fits across the box, `check_stock`), so the box's outline is the stock's.
pub fn stock_outline(stock: &Stock) -> Result<Rect, ToolpathError> {
    match stock {
        Stock::Box { min, max, .. } => Ok(([min[0], min[1]], [max[0], max[1]])),
        Stock::Cylinder { center, radius, .. } => Ok(([center[0] - radius, center[1] - radius], [center[0] + radius, center[1] + radius])),
        Stock::Body { .. } | Stock::FromSetup { .. } => Err(ToolpathError::Unsupported("facing stock given as a body; give the face area")),
    }
}

/// The Z of the stock's top.
pub fn stock_top(stock: &Stock) -> Result<f64, ToolpathError> {
    let top = match stock {
        Stock::Box { min, max, .. } => min[2].max(max[2]),
        Stock::Cylinder { z_min, z_max, .. } => z_min.max(*z_max),
        Stock::Body { .. } | Stock::FromSetup { .. } => return Err(ToolpathError::Unsupported("heights from stock given as a body")),
    };
    if !top.is_finite() {
        return Err(ToolpathError::Parameter { name: "stock top", value: top });
    }
    Ok(top)
}

/// The bounding rectangle of `regions`.
pub fn regions_bounds(regions: &[Region2]) -> Result<Rect, ToolpathError> {
    crate::geom2::check_regions(regions)?;
    let mut b = Aabb2::EMPTY;
    for r in regions {
        for s in &r.outer.segs {
            let sb = s.bounds();
            b.add(sb.min);
            b.add(sb.max);
        }
    }
    if b.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    Ok(([b.min.x, b.min.y], [b.max.x, b.max.y]))
}

/// Facing moves over `area`: rows along X spaced by the stepover, the first one taking a full
/// stepover of the area's low-Y edge and the last one's cutter reaching its high-Y edge.
pub fn face(area: Rect, cutter: Cutter, passes: &Passes, feeds: &Feeds) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    let ([x0, y0], [x1, y1]) = area;
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) || x1 < x0 || y1 < y0 {
        return Err(ToolpathError::NoGeometry);
    }
    let r = cutter.radius;
    let s = passes.stepover;
    if !(s.is_finite() && s > 0.0 && s <= 2.0 * r) {
        return Err(ToolpathError::Parameter { name: "stepover", value: s });
    }
    // Row centres: the first row's cutter reaches `s` into the area, the last one's covers y1.
    let first = y0 - r + s;
    let rows = ((y1 - r - first) / s - 1e-9).ceil().max(0.0);
    if rows + 1.0 > MAX_LEVELS as f64 {
        return Err(ToolpathError::TooManyPasses);
    }
    let rows = rows as usize + 1;
    let (xa, xb) = (x0 - r - RUN_OUT, x1 + r + RUN_OUT);
    let levels = depth_levels(passes)?;
    let mut path = Path::new(*feeds);
    for (i, &z) in levels.iter().enumerate() {
        path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
        path.retract_and_enter(cad_values::Vec2::new(xa, first), z, passes.retract_height, passes.clearance_height);
        for k in 0..rows {
            let y = first + s * k as f64;
            let (from, to) = if k % 2 == 0 { (xa, xb) } else { (xb, xa) };
            path.line([from, y, z], feeds.cutting);
            path.line([to, y, z], feeds.cutting);
        }
    }
    Ok(path.finish(passes.clearance_height))
}
