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
    /// `entry`: where each loop starts, picked on the part (George, 2026-12-07: "we even have a
    /// button to select the position"): a point in design coordinates, mm, so it stays put when
    /// the WCS or a 3+2 plane moves; each loop starts at its point nearest the pick, on a 3+2
    /// operation after projecting the pick along the tool axis. `None` (older files and the
    /// default): the strategy picks a corner where a lead fits. Decided 2026-12-07 (integrator).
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<Vec3>,
    },
    Pocket2d {
        faces: Vec<String>,
        passes: Passes,
        /// Rest machining: clear, at each depth, only where the operations before this one
        /// left material (read from the conservative in-process stock). Off in a file without
        /// it.
        #[serde(default)]
        rest: bool,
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
        /// Rest machining: clear, at each depth, only where the operations before this one
        /// left material (read from the conservative in-process stock). Off in a file without
        /// it.
        #[serde(default)]
        rest: bool,
    },
    Slot {
        edges: Vec<String>,
        passes: Passes,
    },
    /// A chamfer mill's flank on the picked `edges`, `width` wide (mm), the tip `tip_offset`
    /// below the chamfer's lower edge. Depth is measured from the operation's top.
    ///
    /// The wall-side edge of a chamfer already modelled in the part: the engine passes the sharp edge the
    /// chamfer replaced (the wall-side edge carried up to the top face's plane), so the strategy
    /// cuts the same chamfer it would on an unchamfered part, with `width` the modelled chamfer's
    /// (#237, integrator 2026-12-07).
    Chamfer2d {
        edges: Vec<String>,
        width: f64,
        tip_offset: f64,
        /// Arc on and arc off at each loop's start (George, 2026-12-07). `None` (older files)
        /// goes straight down beside the edge as before; new operations start with
        /// [`Leads::for_tool`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leads: Option<Leads>,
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
    /// Helical boring of round holes (`internal`) or bosses, picked by their round wall face as
    /// for `Drill`: down on a helix at `pitch` per turn (mm; None = 10% of the tool's diameter),
    /// then a flat circle at `passes.bottom`, in radial rings `passes.stepover` apart from the
    /// drilled hole (or from solid) out to the wall less `passes.radial_stock_to_leave`.
    /// `finishing_passes` more turns at the full radius, `spring_pass` one repeat there.
    /// `direction` is Climb or Conventional (Both is refused). Plan
    /// `cam-plan/Plan - Bore and Trace (2026-12-06).md`; decided 2026-12-06 (integrator).
    Bore {
        holes: Vec<String>,
        #[serde(default = "yes")]
        internal: bool,
        passes: Passes,
        #[serde(default)]
        pitch: Option<f64>,
        #[serde(default = "one_pass")]
        finishing_passes: u32,
        #[serde(default)]
        spring_pass: bool,
        #[serde(default)]
        direction: CutDirection,
    },
    /// The tool's centre along picked edges and curves (`<owner>::<name>` refs, as Scribe), joined
    /// into chains, at each depth from `passes.top` to `passes.bottom` by `passes.stepdown`.
    /// `axial_offset` lowers the tip further (mm; negative raises it). `chamfer` puts a chamfer
    /// mill's flank on the curve at `width`, the tip `tip_offset` below it, as `Chamfer2d`.
    /// Same plan.
    Trace {
        curves: Vec<String>,
        passes: Passes,
        #[serde(default)]
        axial_offset: f64,
        #[serde(default)]
        chamfer: Option<TraceChamfer>,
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

/// Which way a pass cuts. Decided 2026-12-05 (integrator, with the 3D settings); the bore reads
/// Climb or Conventional, the 3D finishing passes all three.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutDirection {
    #[default]
    Climb,
    Conventional,
    /// Both ways, the tool staying down between passes where it can.
    Both,
}

/// A trace's chamfer: the chamfer's width on the curve and how far the tool's tip goes below
/// the chamfer (mm), as `Strategy::Chamfer2d`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceChamfer {
    pub width: f64,
    pub tip_offset: f64,
}

fn yes() -> bool {
    true
}

fn one_pass() -> u32 {
    1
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
    /// Feed height (mm above `top`): the tool rapids down to it, then goes on down at the plunge
    /// feed (plunge, ramp or helix). The rapid stops at the higher of this height and the highest
    /// material under the move plus clearance, read from the stock top or the in-process stock.
    /// `None` is 5.08 mm (0.2 in, what CAM programmers expect when nothing is set). Must be
    /// finite and not negative. Decided 2026-12-06 (integrator, Toolpath Theo).
    #[serde(default)]
    pub feed_height: Option<f64>,
    /// Where each height comes from, when the person chose a reference (George, 2026-12-06:
    /// "selected surface, model top, model bottom, stock top, stock bottom", each with an offset).
    /// `None` (older files, or heights only typed): the absolute values above are the heights.
    /// With refs, the absolute values stay the ones every strategy reads; the engine re-resolves
    /// them from the refs before generating and before the part check, so a changed model or
    /// stock moves them. A ref that can't be resolved (a face gone) is a finding, and the last
    /// absolute values are kept. Decided 2026-12-07 (integrator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_refs: Option<Box<HeightRefs>>,
    /// Arc on and arc off at each start and end of a cut along a wall (contour, chamfer, trace,
    /// the wall ring of pocket and adaptive). `Some` wins over `lead_radius`; `None` (older
    /// files) keeps what `lead_radius` alone did. New operations start with
    /// [`Leads::for_tool`]. George, 2026-12-07: "usually not something that you have to touch".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leads: Option<Leads>,
}

