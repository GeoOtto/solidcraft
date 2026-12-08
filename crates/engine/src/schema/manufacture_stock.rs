//! Typed contract for `cam.stock.to_body`: the stock left after an operation or a setup made
//! into a solid body.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which stock, and how finely it is simulated.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct StockToBodyParams {
    /// The setup's id.
    pub setup: String,
    /// The stock after this operation of the setup; left out, the stock after the whole setup.
    #[serde(default)]
    pub operation: Option<String>,
    /// The simulation's grid, mm (0.05 when left out, at least 0.01). Walls come out within
    /// about one cell; a finer cell takes longer and may pass the size limit.
    #[serde(default)]
    pub cell: Option<f64>,
    /// The body's name; "Stock after OP10 Pocket1" when left out.
    #[serde(default)]
    pub name: Option<String>,
}

/// The body made.
#[derive(Debug, Serialize, JsonSchema)]
pub struct StockToBody {
    /// The new body's name.
    pub body: String,
    /// The base feature that holds it.
    pub feature: u64,
    /// The feature's name.
    pub name: String,
    /// The grid it was simulated at, mm.
    pub cell: f64,
    /// How much the stock was grown all round before it was made a solid, mm, so the body is
    /// never smaller than the real stock.
    pub grown_by: f64,
    /// How far the fitted faces may lie from the grown stock, mm.
    pub fit: f64,
    /// The most the body stands outside the real stock, mm: the growth, the fit and half a
    /// cell's diagonal (walls are sampled at the cells' centres).
    pub oversize: f64,
    /// Triangles in the mesh that was converted.
    pub triangles: usize,
    /// Faces of the body.
    pub faces: usize,
    /// The body's volume, mm³.
    pub volume: f64,
    /// How the base feature keeps the body: `native` (exact records) or `step`.
    pub stored: String,
    /// What was left out of the body or done differently from what was asked (an operation with
    /// no tool or that could not be simulated, a coarser grid), in shop words. Empty when none.
    pub warnings: Vec<String>,
}
