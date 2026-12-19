//! The scallop (cusp) height between finishing passes, and the pass spacing for a scallop height,
//! so a form can show one beside the other (George, 2026-12-09: every 3D finishing stepover shows
//! its cusp height).
//!
//! Two neighbouring placements of a round end of radius `rho`, `s` apart along a flat surface,
//! leave a ridge `h` high where `(s/2)² = rho² - (rho - h)²`: `h = rho - sqrt(rho² - (s/2)²)` and
//! `s = 2 sqrt(2 rho h - h²)`. Spacing wider than the end (`s >= 2 rho`) leaves a ridge of the
//! whole radius; a cusp asked at least `rho` takes the end's width. The same formulas as the 3D
//! strategies' own (`cam-surface` cusp), which this crate cannot reach.

use solidcraft_cam_model::{Tool, ToolKind};

/// The radius of `tool`'s round end, grown by `stock` (the radial stock to leave): the ball's
/// radius for a ball end mill, the corner's for a bull nose. `None` for a flat end mill, a square
/// corner, or an end the stock shrinks to nothing.
pub fn round_end(tool: &Tool, stock: f64) -> Option<f64> {
    let corner = match tool.kind {
        ToolKind::BallEndMill => tool.diameter / 2.0,
        ToolKind::BullNoseEndMill | ToolKind::FlatEndMill => tool.corner_radius,
        _ => return None,
    };
    let rho = corner + if stock.is_finite() { stock } else { 0.0 };
    (corner.is_finite() && corner > 0.0 && rho.is_finite() && rho > 0.0).then_some(rho)
}

/// The ridge left between passes `spacing` apart (mm) under a round end of radius `rho`; `None`
/// for values that are not usable.
pub fn height(rho: f64, spacing: f64) -> Option<f64> {
    if !(rho.is_finite() && rho > 0.0 && spacing.is_finite() && spacing > 0.0) {
        return None;
    }
    let half = spacing / 2.0;
    let h = if half >= rho { rho } else { rho - (rho * rho - half * half).max(0.0).sqrt() };
    h.is_finite().then_some(h)
}

/// The spacing that leaves a ridge `cusp` high under a round end of radius `rho` (mm); `None`
/// for values that are not usable. A cusp of at least `rho` gives the end's width, `2 rho`.
pub fn spacing(rho: f64, cusp: f64) -> Option<f64> {
    if !(rho.is_finite() && rho > 0.0 && cusp.is_finite() && cusp > 0.0) {
        return None;
    }
    let h = cusp.min(rho);
    let s = 2.0 * (2.0 * rho * h - h * h).max(0.0).sqrt();
    (s.is_finite() && s > 0.0).then_some(s)
}

#[cfg(test)]
#[path = "cusp_tests.rs"]
mod tests;
