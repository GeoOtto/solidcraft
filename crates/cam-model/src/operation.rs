//! Operations: what a programmer asks for. A strategy crate turns one into a `Toolpath`.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One machining operation in a setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub name: String,
    /// Id of the tool in the document's tool list.
    pub tool: String,
    /// Index into the tool's presets, or None for the values below.
    pub preset: Option<usize>,
    pub spindle_rpm: f64,
    pub cutting_feed: f64,
    pub plunge_feed: f64,
    pub coolant: crate::Coolant,
    /// Where cutter radius compensation is done; most strategies use `Computer`.
    #[serde(default)]
    pub compensation: Compensation,
    pub kind: OperationKind,
    pub suppressed: bool,
    /// Hand edits of the generated toolpath, applied in order after every generation
    /// ([`crate::edit`]). Empty: the toolpath is the strategy's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<crate::edit::ToolpathEdit>,
    /// Where the speeds and feeds came from, so the post check and the setup sheet can say
    /// "calculated, no shop preset". Kept in step with `preset`: `Preset` exactly when `preset`
    /// is set. Older designs read `Typed`.
    #[serde(default)]
    pub feeds_source: FeedsSource,
}

/// Where an operation's speeds and feeds came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedsSource {
    /// Typed by the programmer (or from a design saved before this was kept).
    #[default]
    Typed,
    /// The tool's preset named by `Operation::preset`.
    Preset,
    /// Worked out from the materials file for the setup's material.
    Calculated,
}

/// How the tool is oriented for the whole operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperationKind {
    /// 3-axis, tool along the WCS Z axis.
    ThreeAxis(Strategy),
    /// 3+2: the strategy runs in a tilted work plane (origin, X and Z axes in WCS coordinates).
    Positional { origin: Vec3, x_axis: Vec3, z_axis: Vec3, strategy: Strategy },
    /// Simultaneous multi-axis.
    MultiAxis(MultiAxisStrategy),
}

/// The 2.5D and 3D strategies. Geometry is named by design face and edge ids, resolved through
/// `kernel-api` by the strategy crate. `Engrave` is text cut on a flat face ([`Engrave`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum Strategy {
    Face {
        passes: Passes,
    },
    /// `stepovers`, `finish_passes` and `finish_stepover` decided 2026-12-06 (integrator;
    /// MD995101S match): `stepovers` roughing passes `passes.stepover` apart, working in toward
    /// the edge, then `finish_passes` passes `finish_stepover` (mm) apart, the last on the edge
    /// (less any radial stock), at the final depth only. Older files read 1, 0 and 0: one pass
    /// on the edge at every depth, as before.
    Contour2d {
        edges: Vec<String>,
        passes: Passes,
        side: Side,
        #[serde(default = "one")]
        stepovers: u32,
        #[serde(default)]
        finish_passes: u32,
        #[serde(default)]
        finish_stepover: f64,
        /// Holding tabs left standing on each closed loop, `None` for none. Decided 2026-12-06
        /// (George: every tab setting is the programmer's choice per job; integrator).
        #[serde(default)]
        tabs: Option<Tabs>,
    },
    Pocket2d {
        faces: Vec<String>,
        passes: Passes,
    },
    /// `from_outside`: enter from outside the stock (the setup's `Stock`) at full depth where the
    /// tool fits there, instead of helixing down inside the part. Decided 2026-12-05 (integrator).
    ///
    /// `heavy_bite`: what to do where the path's engagement would exceed the limit (mostly near
    /// walls and in corners). Decided 2026-12-06 (integrator, George's choice per operation).
    Adaptive2d {
        faces: Vec<String>,
        passes: Passes,
        optimal_load: f64,
        #[serde(default)]
        from_outside: bool,
        #[serde(default)]
        heavy_bite: HeavyBite,
    },
    Slot {
        edges: Vec<String>,
        passes: Passes,
    },
    Chamfer2d {
        edges: Vec<String>,
        width: f64,
        tip_offset: f64,
    },
    Drill {
        holes: Vec<String>,
        cycle: DrillCycle,
    },
    /// Helical thread milling, internal or external. Fields after `pitch` decided 2026-12-06
    /// (integrator; `cam-plan/Plan - Thread milling (2026-12-06).md` section 3). Every one has a
    /// serde default, so files saved before read; a `None` length is taken from the hole (or the
    /// named thread) when the toolpath is made.
    ThreadMill {
        holes: Vec<String>,
        internal: bool,
        /// Thread pitch, mm (crest to crest, not the lead).
        pitch: f64,
        /// The thread as named on the drawing or the hole (`1/2-13 UNC-2B`, `M8x1.25-6H`), read
        /// through the app's thread service; `None` when the fields below are typed alone.
        #[serde(default)]
        thread: Option<String>,
        #[serde(default)]
        hand: ThreadHand,
        /// Number of starts; the lead is `starts * pitch`.
        #[serde(default = "one")]
        starts: u32,
        /// Major diameter, mm (internal: the groove root; external: the stock diameter).
        #[serde(default)]
        major_diameter: Option<f64>,
        /// Radial depth of the profile, mm; `None` for the named thread's or the 60° default.
        #[serde(default)]
        thread_depth: Option<f64>,
        /// Thread start and end heights, mm in the setup's WCS (or the work plane).
        #[serde(default)]
        top: Option<f64>,
        #[serde(default)]
        bottom: Option<f64>,
        /// How many of a multi-tooth mill's teeth each axial step uses; `None` uses as many as
        /// fit (one step where the teeth cover the thread).
        #[serde(default)]
        teeth_per_step: Option<u32>,
        /// Radial passes to full depth, equal chip area per pass.
        #[serde(default = "one")]
        radial_passes: u32,
        /// Repeat the last pass at full depth.
        #[serde(default)]
        spring_pass: bool,
        #[serde(default)]
        direction: ThreadDirection,
    },
    Adaptive3d {
        faces: Vec<String>,
        passes: Passes,
        optimal_load: f64,
    },
    Parallel3d {
        faces: Vec<String>,
        stepover: f64,
        angle: f64,
    },
    Scallop3d {
        faces: Vec<String>,
        stepover: f64,
    },
    Pencil3d {
        faces: Vec<String>,
    },
    Contour3d {
        faces: Vec<String>,
        stepdown: f64,
    },
    Engrave(Engrave),
}