/// How a cut along a wall is joined on and off: a straight run, then an arc that turns onto the
/// wall (and the same mirrored at the end when `lead_out`). Lengths in mm, `sweep` in radians.
/// A strategy that finds no room shrinks the arc (halved up to three times), then drops the
/// straight run and tries again, then goes without a lead; a lead left out where one was picked,
/// and a finishing pass's lead shrunk to the room the roughing left, are named in a note. Once
/// control compensation is built, a lead under it must keep its straight run: the control turns
/// comp on along a straight move, never along an arc (Verify Vera's condition 2 on the plan).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Leads {
    /// Radius of the tool centre's arc onto the wall; 0 is no arc (the straight still applies).
    pub radius: f64,
    /// How far the arc turns, radians, above 0 and at most a half turn.
    pub sweep: f64,
    /// Straight run before the arc (and after the arc off), 0 for none.
    pub straight: f64,
    /// Arc off the wall at the end as well as on at the start.
    pub lead_out: bool,
}

impl Leads {
    /// The shop default for a tool of this diameter: arc radius a quarter of the diameter, a
    /// quarter turn, a straight run a tenth of the diameter, arc off on. The form and the engine
    /// both start new operations from this, so they never disagree. A diameter that isn't finite
    /// or above 0 gives zero lengths (no arc, no straight).
    pub fn for_tool(diameter: f64) -> Self {
        let d = if diameter.is_finite() && diameter > 0.0 { diameter } else { 0.0 };
        Self { radius: 0.25 * d, sweep: std::f64::consts::FRAC_PI_2, straight: 0.1 * d, lead_out: true }
    }
}

/// The four heights of [`Passes`] as references plus offsets. Every level and offset is measured
/// along the tool axis in the operation's own work plane: on a 3+2 operation, the tilted plane's
/// Z (as `cam.geometry.measure` answers it for that `work_plane`), not the WCS Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeightRefs {
    pub top: HeightRef,
    pub bottom: HeightRef,
    pub clearance: HeightRef,
    pub retract: HeightRef,
}

/// One height: a level to measure from and a signed offset from it (mm, up the tool axis).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeightRef {
    pub from: HeightFrom,
    pub offset: f64,
}

/// What a height is measured from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeightFrom {
    /// The work plane's origin: `offset` is the height itself.
    Absolute,
    /// The operation's own top (after it is resolved). Not for `top` itself: a depth below the
    /// top for `bottom`, a distance above it for `clearance` and `retract`.
    Top,
    /// The highest point of the setup's part bodies.
    ModelTop,
    /// The lowest point of the setup's part bodies.
    ModelBottom,
    StockTop,
    StockBottom,
    /// A face picked on the part (`"<body>::<persistent name>"`): its highest point for a flat
    /// face, as `cam.geometry.measure` gives `z_max`.
    Face {
        face: String,
    },
}

/// The levels a [`HeightRefs`] is resolved against, measured in the operation's work plane.
/// `None`: not known (a stock with no top, a face not found).
pub struct HeightLevels<'a> {
    pub model_top: Option<f64>,
    pub model_bottom: Option<f64>,
    pub stock_top: Option<f64>,
    pub stock_bottom: Option<f64>,
    /// A picked face's level, by its reference.
    pub face: &'a dyn Fn(&str) -> Option<f64>,
}

/// The four heights a [`HeightRefs`] gives, mm: top, bottom, clearance, retract.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedHeights {
    pub top: f64,
    pub bottom: f64,
    pub clearance: f64,
    pub retract: f64,
}

/// Which height could not be resolved, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct UnresolvedHeight {
    /// `top`, `bottom`, `clearance` or `retract`.
    pub height: &'static str,
    pub from: HeightFrom,
}

impl HeightRefs {
    /// The four heights against `levels`: the top first, since the others may be measured from
    /// it. The first height that can't be resolved is the error; the caller keeps its last
    /// absolute values and says which.
    pub fn resolve(&self, levels: &HeightLevels<'_>) -> Result<ResolvedHeights, UnresolvedHeight> {
        let level = |name: &'static str, r: &HeightRef, top: Option<f64>| -> Result<f64, UnresolvedHeight> {
            let base = match &r.from {
                HeightFrom::Absolute => Some(0.0),
                HeightFrom::Top => top,
                HeightFrom::ModelTop => levels.model_top,
                HeightFrom::ModelBottom => levels.model_bottom,
                HeightFrom::StockTop => levels.stock_top,
                HeightFrom::StockBottom => levels.stock_bottom,
                HeightFrom::Face { face } => (levels.face)(face),
            };
            match base {
                Some(z) if z.is_finite() && r.offset.is_finite() => Ok(z + r.offset),
                _ => Err(UnresolvedHeight { height: name, from: r.from.clone() }),
            }
        };
        let top = level("top", &self.top, None)?;
        Ok(ResolvedHeights {
            top,
            bottom: level("bottom", &self.bottom, Some(top))?,
            clearance: level("clearance", &self.clearance, Some(top))?,
            retract: level("retract", &self.retract, Some(top))?,
        })
    }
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
    /// Ramp up and over each tab at 45° (at feed, up and back down) instead of a straight lift
    /// and drop; a straight drop needs a centre-cutting tool.
    #[serde(default = "yes")]
    pub ramp: bool,
}

/// Where the tabs go on each closed loop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabPlacement {
    /// `count` tabs spaced evenly along each closed loop (1 to `MAX_TABS`).
    Even { count: u32 },
    /// One tab at the point of each loop nearest each picked point (design coordinates, mm: a
    /// picked spot stays on the part when the WCS or a 3+2 plane moves; the caller maps them
    /// into the operation's frame).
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
