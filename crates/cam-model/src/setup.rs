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
    /// Bodies of the design that are fixtures (vise jaws, plates); used for collision checks. When
    /// `workholding` is also set, it decides placement and the setup sheet, and these are extra
    /// obstacles.
    pub fixture_bodies: Vec<String>,
    /// Fixtures from the fixture library and how they are set up, placed around the stock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workholding: Vec<crate::FixtureUse>,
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
    /// The work offset register the post calls.
    pub offset: WorkOffset,
}

/// The stock the setup starts from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stock {
    /// A box in WCS coordinates, with a dovetail tenon on its bottom when the blank has one.
    Box {
        min: Vec3,
        max: Vec3,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tenon: Option<crate::Tenon>,
    },
    /// A cylinder along the WCS Z axis.
    Cylinder { center: Vec3, radius: f64, z_min: f64, z_max: f64 },
    /// A body of the design (a casting, or the previous setup's result).
    Body { body: String },
    /// What the named earlier setup left behind, from simulation.
    FromSetup { setup: String },
}

/// A work offset register. Decided 2026-12-05 (integrator): an enum, not an encoded number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkOffset {
    /// G54 to G59: `number` is 54 to 59.
    Standard { number: u8 },
    /// Extended offsets, Haas G154 P1 to P99: `p` is 1 to 99.
    Extended { p: u8 },
}

impl WorkOffset {
    /// G54, the default.
    pub const G54: WorkOffset = WorkOffset::Standard { number: 54 };

    /// Whether the register exists on a control with G54-G59 and P1-P99 extended offsets.
    pub fn is_valid(self) -> bool {
        match self {
            WorkOffset::Standard { number } => (54..=59).contains(&number),
            WorkOffset::Extended { p } => (1..=99).contains(&p),
        }
    }
}

impl Default for WorkOffset {
    fn default() -> Self {
        WorkOffset::G54
    }
}