fn one() -> u32 {
    1
}

/// A thread's hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadHand {
    #[default]
    Right,
    Left,
}

/// Which way a thread mill cuts. Climb on an internal thread orbits counter-clockwise (G03)
/// with M03; conventional reverses the orbit and the Z direction, so the groove keeps its hand.
/// Kept apart from the 3D strategies' cut direction, which has a both-ways choice a thread has not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadDirection {
    #[default]
    Climb,
    Conventional,
}

/// Text engraved on a flat face. A control with its own engraving cycle (Haas G47) cuts it in its
/// own font; any other control gets the same text as plain moves in SolidCraft's single-line
/// font. Lengths are in the setup's WCS (or the work plane for 3+2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Engrave {
    pub content: EngraveContent,
    /// Lower left of the first letter, on the text's baseline, in the plane's X and Y.
    pub start: [f64; 2],
    /// Z of the face the text is cut into.
    pub top: f64,
    /// The design face picked, when there is one, so the face's Z can be read again.
    pub face: Option<String>,
    /// Capital letter height.
    pub height: f64,
    /// How deep the letters are cut below `top` (positive).
    pub depth: f64,
    /// Turn of the baseline from the plane's +X, counter-clockwise seen from +Z, radians.
    pub angle: f64,
    /// Height of the retract plane RELATIVE to `top` (a distance above the face, positive), as
    /// in `Passes`; the toolpath's `TextEngrave::retract` is the absolute Z it gives. The tool
    /// lifts there between strokes.
    pub clearance: f64,
    /// Ask the control for a tight corner tolerance while engraving (Haas: G187 E), so small
    /// letters keep their corners.
    pub sharp_corners: bool,
}

