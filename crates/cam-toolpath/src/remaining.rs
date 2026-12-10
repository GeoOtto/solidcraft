//! The material an operation finds left by the operations before it (rest machining).
//!
//! A strategy that cuts only where material is left reads it through [`Remaining`]; the engine
//! adapts the simulation's in-process stock to it, so this crate does not depend on the
//! simulation. Agreed with the 2.5D, 3D and simulation threads (2026-12-06).
//!
//! The rule (Verify Vera, 2026-12-05): what [`Remaining`] gives is a SUPERSET of the true
//! material, read from the simulation's conservative stock model (`StockModel::Conservative`:
//! each tool shrunk before it removes anything) and never from its centre model. A strategy may
//! use it only to narrow the area it clears ([`to_clear`]) and to measure engagement (and so slow
//! the feed). Nothing may turn a feed move into a rapid, or stay down instead of lifting, because
//! of it: a superset says where material may be, never where it surely is not along a link.

use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;

use crate::{Region2, ToolpathError};

/// The material left before an operation, in the operation's frame (the setup's WCS, or the work
/// plane for 3+2).
pub trait Remaining: Sync {
    /// The material in the band of heights `low..=high`, seen along the frame's Z: regions in
    /// the frame's XY plane holding every point of the true material at any height in the band,
    /// widened by `tol` (a superset; it may hold air too). Outside it, the whole band is air.
    /// An empty list: no material in the band. A strategy that cuts at one level reads the band
    /// from that level up to the level above it (or to [`Remaining::top`] for the first), so
    /// material left between two levels is cleared, and measured, at the lower one (Verify Vera,
    /// 2026-12-06).
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String>;
    /// A height at or above the highest point of the material, if any is left.
    fn top(&self) -> Option<f64>;
    /// How far above a floor an earlier tool cut flat a section may still show material where
    /// none is left (mm, not negative): the reader's own excess over the true material on a cut
    /// floor. Rest roughing at a level reads its band from this far above the level, so a floor
    /// the operation before cut at the same height is not cleared again in the air; what it may
    /// leave is a layer no thicker than this, for the finishing that follows. 0, the default,
    /// reads the band from the level itself.
    fn floor_skin(&self) -> f64 {
        0.0
    }
    /// How far out from a wall an earlier tool cut a section may still show material where none
    /// is left (mm, not negative): the reader's own excess beside a cut wall, as
    /// [`Remaining::floor_skin`] is above a cut floor. Rest roughing counts the cutter as
    /// reaching material only where it overlaps a section by more than this, so a wall the
    /// operation before finished is not gone round again in the air; what it may leave on a wall
    /// is a layer no thicker than this. 0, the default: any touch counts.
    /// The reader's own skin only: what its sections add on top is [`Remaining::section_spread`].
    fn wall_skin(&self) -> f64 {
        0.0
    }
    /// How much farther out than [`Remaining::wall_skin`] a section asked at `tol` may show
    /// material (mm, not negative): a reader whose section takes each sample square of `tol`
    /// whole where it touches material says how far that reaches. 0, the default: nothing more.
    fn section_spread(&self, tol: f64) -> f64 {
        let _ = tol;
        0.0
    }
}

/// No material left: every section is empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct Nothing;

impl Remaining for Nothing {
    fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(Vec::new())
    }
    fn top(&self) -> Option<f64> {
        None
    }
}

/// The part of `area` (tool-centre regions) where a cutter of radius `radius` standing there
/// could touch `section`, the material left in a band of heights ([`Remaining::section`]):
/// `area` ∩ (`section` ⊕ `radius`). Everything outside it is air for that band by
/// [`Remaining`]'s promise, so the strategy need not clear it there.
///
/// # Errors
/// A radius not finite or below zero, or the kernel refused a region operation.
pub fn to_clear<K: Regions>(kernel: &K, area: &[Region2], section: &[Region2], radius: f64) -> Result<Vec<Region2>, ToolpathError> {
    if !(radius.is_finite() && radius >= 0.0) {
        return Err(ToolpathError::Parameter { name: "radius", value: radius });
    }
    if section.is_empty() || area.is_empty() {
        return Ok(Vec::new());
    }
    let reach = grown(kernel, section, radius)?;
    if reach.is_empty() {
        return Ok(Vec::new());
    }
    kernel.region_boolean(area, &reach, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

/// `regions` grown by `distance` (> 0): the points within `distance` of them, the region
/// [`crate::offset::offset_regions`] gives, made much faster for a section with many sides. That
/// one unites a band for every side through the kernel, a boolean per side; a section of the
/// material left has hundreds of sides, and growing it took most of a rest operation's time. Here
/// the sides are moved outward and cut where they cross, without booleans ([`crate::grow`] where
/// nothing meets as it grows, [`crate::dilate`] where pieces meet and holes close); the bands
/// are still the way wherever neither is sure of its answer. A round corner turning under a
/// thousandth of a radian is its chord there: inside the bands' answer by under a millionth of
/// the distance.
///
/// # Errors
/// A distance not finite, or the kernel refused a region operation.
pub fn grown<K: Regions>(kernel: &K, regions: &[Region2], distance: f64) -> Result<Vec<Region2>, ToolpathError> {
    if distance.is_finite() && distance > 0.0 && crate::geom2::check_regions(regions).is_ok() {
        if let Some(g) = crate::grow::grow_exactly(regions, distance) {
            return Ok(g);
        }
        if let Some(g) = crate::dilate::grow_any(regions, distance) {
            return Ok(g);
        }
    }
    crate::offset::offset_regions(kernel, regions, distance)
}

/// [`grown`] only where it needs no booleans; `None` where it would.
pub fn grown_quick(regions: &[Region2], distance: f64) -> Option<Vec<Region2>> {
    if !(distance.is_finite() && distance > 0.0) || crate::geom2::check_regions(regions).is_err() {
        return None;
    }
    crate::grow::grow_exactly(regions, distance).or_else(|| crate::dilate::grow_any(regions, distance))
}

/// [`Remaining::section`] for the band `low..=high`, its refusal as a [`ToolpathError`] that
/// names it (never "nothing left"), and heights or a tolerance that are not usable refused by
/// name.
///
/// # Errors
/// As above.
pub fn section_of(remaining: &dyn Remaining, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, ToolpathError> {
    for (name, v) in [("band bottom", low), ("band top", high)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v });
        }
    }
    if low > high {
        return Err(ToolpathError::Parameter { name: "band bottom (above its top)", value: low });
    }
    if !(tol.is_finite() && tol > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: tol });
    }
    remaining.section(low, high, tol).map_err(ToolpathError::Remaining)
}
