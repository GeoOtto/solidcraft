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
pub trait Remaining {
    /// The material's section at height `z`: regions in the frame's XY plane holding every point
    /// of the true material at heights within `tol` of `z` (a superset; it may hold air too).
    /// An empty list: no material there.
    fn section(&self, z: f64, tol: f64) -> Result<Vec<Region2>, String>;
    /// A height at or above the highest point of the material, if any is left.
    fn top(&self) -> Option<f64>;
}

/// No material left: every section is empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct Nothing;

impl Remaining for Nothing {
    fn section(&self, _z: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(Vec::new())
    }
    fn top(&self) -> Option<f64> {
        None
    }
}

/// The part of `area` (tool-centre regions) where a cutter of radius `radius` standing there
/// could touch `section`, a section of the material left ([`Remaining::section`]):
/// `area` ∩ (`section` ⊕ `radius`). Everything outside it is air to the tool by
/// [`Remaining`]'s promise, so the strategy need not clear it.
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
    let reach = crate::offset::offset_regions(kernel, section, radius)?;
    if reach.is_empty() {
        return Ok(Vec::new());
    }
    kernel.region_boolean(area, &reach, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

/// [`Remaining::section`], its refusal as a [`ToolpathError`] that names it (never "nothing
/// left"), and a height or tolerance that is not usable refused by name.
///
/// # Errors
/// As above.
pub fn section_of(remaining: &dyn Remaining, z: f64, tol: f64) -> Result<Vec<Region2>, ToolpathError> {
    if !z.is_finite() {
        return Err(ToolpathError::Parameter { name: "height", value: z });
    }
    if !(tol.is_finite() && tol > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: tol });
    }
    remaining.section(z, tol).map_err(ToolpathError::Remaining)
}