/// What an engraving cuts, as Haas documents its G47 text engraving cycle (Haas mill programming
/// manual, G-codes, "G47 Text Engraving (Group 00)"): P0 engraves the comment's text as written,
/// P1 a serial number that counts up by one each part, its digit count set by one `#` per digit
/// and the next number kept in macro variable #599. Other modes (for example a date) join here
/// once a Haas manual page for them is cited.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "content", rename_all = "snake_case")]
pub enum EngraveContent {
    /// The text as typed (Haas G47 P0).
    Text { text: String },
    /// A serial number the control counts up by one each part, with this many digits (Haas G47
    /// P1; the next number is kept on the control). Only a control with an engraving cycle can
    /// cut it.
    SerialNumber { digits: u8 },
}

/// Simultaneous 5-axis strategies (Stage 5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum MultiAxisStrategy {
    Swarf { faces: Vec<String>, passes: Passes },
    MultiAxisContour { edges: Vec<String> },
    Flow { faces: Vec<String>, stepover: f64 },
}

/// Depths, stock to leave and linking shared by most strategies (mm).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Passes {
    pub top: f64,
    pub bottom: f64,
    pub stepdown: f64,
    pub stepover: f64,
    pub radial_stock_to_leave: f64,
    pub axial_stock_to_leave: f64,
    pub clearance_height: f64,
    pub retract_height: f64,
    /// Ramp angle, radians; None plunges.
    pub ramp_angle: Option<f64>,
    pub lead_radius: f64,
    /// Diameter of the hole a helical entry cuts (mm): the tool centre's helix diameter plus the
    /// tool diameter, so it must be finite and above the tool diameter. Read only by strategies
    /// that enter on a helix, and only when `ramp_angle` is `Some`. `None` lets the strategy
    /// choose, and it refuses with a reason rather than plunge when nothing fits. Decided
    /// 2026-12-05 (integrator, with Verify Vera).
    #[serde(default)]
    pub helix_diameter: Option<f64>,
}

/// Holding tabs on a 2D contour: short stretches of each closed loop where the passes below
/// `height` above the operation's bottom step up and over, so the part stays joined to the stock.
/// Open chains get no tabs (a strategy names that with a note).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tabs {
    #[serde(default)]
    pub placement: TabPlacement,
    /// The tab's width along the path (mm), measured at the tool's edge: the uncut tab is
    /// exactly this wide. Above 0.
    pub width: f64,
    /// How tall the tab stands above the operation's bottom (mm). Above 0.
    pub height: f64,
    /// Ramp up and over each tab (at the operation's ramp angle, else 45°) instead of a straight
    /// lift and drop.
    #[serde(default = "yes")]
    pub ramp: bool,
}

fn yes() -> bool {
    true
}

/// Where the tabs go on each closed loop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabPlacement {
    /// `count` tabs spaced evenly along each closed loop (1 to `MAX_TABS`).
    Even { count: u32 },
    /// One tab at the point of each loop nearest each picked point (operation frame, mm).
    At { points: Vec<[f64; 3]> },
}

impl Default for TabPlacement {
    fn default() -> Self {
        TabPlacement::Even { count: 4 }
    }
}

/// Most tabs on one loop.
pub const MAX_TABS: u32 = 100;

/// How 2D adaptive handles spots where the engagement would exceed its limit. `SlowFeed` (the
/// default) keeps the fast path and lowers the feed over those spans; `EvenBite` reshapes the path
/// so the limit holds, at a longer cycle time (and still slows any span left over the limit).
/// Either way each spot is named as a finding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeavyBite {
    #[default]
    SlowFeed,
    EvenBite,
}

/// Cutter radius compensation, as CAM programmers name the choices. `Computer`: the path is
/// already offset and no G41/G42 is posted. `Control`: the path is the part edge and the control
/// offsets it by the full radius from its D register. `Wear`: the path is offset and G41/G42 is
/// posted so the operator can adjust a small wear value. `InverseWear`: as `Wear` with the
/// opposite side code. Decided 2026-12-05 (integrator).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compensation {
    #[default]
    Computer,
    Control,
    Wear,
    InverseWear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Outside,
    Inside,
    On,
}

/// Canned drilling cycles; the post maps each to the control's own code (G81, G83, G84, ...).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cycle", rename_all = "snake_case")]
pub enum DrillCycle {
    Drill { dwell_s: f64 },
    Peck { peck: f64 },
    ChipBreak { peck: f64 },
    Tap { rigid: bool },
    Bore { dwell_s: f64 },
}
