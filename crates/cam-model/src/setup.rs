//! Setups: where the part sits on the machine, the stock around it and the work coordinate system.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One setup (one clamping of the part). Its name carries the shop's `OP<n>` so setup sheets and
/// ProShop's Work Order ops line up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub id: String,
    pub name: String,
    /// The ProShop op number this setup belongs to (the `<n>` of `OP<n>`), when known.
    pub op_number: Option<u32>,
    /// Id of the machine in the document's machine list.
    pub machine: Option<String>,
    pub wcs: Wcs,
    pub stock: Stock,
    /// Bodies of the design that are fixtures (vise jaws, plates); used for collision checks.
    pub fixture_bodies: Vec<String>,
    /// Bodies of the design that are the part to cut.
    pub part_bodies: Vec<String>,
    pub operations: Vec<crate::Operation>,
}

/// A work coordinate system: an origin and orientation in the design, and its offset register.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wcs {
    pub origin: Vec3,
    /// Unit X and Z axes of the WCS in design coordinates (Y = Z x X).
    pub x_axis: Vec3,
    pub z_axis: Vec3,
    /// The work offset posted (54 for G54, 154.1 style extended offsets as 1541 and so on).
    pub offset: u32,
}

/// The stock the setup starts from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stock {
    /// A box in WCS coordinates.
    Box { min: Vec3, max: Vec3 },
    /// A cylinder along the WCS Z axis.
    Cylinder { center: Vec3, radius: f64, z_min: f64, z_max: f64 },
    /// A body of the design (a casting, or the previous setup's result).
    Body { body: String },
    /// What the named earlier setup left behind, from simulation.
    FromSetup { setup: String },
}
