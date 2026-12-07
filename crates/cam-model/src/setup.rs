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
    /// How `stock` was sized, so it can be sized again when the part changes and the setup form
    /// reopens as it was made. `None`: the stock is fixed as stored. Readers of the stock read
    /// `stock`, never this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_rule: Option<StockRule>,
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
    /// The work material: the id of a material in the shop's materials file (`cam-library`'s
    /// `materials`), which starting feeds and speeds are worked out for. `None`: not chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The material as the job states it (ProShop's Part Stock Material and Grade), kept as
    /// written for the setup sheet even when no material in the file matches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_text: Option<String>,
    /// What a person should know about how the setup was made, for causes nothing can see again
    /// later (a template's fixture the library did not have). Findings that placing the fixtures
    /// works out each time (a shallow grip) are not kept here. Cleared when the cause goes away
    /// ([`Setup::clear_settled_findings`]); the setup sheet and the simulation summary show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<crate::SetupFinding>,
}

impl Setup {
    /// Drops the findings whose cause is gone: a missing fixture once the setup's workholding
    /// holds a fixture with that id (it was added to the library and the setup placed again).
    /// Kinds this build does not know are kept.
    pub fn clear_settled_findings(&mut self) {
        let workholding = &self.workholding;
        self.findings.retain(|f| match f {
            crate::SetupFinding::FixtureMissing { fixture } => !workholding.iter().any(|u| u.def.id == *fixture),
            _ => true,
        });
    }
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
    /// A tube along the WCS Z axis: material between the two radii (`0 < inner_radius <
    /// outer_radius`).
    Tube { center: Vec3, outer_radius: f64, inner_radius: f64, z_min: f64, z_max: f64 },
    /// A body of the design (a casting, or the previous setup's result).
    Body { body: String },
    /// What the named earlier setup left behind, from simulation, less any saw cuts made by hand
    /// between the two setups.
    FromSetup {
        setup: String,
        /// Cuts made off the machine (a saw cut by hand) after the earlier setup and before this
        /// one, in order. Older designs have none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cuts: Vec<SawCut>,
    },
}

/// A cut made by hand off the machine: everything on the `normal` side of the plane through
/// `point` is taken away (the offcut); the rest is the stock the next setup gets. Design
/// coordinates, mm; `normal` need not be unit but must not be zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SawCut {
    pub point: Vec3,
    pub normal: Vec3,
    /// What the machinist is told, printed with the step on the setup sheet ("band saw, leave
    /// 0.050"). Empty: nothing extra.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// How the setup form sized a setup's stock from its part bodies, so the form reopens as it was
/// made and its "update stock" can size it again. `Setup.stock` is the stock; every reader ignores
/// this. All lengths mm, offsets finite and at least 0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StockRule {
    /// A box around the part bodies' exact bounds in the WCS: `side` added on X and Y, `top`
    /// above, `bottom` below; each size rounded up to a whole `round_to` when set.
    RelativeBox {
        side: f64,
        top: f64,
        bottom: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        round_to: Option<f64>,
    },
    /// A cylinder (or a tube, which keeps its inner radius) along the WCS Z about the centre of
    /// the bounds in X and Y: radius half the bounds' XY diagonal plus `side`, `top` above,
    /// `bottom` below; the diameter and length rounded up to a whole `round_to` when set.
    RelativeCylinder {
        side: f64,
        top: f64,
        bottom: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        round_to: Option<f64>,
    },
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
