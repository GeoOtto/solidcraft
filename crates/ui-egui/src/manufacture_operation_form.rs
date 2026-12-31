//! The Manufacture window's operation form: one form per strategy (Face, 2D Contour, 2D Pocket,
//! 2D Adaptive, Drill, Thread Mill, Slot, 2D Chamfer, Engrave, 3D Adaptive, Parallel, Steep and
//! Shallow, Probe, Probe Geometry), the tool and its speeds and feeds, the passes and heights, and the
//! design geometry the strategy cuts, taken from the shared selection.
//!
//! The form only builds parameters: OK runs `cam.operation.create` or `cam.operation.update`.
//! Geometry is stored by name, `<body>::<persistent name>` (the names `solidcraft_doc::naming`
//! gives faces and edges), so an upstream edit that renumbers faces does not move an operation to
//! another face; the toolpath commands resolve the names. Lengths and feeds are shown and typed in
//! the design's unit (feeds per minute); the program keeps millimetres. Heights are absolute Z in
//! the setup's work coordinate system, filled from the exact geometry through
//! `cam.geometry.measure` when it is there, else from the setup's stock box.
//!
//! Tool orientation: the setup's WCS (3-axis), or a 3+2 work plane square to a picked flat face
//! (`cam.work_plane` makes it and checks the setup's machine reaches it), with X along a picked
//! edge or from the WCS, and a flip. The operation is then `OperationKind::Positional` and its
//! heights, picks and engraving start are in that plane. The plane's maths is the engine's
//! (`cmd::manufacture_plane`); the form only stores what it answers.

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::cmd::manufacture_toolpath::{EXTERNAL_DEPTH_PER_PITCH, INTERNAL_DEPTH_PER_PITCH, PROFILE_ANGLE_TOLERANCE_DEG};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::operation::{finish_tolerance, rough_tolerance, worked_out_free_feed};
use solidcraft_engine::doc::manufacture::model::probe::{
    DEFAULT_CORRECTION_LIMIT, DEFAULT_OVERTRAVEL, DEFAULT_PROBE_CLEARANCE, DEFAULT_PROBE_FEED, DEFAULT_SIZE_TOLERANCE, WALL_MARGIN,
};
use solidcraft_engine::doc::manufacture::model::{
    AngleSettings, Boundary3d, BoundaryBy, Compensation, Coolant, CutDirection, DEFAULT_CHAMFER_CUSP, DEFAULT_DRILL_FEED_HEIGHT, DrillCycle, EdgeProfile,
    Engrave, EngraveContent, FaceEnds, HeavyBite, HeightFrom, HeightRef, HeightRefs, HoleChamfer, Leads, LoopSide, Operation, OperationKind, Passes,
    Probe, ProbeKind, ProbeUpdate, Setup, ShallowPasses, Side, Stock, Strategy, SurfaceGroup, SurfaceRole, Tabs, ThreadDirection, ThreadFeed, ThreadHand, Tool,
    ToolKind, TraceChamfer, WorkOffset,
};
use solidcraft_engine::doc::thread_forms::{self as threads, ScrewThread};
use solidcraft_kernel::threads as kernel_threads;
use solidcraft_kernel::threads::{ThreadItem, ThreadSide};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use solidcraft_engine::cmd::manufacture_plane::{FaceLevel, Plane, edge_is_level, face_level, is_flat_wall};
use solidcraft_engine::cmd::manufacture_toolpath::{
    BorePasses, PicksRead, ProbeFaces, begin_picks_fit, bore_passes, drill_depths, flute_passes, probe_faces, toolpaths_made, walls_round_top,
};
use solidcraft_engine::doc::manufacture::MAX_BORE_PASSES;

use solidcraft_cam_library::shop_defaults::ShopDefaults;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_cut_figure::CutDim;
use crate::manufacture_height_view::Height;
use crate::manufacture_operation_layout::{self as layout, Choosing, SpeedLinks};
use crate::manufacture_shop_feeds::{ShopField, ShopValue, Source};
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// The strategies with a form, in the order the Strategy list shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrategyChoice {
    Probe,
    /// The same probing cycles, checking a cut size or correcting the tool that cut it instead of
    /// setting the work offset.
    ProbeGeometry,
    Face,
    Contour,
    Pocket,
    Drill,
    Slot,
    Chamfer,
    Engrave,
    Adaptive,
    ThreadMill,
    Bore,
    Trace,
    Adaptive3d,
    Parallel,
    SteepShallow,
}

impl StrategyChoice {
    /// Whether the type only roughs (the shop's `RGH`): another operation finishes after it.
    fn roughs(self) -> bool {
        matches!(self, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d)
    }

    /// Every type (tests).
    #[cfg(test)]
    pub(crate) const ALL: &[StrategyChoice] = &[
        StrategyChoice::Probe,
        StrategyChoice::ProbeGeometry,
        StrategyChoice::Face,
        StrategyChoice::Contour,
        StrategyChoice::Pocket,
        StrategyChoice::Adaptive,
        StrategyChoice::Drill,
        StrategyChoice::ThreadMill,
        StrategyChoice::Bore,
        StrategyChoice::Slot,
        StrategyChoice::Chamfer,
        StrategyChoice::Trace,
        StrategyChoice::Engrave,
        StrategyChoice::Adaptive3d,
        StrategyChoice::Parallel,
        StrategyChoice::SteepShallow,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            StrategyChoice::Face => tr!("ui.cam_op_strategy_face"),
            StrategyChoice::Contour => tr!("ui.cam_op_strategy_contour"),
            StrategyChoice::Pocket => tr!("ui.cam_op_strategy_pocket"),
            StrategyChoice::Drill => tr!("ui.cam_op_strategy_drill"),
            StrategyChoice::Slot => tr!("ui.cam_op_strategy_slot"),
            StrategyChoice::Chamfer => tr!("ui.cam_op_strategy_chamfer"),
            StrategyChoice::Engrave => tr!("ui.cam_op_strategy_engrave"),
            StrategyChoice::Adaptive => tr!("ui.cam_op_strategy_adaptive"),
            StrategyChoice::ThreadMill => tr!("ui.cam_op_strategy_thread_mill"),
            StrategyChoice::Bore => tr!("ui.cam_op_strategy_bore"),
            StrategyChoice::Trace => tr!("ui.cam_op_strategy_trace"),
            StrategyChoice::Probe => tr!("ui.cam_op_strategy_probe"),
            StrategyChoice::ProbeGeometry => tr!("ui.cam_op_strategy_probe_geometry"),
            StrategyChoice::Adaptive3d => tr!("ui.cam_op_strategy_adaptive3d"),
            StrategyChoice::Parallel => tr!("ui.cam_op_strategy_parallel"),
            StrategyChoice::SteepShallow => tr!("ui.cam_op_strategy_steep_shallow"),
        }
    }

    /// What the strategy cuts, picked from the model.
    pub(crate) fn geometry(self) -> Geometry {
        match self {
            StrategyChoice::Face => Geometry::None,
            StrategyChoice::Contour | StrategyChoice::Slot | StrategyChoice::Chamfer | StrategyChoice::Trace => Geometry::Edges,
            StrategyChoice::Pocket | StrategyChoice::Adaptive => Geometry::Floors,
            StrategyChoice::Engrave => Geometry::Surface,
            // A bore's round wall: a hole's or a boss's (George, 2026-12-07).
            StrategyChoice::Drill | StrategyChoice::ThreadMill | StrategyChoice::Bore => Geometry::Holes,
            StrategyChoice::Adaptive3d
            | StrategyChoice::Parallel
            | StrategyChoice::SteepShallow
            | StrategyChoice::Probe
            | StrategyChoice::ProbeGeometry => Geometry::Surfaces,
        }
    }

    /// The cutter compensation choices the strategy offers: the ones that place G41/G42 on their
    /// walls (contour, pocket, chamfer and bore), and Computer alone on every other.
    fn compensations(self) -> &'static [Compensation] {
        let n = match self {
            StrategyChoice::Contour | StrategyChoice::Pocket => 4,
            StrategyChoice::Chamfer | StrategyChoice::Bore => 3,
            _ => 1,
        };
        COMPENSATIONS.get(..n).unwrap_or(&COMPENSATIONS)
    }

    /// Whether the strategy cuts in passes (depths, stepdown, linking).
    pub(crate) fn has_passes(self) -> bool {
        !matches!(
            self,
            StrategyChoice::Drill
                | StrategyChoice::Chamfer
                | StrategyChoice::Engrave
                | StrategyChoice::ThreadMill
                | StrategyChoice::Probe
                | StrategyChoice::ProbeGeometry
        )
    }

    /// Whether the strategy runs a spindle probe: no speeds, no coolant, faces to touch.
    pub(crate) fn is_probe(self) -> bool {
        matches!(self, StrategyChoice::Probe | StrategyChoice::ProbeGeometry)
    }

    /// Whether the strategy can use `tool`: a probing operation only a probe, every other one
    /// anything but a probe (the program refuses the rest).
    pub(crate) fn takes_tool(self, tool: &Tool) -> bool {
        self.is_probe() == (tool.kind == ToolKind::Probe)
    }

    /// Whether `tool` is the kind of tool this strategy is usually run with (George, 2026-12-07:
    /// those come first in the tool list; any tool can still be picked).
    pub(crate) fn suits(self, tool: &Tool) -> bool {
        use ToolKind as K;
        let kinds: &[ToolKind] = match self {
            StrategyChoice::Probe | StrategyChoice::ProbeGeometry => &[K::Probe],
            StrategyChoice::Face => &[K::FaceMill, K::FlatEndMill, K::BullNoseEndMill],
            StrategyChoice::Contour | StrategyChoice::Pocket | StrategyChoice::Adaptive | StrategyChoice::Adaptive3d => {
                &[K::FlatEndMill, K::BullNoseEndMill]
            }
            StrategyChoice::Slot => &[K::SlotMill, K::FlatEndMill, K::BullNoseEndMill],
            StrategyChoice::Chamfer => &[K::ChamferMill, K::CounterSink, K::SpotDrill],
            StrategyChoice::Drill => &[K::Drill, K::SpotDrill, K::CenterDrill, K::Tap, K::Reamer, K::CounterBore, K::CounterSink, K::BoringBar],
            StrategyChoice::ThreadMill => &[K::ThreadMill],
            StrategyChoice::Bore => &[K::FlatEndMill, K::BullNoseEndMill],
            StrategyChoice::Trace => &[K::FlatEndMill, K::BallEndMill, K::BullNoseEndMill, K::ChamferMill, K::SpotDrill],
            StrategyChoice::Engrave => &[K::SpotDrill, K::ChamferMill, K::BallEndMill],
            StrategyChoice::Parallel | StrategyChoice::SteepShallow => &[K::BallEndMill, K::BullNoseEndMill],
        };
        kinds.contains(&tool.kind)
    }

    /// Whether the strategy follows the part's 3D faces (tolerance, boundary, surface groups).
    pub(crate) fn is_3d(self) -> bool {
        matches!(self, StrategyChoice::Adaptive3d | StrategyChoice::Parallel | StrategyChoice::SteepShallow)
    }

    /// The tolerance a new operation starts at (mm): George's roughing or finishing one.
    fn tolerance(self) -> f64 {
        if self == StrategyChoice::Adaptive3d { rough_tolerance() } else { finish_tolerance() }
    }

    /// The program's word for the strategy, as the shop's table is asked for it; `None` for the
    /// types the table does not cover (a probe, engraving).
    pub(crate) fn model_word(self) -> Option<&'static str> {
        Some(match self {
            StrategyChoice::Probe | StrategyChoice::ProbeGeometry | StrategyChoice::Engrave => return None,
            StrategyChoice::Face => "face",
            StrategyChoice::Contour => "contour2d",
            StrategyChoice::Pocket => "pocket2d",
            StrategyChoice::Drill => "drill",
            StrategyChoice::Slot => "slot",
            StrategyChoice::Chamfer => "chamfer2d",
            StrategyChoice::Adaptive => "adaptive2d",
            StrategyChoice::ThreadMill => "thread_mill",
            StrategyChoice::Bore => "bore",
            StrategyChoice::Trace => "trace",
            StrategyChoice::Adaptive3d => "adaptive3d",
            StrategyChoice::Parallel => "parallel3d",
            StrategyChoice::SteepShallow => "steep_shallow3d",
        })
    }

    /// The type of a saved operation, if it has one with a form.
    pub(crate) fn of_kind(kind: &OperationKind) -> Option<StrategyChoice> {
        match kind {
            OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => StrategyChoice::of(s),
            OperationKind::MultiAxis(_) => None,
        }
    }

    fn of(s: &Strategy) -> Option<StrategyChoice> {
        Some(match s {
            Strategy::Face { .. } => StrategyChoice::Face,
            Strategy::Contour2d { .. } => StrategyChoice::Contour,
            Strategy::Pocket2d { .. } => StrategyChoice::Pocket,
            Strategy::Drill { .. } => StrategyChoice::Drill,
            Strategy::Slot { .. } => StrategyChoice::Slot,
            Strategy::Chamfer2d { .. } => StrategyChoice::Chamfer,
            Strategy::Engrave(_) => StrategyChoice::Engrave,
            Strategy::Adaptive2d { .. } => StrategyChoice::Adaptive,
            Strategy::ThreadMill { .. } => StrategyChoice::ThreadMill,
            Strategy::Bore { .. } => StrategyChoice::Bore,
            Strategy::Trace { .. } => StrategyChoice::Trace,
            Strategy::Probe(p) if p.update == ProbeUpdate::WorkOffset => StrategyChoice::Probe,
            Strategy::Probe(_) => StrategyChoice::ProbeGeometry,
            Strategy::Adaptive3d { .. } => StrategyChoice::Adaptive3d,
            Strategy::Parallel3d { .. } => StrategyChoice::Parallel,
            Strategy::SteepShallow3d { .. } => StrategyChoice::SteepShallow,
            _ => return None,
        })
    }
}

/// The kind of design geometry a strategy takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Geometry {
    None,
    /// Model edges (a contour, a slot's centreline, edges to chamfer).
    Edges,
    /// Flat faces: pocket floors.
    Floors,
    /// Holes, named by their round wall face.
    Holes,
    /// At most one flat face, which gives its height (engraved text); none is needed.
    Surface,
    /// Any faces, at any slope (3D): none picked means every face of the part.
    Surfaces,
}

/// Steep and Shallow's settings the form keeps as read (see [`OperationForm::steep_extras`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SteepExtras {
    pub cusp: Option<f64>,
    pub overlap: Option<f64>,
    pub shallow_angle: Option<f64>,
    pub edge_band: f64,
}

/// A surface group as the form edits it: its role (index into [`ROLES`]), its faces, and the
/// role's lengths as typed (`Avoid`: clearance; `Cut`: radial and axial stock; `Ride`: offset,
/// the second unused).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupForm {
    pub role: usize,
    pub faces: Vec<String>,
    pub first: String,
    pub second: String,
    /// What the form put in the two boxes itself; `None` for a saved or typed one.
    pub filled: [Option<String>; 2],
}

impl GroupForm {
    /// A new group: avoided, by no more than touching until a clearance is typed.
    pub(crate) fn new(zero: &str) -> GroupForm {
        let text = zero.to_string();
        GroupForm { role: 0, faces: Vec::new(), first: text.clone(), second: text.clone(), filled: [Some(text.clone()), Some(text)] }
    }

    /// What its role starts with: `cut_stock` (walls, floors) for `Cut`, else `zero`.
    fn starts<'a>(role: usize, cut_stock: [&'a str; 2], zero: &'a str) -> [&'a str; 2] {
        if ROLES.get(role) == Some(&"cut") { cut_stock } else { [zero; 2] }
    }

    /// Keep the boxes nobody typed in at what the role starts with, so the group follows the
    /// operation's own stock to leave, its type and its tool: a finishing type leaves none of the
    /// roughing stock on the group's faces, and stock never turns into a clearance.
    pub(crate) fn follow(&mut self, cut_stock: [&str; 2], zero: &str) {
        let now = Self::starts(self.role, cut_stock, zero);
        for (i, text) in [&mut self.first, &mut self.second].into_iter().enumerate() {
            refill(text, &mut self.filled[i], now[i].to_string());
        }
    }

    /// Go from the role `old` to the one now chosen: a box that is empty, or still holds what the
    /// old role started with, follows from here on.
    pub(crate) fn role_changed(&mut self, old: usize, cut_stock: [&str; 2], zero: &str) {
        let was = Self::starts(old, cut_stock, zero);
        for (i, text) in [&self.first, &self.second].into_iter().enumerate() {
            if text.trim().is_empty() || text == was[i] {
                self.filled[i] = Some(text.clone());
            }
        }
        self.follow(cut_stock, zero);
    }
}

/// The probe types, in the Type list's order: the shop's, most used first (the model's order).
pub(crate) const PROBE_KINDS: &[ProbeKind] = &[
    ProbeKind::SurfaceZ,
    // The shop finds a part by its outside corner (Post thread, 2026-12-08), so it is near the top.
    ProbeKind::CornerExternal,
    ProbeKind::RectBoss,
    ProbeKind::WebX,
    ProbeKind::WebY,
    ProbeKind::AngleX,
    ProbeKind::SurfaceX,
    ProbeKind::SurfaceY,
    ProbeKind::Bore,
    ProbeKind::AngleY,
    ProbeKind::Boss,
    ProbeKind::PocketX,
    ProbeKind::PocketY,
    ProbeKind::RectPocket,
    ProbeKind::CornerInternal,
];

/// The types a whole stock is measured as with nothing picked, `round` for a round one.
fn whole_stock_kinds(round: bool) -> &'static [ProbeKind] {
    if round { &[ProbeKind::SurfaceZ, ProbeKind::Boss] } else { &[ProbeKind::SurfaceZ, ProbeKind::RectBoss, ProbeKind::WebX, ProbeKind::WebY] }
}

/// The picks that measure a top and the middle of what is under it in one toolpath.
pub(crate) enum TopAndCenter {
    Stock(Vec<solidcraft_engine::doc::manufacture::model::ZeroPick>),
    /// The top, then the walls round it.
    Part(Vec<String>),
}

/// What Probe Geometry starts on: a bore (index into [`PROBE_KINDS`]).
const SIZE_KIND: usize = 8;

/// The probe form's print choices, in the order shown (the manual's W: none, W1., W2.).
const PROBE_PRINTS: &[solidcraft_engine::doc::manufacture::model::ProbePrint] = &[
    solidcraft_engine::doc::manufacture::model::ProbePrint::Off,
    solidcraft_engine::doc::manufacture::model::ProbePrint::NextFeature,
    solidcraft_engine::doc::manufacture::model::ProbePrint::NextComponent,
];

/// The surface groups' roles, in the Role list's order.
const ROLES: [&str; 3] = ["avoid", "cut", "ride"];
/// Where steep starts for a new Steep and Shallow operation, from flat (George, 2026-12-06).
const STEEP_SLOPE: &str = "30 deg";
/// A 3D finishing pass's directions, in the list's order.
const CUT_DIRECTIONS: [CutDirection; 3] = [CutDirection::Climb, CutDirection::Conventional, CutDirection::Both];
/// A bore's directions, in the list's order: it cuts one way round (Both is refused).
const BORE_DIRECTIONS: [CutDirection; 2] = [CutDirection::Climb, CutDirection::Conventional];

/// The drilling cycles, in the Cycle list's order.
const CYCLES: [&str; 5] = ["drill", "peck", "chip_break", "tap", "bore"];
/// The cutter compensation choices, in the list's order. A chamfer isn't offered the last (its
/// tool runs closer to the edge than its radius, so the control can't work the path out).
const COMPENSATIONS: [Compensation; 4] = [Compensation::Computer, Compensation::Wear, Compensation::InverseWear, Compensation::Control];
/// The coolant choices, in the Coolant list's order.
const COOLANTS: [Coolant; 5] = [Coolant::Off, Coolant::Flood, Coolant::Mist, Coolant::ThroughTool, Coolant::Air];
/// What 2D adaptive does where a cut would bite harder than its load, in the list's order.
const HEAVY_BITES: [HeavyBite; 2] = [HeavyBite::SlowFeed, HeavyBite::EvenBite];
/// A thread's hands and a thread mill's directions, in their lists' order.
const HANDS: [ThreadHand; 2] = [ThreadHand::Right, ThreadHand::Left];
const DIRECTIONS: [ThreadDirection; 2] = [ThreadDirection::Climb, ThreadDirection::Conventional];
/// 2D adaptive's radial load as a share of the tool's diameter, where the tool's preset gives no
/// stepover (the integrator's pick, 2026-12-05).
const ADAPTIVE_LOAD: f64 = 0.1;

/// A bore's pitch when none is typed: 10% of the tool's diameter a turn, the bore strategy's own
/// default (cam-toolpath `bore::default_pitch`).
const BORE_PITCH_SHARE: f64 = 0.1;

/// The contour sides, in the Side list's order.
const SIDES: [Side; 3] = [Side::Outside, Side::Inside, Side::On];

/// The finishing stepover a new contour starts with, mm (0.010 in, what the shop's adaptive
/// roughing leaves on a wall).
const FINISH_STEPOVER: f64 = 0.254;

/// Clearance and retract heights above the top, mm, when nothing else gives them.
const CLEARANCE_ABOVE: f64 = 10.0;
const RETRACT_ABOVE: f64 = 5.0;
/// The same in an inch design, round in inches: 0.4 in and 0.2 in (George, 2026-12-07).
const CLEARANCE_ABOVE_INCH: f64 = 0.4 * 25.4;
const RETRACT_ABOVE_INCH: f64 = 0.2 * 25.4;

/// How far above the top a new operation's clearance and retract heights start, mm: the shop's
/// values when it has a file, else round numbers in the design's unit.
fn above_for(doc: &Document, shop: Option<&ShopDefaults>) -> (f64, f64) {
    if let Some(d) = shop {
        return (d.clearance_above, d.retract_above);
    }
    above(doc)
}

/// The built-in heights above the top, mm: round numbers in the design's unit.
fn above(doc: &Document) -> (f64, f64) {
    if length_input::unit(doc) == "in" { (CLEARANCE_ABOVE_INCH, RETRACT_ABOVE_INCH) } else { (CLEARANCE_ABOVE, RETRACT_ABOVE) }
}

/// George's engraving defaults (his Fusion add-in Engrave Text (G47), 2026-12-04), mm and mm/min:
/// 0.125 in letters, 0.005 in deep, the R plane 0.1 in above the face, F15 and E10 in/min.
const ENGRAVE_HEIGHT: f64 = 3.175;
const ENGRAVE_DEPTH: f64 = 0.127;
const ENGRAVE_CLEARANCE: f64 = 2.54;
const ENGRAVE_FEED: f64 = 381.0;
const ENGRAVE_PLUNGE: f64 = 254.0;
/// Past these the form asks again before saving (his add-in's warnings): deeper than 0.03 in, or
/// letters taller than 1 in.
const ENGRAVE_DEEP: f64 = 0.762;
const ENGRAVE_TALL: f64 = 25.4;
/// Serial number digits offered by default.
const ENGRAVE_DIGITS: u8 = 4;

/// The separator between a body's name and a face or edge name in a geometry reference.
const REF_SEPARATOR: &str = "::";

/// A geometry reference as the program stores it: `<body>::<name>`, split at the last `::`
/// (persistent names never contain one, body names may). A bare name names no body.
// The toolpath commands own the shared copy (`cmd::manufacture_toolpath`); this one has the
// same signature until that lands.
pub(crate) fn parse_geometry_ref(s: &str) -> (Option<&str>, &str) {
    match s.rfind(REF_SEPARATOR) {
        Some(at) => (Some(&s[..at]), &s[at + REF_SEPARATOR.len()..]),
        None => (None, s),
    }
}

/// The reference to `name` on the body called `body`.
pub(crate) fn format_geometry_ref(body: &str, name: &str) -> String {
    format!("{body}{REF_SEPARATOR}{name}")
}

/// The form's state: text fields as typed, in the design's unit.
#[derive(Clone, Debug)]
pub struct OperationForm {
    /// The shop's starting values (`shop-defaults.json`, Preferences > Manufacture) a new
    /// operation was seeded from; `None`: the shop has no file, so the built-in values. Only new
    /// values come from it: what the form sends is always the numbers it shows.
    pub(crate) shop: Option<ShopDefaults>,
    /// The More fold was opened once because a row in it is not at the shop default.
    pub(crate) more_opened: bool,
    /// The operation types are shown to pick from, in place of the boxes.
    pub(crate) choosing: Choosing,
    pub(crate) find_type: String,
    /// The view last scrolled to its top.
    pub(crate) at_top: Option<(StrategyChoice, Choosing)>,
    /// Surface speed and chip load, worked out from the speed and feed.
    pub(crate) links: SpeedLinks,
    /// The setup's machine's library tools (`cam.tools.library`), read once for each folder and
    /// library name (it reads the shared drive), so the tool list can offer them under the job's.
    pub(crate) library: Option<(String, Vec<Value>)>,
    /// The setup the operation is (or goes) in.
    pub setup: String,
    /// The operation being edited; `None` makes a new one.
    pub editing: Option<String>,
    /// The operation's kind when it has no form here (a 3D or multi-axis strategy): kept as it
    /// is, and only the name, tool, speeds and feeds are edited.
    pub kept_kind: Option<OperationKind>,
    /// Tool orientation: 0 the setup's WCS, 1 a work plane from a picked face.
    pub orientation: usize,
    /// A 3+2 operation's work plane (origin, X, Z in the WCS), kept around the strategy the form
    /// edits. `None` with `orientation` 1 until a face is picked.
    pub work_plane: Option<Plane>,
    /// The face the work plane was made from (none for a saved plane read back).
    pub plane_face: Option<String>,
    /// The edge X runs along (else X comes from the WCS).
    pub plane_x_edge: Option<String>,
    pub plane_flip: bool,
    /// What `cam.work_plane` said of the plane: the rotary positions, or what it did not check.
    pub plane_info: Option<String>,
    /// The setup's machine can't turn the part to the plane: `plane_info` says why, in red. The
    /// plane is kept all the same (George's go-through rule, 2026-12-08); Post leaves the
    /// operation out with a red warning if the machine still can't.
    pub plane_out_of_reach: bool,
    /// Why the last face or edge pick for the plane did not go through.
    pub plane_note: Option<String>,
    /// Where the next click in the view goes.
    pub pick_into: PickInto,
    /// Edge clicks take the edge alone, as Alt-click does: for PCs whose window manager keeps Alt.
    pub single_edges: bool,
    /// The smallest and largest hole diameter Pick holes in range takes, as typed.
    pub hole_from: String,
    pub hole_to: String,
    /// The colour last picked from the By colour row, and whether clicks in the view take only
    /// faces of it (pick by colour, George 2026-12-07).
    pub colour: Option<[u8; 3]>,
    pub colour_only: bool,
    /// The part's faces by colour, built again only when the model, the setup's bodies or the
    /// paint change: a mold can have thousands of faces (Bench Ben).
    pub(crate) colour_cache: ColourCache,
    /// The pick list as rows (a whole loop is one row), and the picks lit on the model.
    pub(crate) shown: Shown,
    /// The pick list row the pointer is on: only its picks are lit then.
    pub(crate) hover_row: Option<usize>,
    /// What a click on the model under the pointer would add, lit before the click (George,
    /// 2026-12-19: picking must be clear), and what it was worked out for.
    pub(crate) hover_pick: (String, Vec<Sel>),
    /// What the pointer is over is picked already: a click takes it out, so it shows unlit.
    pub(crate) hover_out: bool,
    /// The face or edge the pointer is on, whether it is picked, and whether a click changed that
    /// since the pointer came onto it ([`preview_hover`]).
    pub(crate) hover_on: Option<HoverOn>,
    /// Where the form and the hole size boxes were last drawn: Enter acts only on the form's own
    /// fields (Bench Ben), and in a hole size box it picks the holes rather than saving.
    pub(crate) area: Option<egui::Rect>,
    pub(crate) hole_boxes: Option<egui::Rect>,
    /// A new drilling's holes picked for its tool (George, 2026-12-07): the tool they were picked
    /// for, and whether the list is still that pick (a hand pick stops the next tool replacing it).
    pub(crate) auto_holes_for: Option<String>,
    pub(crate) auto_holes: bool,
    /// The slope from the tool axis (radians) of the modelled chamfer last picked, so the form
    /// can warn, apart from its other notes, while the chosen chamfer mill's side is at another
    /// angle (Ben, #237).
    pub(crate) modelled_chamfer_angle: Option<f64>,
    /// The widget that had the keyboard as the last frame ended: a box drawn before the form
    /// gives the keyboard up as it takes Enter, so this frame's focus can't tell.
    pub(crate) focus: Option<egui::Id>,
    /// Each picked hole's diameter, mm, as `cam.geometry.measure` last answered.
    pub(crate) diameters: Vec<(String, f64)>,
    /// Top, bottom and diameter of each picked round wall (mm); empty when one of the picks is
    /// not a wall, so its heights are only known once the toolpath is made.
    pub(crate) walls: Vec<[f64; 3]>,
    pub strategy: StrategyChoice,
    pub name: String,
    /// The tool's id in the program's tool list ("" for none chosen).
    pub tool: String,
    pub spindle_rpm: String,
    pub cutting_feed: String,
    pub plunge_feed: String,
    pub coolant: usize,
    /// The place in [`COMPENSATIONS`]; Computer unless the programmer asks for G41/G42.
    pub compensation: usize,
    /// The picked geometry, as references.
    pub geometry: Vec<String>,
    pub top: String,
    pub bottom: String,
    /// The picks' own bottoms, as last measured.
    pub(crate) bottoms: Option<PickedBottoms>,
    /// The top as last measured, as its box shows it.
    measured_top: Option<String>,
    /// The part's bottom as last measured: a cleared bottom goes back to it with nothing picked.
    part_bottom: Option<String>,
    pub stepdown: String,
    pub stepover: String,
    pub radial_stock: String,
    pub axial_stock: String,
    pub clearance: String,
    pub retract: String,
    /// Ramp into the cut (else plunge), at this angle.
    pub ramp: bool,
    pub ramp_angle: String,
    pub lead_radius: String,
    pub side: usize,
    pub cycle: usize,
    pub peck: String,
    pub dwell: String,
    pub rigid: bool,
    /// Contour: roughing passes at every depth (`stepover` apart), finishing passes at the final
    /// depth, and the finishing stepover (a length).
    pub rough_passes: String,
    pub finish_passes: String,
    pub finish_stepover: String,
    /// 3D finishing: the scallop (cusp) height the stepover leaves, and the one the steep part's
    /// stepdown leaves on a wall, each linked to its spacing (George, 2026-12-09). Whichever of
    /// the pair was typed last leads; the other follows it, and the tool's round end.
    pub cusp: String,
    pub cusp_typed: bool,
    pub wall_cusp: String,
    pub wall_cusp_typed: bool,
    /// Drill: chamfer each hole's top edge with a pointed tool (George, 2026-12-07), sized by
    /// its width (0) or its diameter at the top face (1).
    pub hole_chamfer: bool,
    pub hole_chamfer_by: usize,
    pub hole_chamfer_size: String,
    /// Drilling: the R plane above each hole's top; `None` in the saved operation shows the
    /// built-in one and is saved as it was while the box still says so.
    pub drill_feed_height: String,
    pub(crate) drill_feed_height_unset: bool,
    /// Drilling: how deep a through hole goes (0 the hole's own depth, 1 the stock's bottom),
    /// then the point and this much past it.
    pub drill_depth: usize,
    /// The flat face a saved drilling goes down to; kept as it was read until another depth is picked.
    pub drill_bottom_face: Option<String>,
    pub tip_through: bool,
    pub break_through: String,
    pub chamfer_width: String,
    /// The Width (mm) of a 2D chamfer saved before Width meant the extra past a modelled chamfer
    /// (2026-12-22): saved with the same length, however typed, it keeps that meaning (cut as
    /// before, red until checked); a new Width, or a modelled chamfer picked, gives the new one.
    pub(crate) chamfer_width_saved_old: Option<f64>,
    /// The leads a 2D chamfer being edited was saved with (`Some(None)`: none, straight down beside
    /// the edge); `None` for a new one, which leads on and off by its tool's size.
    pub(crate) chamfer_leads: Option<Option<Leads>>,
    pub tip_offset: String,
    /// 2D chamfer: chamfer or round, and the stepped cut's cusp (mm), carried as read until the
    /// form shows them (Fern).
    pub chamfer_profile: EdgeProfile,
    pub chamfer_cusp: f64,
    /// Face: the passes' run past the stock and the arcs at their ends, as the operation holds
    /// them (`None`: worked out from the tool), and the diameter of the tool they were for.
    pub face_ends: Option<FaceEnds>,
    face_ends_tool: f64,
    /// Bore: the helix's drop a turn (blank = 10% of the tool's diameter), the turns at full
    /// size, and Climb or Conventional ([`BORE_DIRECTIONS`]).
    pub bore_pitch: String,
    pub bore_finish: String,
    /// A round hole's number of passes counted in from the wall, or the word All (or blank): as
    /// many as clear the hole.
    pub bore_passes: String,
    /// What clearing the picked holes takes, read again when the model or the form's values
    /// change ([`refresh_bore_count`]).
    pub(crate) bore_count: WorkedOut<BorePasses>,
    /// How deep a drill goes below the top of its holes, mm: the shallowest and the deepest
    /// ([`refresh_drill_deep`]).
    pub(crate) drill_deep: WorkedOut<(f64, f64)>,
    /// How the tool goes with the picked walls, and the tabs a contour round them starts with
    /// ([`refresh_tool_fit`]).
    pub(crate) tool_fit: PartRead<PicksRead>,
    /// The levels of the fixture faces its heights are measured from.
    pub(crate) fixture_faces: PartRead<Vec<(HeightFrom, f64)>>,
    pub bore_direction: usize,
    /// Trace: how far below the curves the tip runs, and a chamfer along them (its width in
    /// `chamfer_width`; the tip offset stays 0, the strategy takes no other).
    pub axial_offset: String,
    pub trace_chamfer: bool,
    /// A contour's holding tabs.
    pub contour_tabs: crate::manufacture_contour_tabs::TabRows,
    /// A contour's picked start (design coordinates, mm), carried as the operation has it until
    /// the form has its pick button.
    pub contour_entry: Option<[f64; 3]>,
    /// Contour and chamfer: cut only the picked edges as open chains (Theo's `open_chain`, Verify Vera's
    /// ruling 2026-12-20): ticked by itself while the picks don't close into loops, until it is
    /// ticked or unticked by hand or read from a saved operation ([`OperationForm::open_chain_set`]).
    pub contour_open_chain: bool,
    /// Whether the Open chain box was set by hand or came with a saved operation, so the picks no
    /// longer tick it.
    pub open_chain_set: bool,
    /// The closed-chain side (outside, inside, on) the person had before the box was ticked, put
    /// back when it is unticked (Verify Vera on #586).
    pub closed_side: Option<(usize, BTreeMap<String, usize>)>,
    /// The picks of a contour's loops on another side than [`Self::side`].
    pub(crate) sides: BTreeMap<String, usize>,
    /// The picks whose loop has its side: a loop picked later finds its own from its wall.
    sided: BTreeSet<String>,
    /// The picks of loops whose wall can't be read, so their side is a guess.
    unread_sides: BTreeSet<String>,
    /// Whether a person chose a side, or the toolpath was saved with one.
    pub(crate) side_set: bool,
    /// Rest machining on a pocket: kept as the operation has it (no control for it yet).
    pub rest: bool,
    /// 3D Adaptive's rest roughing: on for a new operation (the shop rest-roughs almost every
    /// 3D job), kept as the operation has it (no control for it yet).
    pub rest_3d: bool,
    /// 3D Adaptive: step up between levels by at most `fine_stepdown`, and a level at each flat.
    pub step_up: bool,
    pub fine_stepdown: String,
    pub flats: bool,
    /// Parallel, Steep and Shallow, 3D Adaptive: pass over holes the stock still fills.
    pub cover_undrilled: bool,
    /// The same three: ride over openings in the part's top no wider than `cap_width`.
    pub cap_holes: bool,
    pub cap_width: String,
    /// Engrave a serial number the control counts (else the text).
    pub serial: bool,
    pub text: String,
    pub digits: String,
    /// Start of the text (lower left of the first letter on its baseline), WCS X and Y.
    pub start_x: String,
    pub start_y: String,
    /// The face's Z, where no face is picked.
    pub engrave_top: String,
    pub letter_height: String,
    pub depth: String,
    pub angle: String,
    /// The R plane above the face.
    pub engrave_clearance: String,
    pub sharp_corners: bool,
    /// 2D adaptive: the radial width each cut takes, and what to do where it would bite more
    /// (index into [`HEAVY_BITES`]). `from_outside` is kept as saved: the strategy does not cut
    /// it yet, so the form does not offer it.
    pub optimal_load: String,
    pub heavy_bite: usize,
    pub from_outside: bool,
    /// 2D adaptive's feed when not cutting, in the design's unit per minute.
    pub free_feed: String,
    /// Whether `free_feed` was typed (or is the shop's default); else it follows the cutting feed.
    pub free_feed_typed: bool,
    /// Thread milling: a hole's thread (else a shaft's), the series the size list shows, the
    /// thread's designation (empty: the numbers below are typed), and the numbers. An empty
    /// optional box is left to the thread or the hole.
    pub internal: bool,
    pub thread_series: usize,
    pub thread: String,
    pub pitch: String,
    pub major: String,
    pub thread_depth: String,
    pub thread_top: String,
    pub thread_bottom: String,
    pub hand: usize,
    pub starts: String,
    pub teeth_per_step: String,
    pub radial_passes: String,
    pub spring_pass: bool,
    pub direction: usize,
    /// Where a thread mill's cutting feed is measured, kept as it was read until it has a row.
    pub thread_feed_at: ThreadFeed,
    /// 3D: how far the path may stand from the exact one, the finishing direction (index into
    /// [`CUT_DIRECTIONS`]), Parallel's angle, Steep and Shallow's slope (George's 30° from
    /// flat for a new operation).
    pub tolerance: String,
    pub cut_direction: usize,
    pub parallel_angle: String,
    pub slope: String,
    /// Steep and Shallow's settings the form has no rows for yet (cusp, overlap, shallow pass
    /// angle, edge band), kept as read so a save leaves them as they were.
    pub steep_extras: SteepExtras,
    /// Where the tool's centre may go: 0 the stock outline, 1 the silhouette of
    /// `boundary_faces`, 2 the part's outline plus a tool width, 3 a drawn region read back
    /// (kept as saved; the form draws none yet).
    pub boundary: usize,
    pub boundary_faces: Vec<String>,
    pub boundary_region: Option<Vec<Vec<[f64; 2]>>>,
    /// The box, circle, chain or sketch a saved toolpath is held in (choice 3), kept as saved.
    pub boundary_picks: Option<Boundary3d>,
    /// What a drawn boundary holds: the tool's center, or where it touches the part.
    pub boundary_by: BoundaryBy,
    /// The slopes a 3D finish cuts, from flat.
    pub slope_from: String,
    pub slope_to: String,
    /// Steep and Shallow: how the passes over the shallow areas run.
    pub shallow_passes: ShallowPasses,
    /// Steep and Shallow: spiral down the steep walls.
    pub spiral: bool,
    pub groups: Vec<GroupForm>,
    /// Probing: the type (index into [`PROBE_KINDS`]), the overtravel and clearance (lengths)
    /// and the feed (per minute, as the other feeds).
    pub probe_kind: usize,
    /// What the picks last set `probe_kind` to ([`OperationForm::measure_by`]), and the part's faces
    /// it was last set or read for ([`measure_what_was_picked`]).
    probe_kind_picked: Option<usize>,
    pub(crate) probe_kind_for: Vec<String>,
    /// What those faces are to a probe, and the faces it was read for: the types they can be measured
    /// as ([`Self::kinds_offered`]). `None`: not read yet.
    pub(crate) probe_faces: Option<(Vec<String>, Option<ProbeFaces>)>,
    /// A top of the part picked by itself, and the walls that stand round it, for Top and center.
    pub(crate) probe_round_top: Option<(String, Vec<String>)>,
    pub overtravel: String,
    pub probe_feed: String,
    pub probe_clearance: String,
    /// How far the ball's tip goes below the top of the walls measured: worked out, or what the
    /// box says. The box holds the last depth typed, or the default for the probe picked.
    pub probe_depth_typed: bool,
    pub probe_depth: String,
    /// How deep its toolpath goes while the depth is worked out, mm: what Typed starts at.
    pub probe_depth_made: Option<f64>,
    /// What the probe touches: the part, or the stock and the fixtures
    /// (`manufacture_probe_pick`), whose faces are not in `geometry`. Probe Geometry measures what
    /// a tool cut, so it stays on the part.
    pub probe_on: crate::manufacture_probe_pick::ProbePicks,
    /// The click in the view a height being picked waits on.
    pub height_click: crate::manufacture_height_pick::HeightClick,
    /// Probe Geometry: whether the measurement corrects the tool that cut the feature (else it
    /// only checks the size), that tool (never a probe; empty until one is known), the null band
    /// and the most it may be corrected by (lengths on the whole size).
    pub probe_corrects: bool,
    pub probe_update_tool: String,
    pub probe_null_band: String,
    pub probe_limit: String,
    /// Probe Geometry: how far the whole size may be out when it is only checked, and the stock
    /// still on each measured wall (lengths).
    pub probe_size_tolerance: String,
    pub probe_stock_left: String,
    /// What the form itself put in for those two, so a value the person gives stays: the tool is
    /// still the form's pick, and the stock text it filled in with the tool it was read from
    /// (`None` while only checking).
    probe_tool_offered: bool,
    probe_stock_filled: (Option<String>, String),
    /// An angle probing's settings (P9843), kept as the operation has them until the form shows
    /// them, so an edit never drops them.
    pub probe_angle: AngleSettings,
    /// Whether each measuring cycle prints its result (the manual's W): the "Print result" row,
    /// Off on a new operation.
    pub probe_print: solidcraft_engine::doc::manufacture::model::ProbePrint,
    /// The saved operation's passes, when editing: what the form does not show (a helical
    /// entry's diameter) is kept from them as it was. The engraving form shows every field, so
    /// a field added to `Engrave` is a compile error in [`OperationForm::kind`], never dropped.
    pub saved_passes: Option<Passes>,
    /// The operation being edited, as it was saved: what [`keep_saved`] goes by.
    pub as_saved: Option<AsSaved>,
    /// While the text's box is dragged in the view: where in the box it was grabbed (WCS X and
    /// Y from the start).
    pub drag_grab: Option<[f64; 2]>,
    /// The warning Save gave last; a second Save with the same values keeps them.
    pub ask_again: Option<String>,
    /// The red line this form's own Save put up: it goes when what it asks for is there.
    pub(crate) refused: Option<String>,
    /// What Save was pressed on while the heights over the vise were being read.
    save_waits: Option<PressedOn>,
    /// Whether the heights were filled from the geometry once (a new form does it on its first
    /// draw).
    pub measured: bool,
    /// Why the last Use Selection or OK did not go through.
    pub note: Option<String>,
    /// The name the form last filled in by itself, and the tool and type it was made for: while
    /// the name box still holds it, a new tool or type names the operation again; once typed
    /// over, the name is the person's and stays.
    pub auto_name: String,
    pub named_for: Option<(String, StrategyChoice, Option<&'static str>)>,
    /// The heights as the form last filled them itself. Measuring again (a pick added or taken
    /// out, a new type or plane) refills only a height still holding that value: one the person
    /// typed stays (Ben, 2026-12-06).
    pub filled: Filled,
    /// What the shop's speeds and feeds table gives for this tool, material and type.
    pub(crate) shop_feeds: crate::manufacture_shop_feeds::Held,
    /// What stands highest over the operation: its clearance and retract go over it.
    pub(crate) clear: crate::manufacture_clear_heights::Held,
    /// What each height is measured from, when it is neither typed nor filled in.
    pub(crate) heights_from: crate::manufacture_height_from::HeightsFrom,
    /// The speeds, feeds and cuts as the form last filled them itself, in [`ShopField::ALL`]'s
    /// order; `None` for a box it never filled. One still holding that text follows the table.
    pub(crate) shop_filled: [Option<String>; 5],
    /// Opened as a drill, which has no row for the cutting feed it was saved with.
    cutting_feed_unseen: bool,
    /// An operation opened as it was saved, its tool and type not changed yet: its numbers stay
    /// as they are, even one the table gave and would give differently now.
    pub(crate) shop_as_saved: bool,
    /// What the feed boxes were at which speed, for [`OperationForm::follow_speed`].
    speed_base: Option<SpeedBase>,
    /// The exact values behind the rounded boxes, in the order of [`SpeedBox`].
    exact: [Option<ExactSpeed>; 5],
}

/// The feeds as the form filled them and the speed they go with, so a typed speed moves them
/// from the same start each time and never from a rounded step on the way.
#[derive(Clone, Debug)]
struct SpeedBase {
    rpm: f64,
    /// Each feed: its value at `rpm`, and the text it was last shown as.
    feeds: [Option<(f64, String)>; 2],
}

/// The feed boxes a typed speed moves.
const FEEDS: [ShopField; 2] = [ShopField::CuttingFeed, ShopField::PlungeFeed];

/// The heights and stock to leave the form filled in by itself, as text; `None` for one it never
/// filled (an edited operation's saved values are the person's).
#[derive(Clone, Debug, Default)]
pub struct Filled {
    pub top: Option<String>,
    pub bottom: Option<String>,
    pub clearance: Option<String>,
    pub retract: Option<String>,
    pub engrave_top: Option<String>,
    /// Wall and floor stock, of a new operation only.
    pub radial_stock: Option<String>,
    pub axial_stock: Option<String>,
    /// The boxes [`OperationForm::drive_defaults`] keeps filled, as it last filled them.
    pub stepdown: Option<String>,
    pub bore_pitch: Option<String>,
    pub hole_from: Option<String>,
    pub hole_to: Option<String>,
    pub cap_width: Option<String>,
    /// A thread mill's: shown in the boxes, saved as automatic while they still hold them.
    pub pitch: Option<String>,
    pub major: Option<String>,
    pub thread_depth: Option<String>,
    pub thread_top: Option<String>,
    pub thread_bottom: Option<String>,
    pub teeth_per_step: Option<String>,
}

/// The widest opening a new 3D Adaptive rides over once ticked, as a share of its tool's diameter: any
/// wider and the tool has room to rough it.
const CAP_TOOLS: f64 = 2.0;
/// The same for a 3D finish (mm, 1 in).
const FINISH_CAP: f64 = 25.4;

/// The boxes that follow a source as they stood before the rows were drawn
/// ([`OperationForm::keep_typed`]).
struct Followers {
    of: (String, StrategyChoice),
    held: [Option<String>; 22],
}

/// The bottoms of a form's picks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PickedBottoms {
    /// What the Bottom box shows for them: the depth, or that each hole goes to its own.
    shown: String,
    deepest: String,
}

/// Put `value` in `field` when the person has not typed over what the form put there last.
fn refill(field: &mut String, last: &mut Option<String>, value: String) {
    if last.as_deref() == Some(field.as_str()) {
        *field = value.clone();
        *last = Some(value);
    }
}

/// [`drive`] with a source that may have nothing to say: then a box the form filled goes blank, so
/// its hint says what it waits for.
fn drive_known(field: &mut String, last: &mut Option<String>, value: Option<String>, typing: bool) {
    match value {
        Some(value) => drive(field, last, value, typing),
        None if last.as_deref() == Some(field.as_str()) => {
            field.clear();
            *last = None;
        }
        None => {}
    }
}

/// The stock a new roughing operation leaves on walls and floors, as a share of its tool's
/// diameter. The shop's jobs leave .010, .020 and .008 in most often (survey, 2026-12-05); tying
/// that to the tool's size is our rule: .020 with a .500 cutter, .010 with a .250.
const ROUGH_LEAVES_OF_DIAMETER: f64 = 0.04;
/// The most a new roughing operation leaves by itself (mm, .020 in), however big its tool.
const ROUGH_LEAVES_MOST: f64 = 0.508;
/// The least (mm, .005 in): more than roughing's tolerance, .004 in.
const ROUGH_LEAVES_LEAST: f64 = 0.127;

/// What a new roughing operation leaves on walls and floors for the finishing one, for a tool of
/// this diameter, in mm (George, 2026-12-23: "rgh stratigies should already have stock to leave").
/// The nearest half thousandth of an inch, between [`ROUGH_LEAVES_LEAST`] and
/// [`ROUGH_LEAVES_MOST`]. A diameter that isn't finite or above 0 gives the most.
pub(crate) fn rough_leaves(diameter: f64) -> f64 {
    const STEP: f64 = 0.0127;
    if !(diameter.is_finite() && diameter > 0.0) {
        return ROUGH_LEAVES_MOST;
    }
    ((ROUGH_LEAVES_OF_DIAMETER * diameter / STEP).round() * STEP).clamp(ROUGH_LEAVES_LEAST, ROUGH_LEAVES_MOST)
}

/// Put `value` in `field` when the field is blank or still holds what the form put there last
/// (George, 2026-12-17: "Nothing should default to be blank"); a typed value stays. While someone
/// is `typing`, a blank field is left blank: it may be the one being typed in.
fn drive(field: &mut String, last: &mut Option<String>, value: String, typing: bool) {
    if (field.trim().is_empty() && !typing) || last.as_deref() == Some(field.as_str()) {
        field.clone_from(&value);
        *last = Some(value);
    }
}

/// The flute length of the job's tool `id`, mm; `None` where it has none on record.
fn flutes_of(doc: &Document, id: &str) -> Option<f64> {
    doc.manufacture.tool(id).map(|t| t.flute_length).filter(|f| *f > 0.0)
}

/// The setup's stock box, `(min z, max z)`, when it is a box or a cylinder.
fn stock_z(setup: &Setup) -> Option<(f64, f64)> {
    match setup.stock {
        Stock::Box { min, max, .. } => Some((min[2], max[2])),
        Stock::Cylinder { z_min, z_max, .. } | Stock::Tube { z_min, z_max, .. } => Some((z_min, z_max)),
        Stock::Body { .. } | Stock::FromSetup { .. } => None,
    }
}

fn program_of(program: &Value) -> Manufacture {
    serde_json::from_value(program.clone()).unwrap_or_default()
}

/// A feed (mm/min) as the number typed in its box: per minute in the design's unit, which the
/// row's label names, so the box holds no unit of its own (a length unit there read as a length).
/// A unit typed into the box still counts (`15 in` is 381 mm/min).
/// Shown to one decimal the way the shop reads a feed (George, 2026-12-07: "the rpms and
/// feedrates can be rounded"); a box left as shown still saves the exact value (see [`ExactSpeed`]).
pub(crate) fn mm_per_min(doc: &Document, v: f64) -> String {
    let unit = length_input::unit(doc);
    let scale = if unit == "in" { 25.4 } else { 1.0 };
    trim_number((v / scale * 10.0).round() / 10.0)
}

/// A spindle speed shown whole, the way the shop reads it; saved exact when left as shown.
pub(crate) fn shown_rpm(v: f64) -> String {
    trim_number(v.round())
}

/// The boxes shown rounder than they are saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpeedBox {
    Rpm,
    CuttingFeed,
    PlungeFeed,
    ProbeFeed,
    FreeFeed,
}

impl SpeedBox {
    fn of(field: ShopField) -> Option<SpeedBox> {
        match field {
            ShopField::Rpm => Some(SpeedBox::Rpm),
            ShopField::CuttingFeed => Some(SpeedBox::CuttingFeed),
            ShopField::PlungeFeed => Some(SpeedBox::PlungeFeed),
            ShopField::Stepdown | ShopField::Stepover => None,
        }
    }
}

/// What a Save that waits was pressed on: [`OperationForm::pressed_on`].
#[derive(Clone, Debug, PartialEq)]
struct PressedOn {
    /// What each box that follows a source holds, where a person typed it.
    typed: Vec<Option<String>>,
    call: Result<(&'static str, Value), String>,
}

/// The value behind a rounded speed or feed, for the box it was put in: a box whose text is still
/// what was shown saves it, so rounding is display only. Kept by the form for each box: two boxes,
/// or two forms, may round different values to the same text.
#[derive(Clone, Debug, PartialEq)]
struct ExactSpeed {
    unit: String,
    text: String,
    value: f64,
}

/// `text` read with `tool`'s sizes as words (`flute`, `dia`, ...: cam-library `tool_words`);
/// without a tool word it reads as any other typed value.
pub(crate) fn eval_with_tool(doc: &Document, tool: Option<&Tool>, text: &str, kind: ValueKind) -> solidcraft_engine::doc::Result<f64> {
    use solidcraft_engine::doc::expr;
    let Some(tool) = tool.filter(|_| solidcraft_cam_library::tool_words::names_tool(text)) else {
        return length_input::eval(doc, text, kind);
    };
    let words = solidcraft_cam_library::tool_words::values(tool);
    let unit = length_input::unit(doc);
    let defaults = expr::Defaults::for_unit(unit, expr::unit_info(unit).map_or(1.0, |(_, scale)| scale));
    let params = std::cell::OnceCell::new();
    expr::eval_with_defaults(
        text,
        &|n| match words.iter().find(|(w, _)| *w == n) {
            Some((_, mm)) => Ok(expr::Value::length(*mm)),
            None => params
                .get_or_init(|| doc.param_values().0)
                .get(n)
                .copied()
                .ok_or_else(|| solidcraft_engine::doc::DocError::Expr(format!("unknown parameter `{n}`"))),
        },
        defaults,
    )?
    .to_kind(kind)
}

impl OperationForm {
    /// How deep a through hole goes, picked in its row: another choice lets go of the saved face.
    fn pick_drill_depth(&mut self, depth: usize) {
        if depth != self.drill_depth {
            self.drill_depth = depth;
            self.drill_bottom_face = None;
        }
    }

    /// A new operation in `setup`: the strategy's defaults, the first tool, heights from the stock.
    pub(crate) fn new(doc: &Document, program: &Value, setup: &str, strategy: StrategyChoice) -> OperationForm {
        let p = program_of(program);
        let len = |mm: f64| length_input::shown(doc, mm);
        let (bottom, top) = p.setup(setup).and_then(stock_z).unwrap_or((0.0, 0.0));
        let mut form = OperationForm {
            shop: None,
            more_opened: false,
            choosing: Choosing::No,
            find_type: String::new(),
            at_top: None,
            links: SpeedLinks::default(),
            library: None,
            setup: setup.to_string(),
            editing: None,
            kept_kind: None,
            orientation: 0,
            work_plane: None,
            plane_face: None,
            plane_x_edge: None,
            plane_flip: false,
            plane_info: None,
            plane_out_of_reach: false,
            plane_note: None,
            pick_into: PickInto::Geometry,
            single_edges: false,
            hole_from: String::new(),
            hole_to: String::new(),
            colour: None,
            colour_only: false,
            colour_cache: ColourCache::default(),
            shown: Shown::default(),
            hover_row: None,
            hover_pick: (String::new(), Vec::new()),
            hover_out: false,
            hover_on: None,
            area: None,
            hole_boxes: None,
            auto_holes_for: None,
            auto_holes: false,
            modelled_chamfer_angle: None,
            focus: None,
            diameters: Vec::new(),
            walls: Vec::new(),
            strategy,
            name: String::new(),
            tool: String::new(),
            spindle_rpm: String::new(),
            cutting_feed: String::new(),
            plunge_feed: String::new(),
            coolant: 1,
            compensation: 0,
            geometry: Vec::new(),
            top: len(top),
            bottom: len(bottom),
            bottoms: None,
            measured_top: None,
            part_bottom: None,
            stepdown: len(1.0),
            stepover: len(1.0),
            radial_stock: len(0.0),
            axial_stock: len(0.0),
            clearance: len(top + above(doc).0),
            retract: len(top + above(doc).1),
            // Straight down by default; a ramp is a box the programmer ticks (George, 2026-12-08:
            // "please stop having ramp into cut the default on everything"). 3 deg when ticked.
            ramp: false,
            ramp_angle: "3 deg".into(),
            lead_radius: len(1.0),
            side: 0,
            cycle: 0,
            peck: len(1.0),
            dwell: "0".into(),
            rigid: true,
            rough_passes: "1".into(),
            finish_passes: "0".into(),
            finish_stepover: len(FINISH_STEPOVER),
            cusp: String::new(),
            cusp_typed: false,
            wall_cusp: String::new(),
            wall_cusp_typed: false,
            bore_pitch: String::new(),
            bore_finish: "1".into(),
            bore_passes: tr!("ui.cam_op_bore_passes_all").to_string(),
            bore_count: WorkedOut::default(),
            drill_deep: WorkedOut::default(),
            tool_fit: PartRead::default(),
            fixture_faces: PartRead::default(),
            bore_direction: 0,
            axial_offset: len(0.0),
            trace_chamfer: false,
            hole_chamfer: false,
            hole_chamfer_by: 0,
            hole_chamfer_size: len(small_chamfer(doc)),
            contour_tabs: crate::manufacture_contour_tabs::TabRows::new(doc),
            contour_entry: None,
            contour_open_chain: false,
            open_chain_set: false,
            closed_side: None,
            sides: BTreeMap::new(),
            sided: BTreeSet::new(),
            unread_sides: BTreeSet::new(),
            side_set: false,
            drill_feed_height: len(ShopDefaults::default().drill_feed_above),
            drill_feed_height_unset: false,
            drill_depth: 0,
            drill_bottom_face: None,
            tip_through: false,
            break_through: len(0.0),
            chamfer_width: len(small_chamfer(doc)),
            chamfer_width_saved_old: None,
            chamfer_leads: None,
            tip_offset: len(0.5),
            chamfer_profile: EdgeProfile::Chamfer,
            chamfer_cusp: DEFAULT_CHAMFER_CUSP,
            rest: false,
            rest_3d: true,
            step_up: true,
            fine_stepdown: len(0.508),
            flats: true,
            cover_undrilled: true,
            cap_holes: false,
            cap_width: String::new(),
            face_ends: None,
            face_ends_tool: 0.0,
            serial: false,
            text: String::new(),
            digits: ENGRAVE_DIGITS.to_string(),
            start_x: len(0.0),
            start_y: len(0.0),
            engrave_top: len(top),
            letter_height: len(ENGRAVE_HEIGHT),
            depth: len(ENGRAVE_DEPTH),
            angle: "0 deg".into(),
            engrave_clearance: len(ENGRAVE_CLEARANCE),
            sharp_corners: true,
            optimal_load: len(1.0),
            heavy_bite: 0,
            from_outside: false,
            free_feed: String::new(),
            free_feed_typed: false,
            internal: true,
            thread_series: 0,
            thread: String::new(),
            pitch: len(1.0),
            major: String::new(),
            thread_depth: String::new(),
            thread_top: String::new(),
            thread_bottom: String::new(),
            hand: 0,
            starts: "1".into(),
            teeth_per_step: String::new(),
            radial_passes: "1".into(),
            spring_pass: false,
            direction: 0,
            thread_feed_at: ThreadFeed::default(),
            tolerance: len(strategy.tolerance()),
            cut_direction: 0,
            parallel_angle: "45 deg".into(),
            slope: STEEP_SLOPE.into(),
            steep_extras: SteepExtras::default(),
            boundary: 0,
            boundary_faces: Vec::new(),
            boundary_region: None,
            boundary_picks: None,
            boundary_by: BoundaryBy::Contact,
            slope_from: "0 deg".into(),
            slope_to: "90 deg".into(),
            shallow_passes: ShallowPasses::Straight,
            spiral: false,
            groups: Vec::new(),
            probe_kind: if strategy == StrategyChoice::ProbeGeometry { SIZE_KIND } else { 0 },
            probe_kind_picked: None,
            probe_kind_for: Vec::new(),
            probe_faces: None,
            probe_round_top: None,
            probe_corrects: false,
            probe_update_tool: String::new(),
            probe_null_band: len(0.0),
            probe_limit: len(DEFAULT_CORRECTION_LIMIT),
            probe_size_tolerance: len(DEFAULT_SIZE_TOLERANCE),
            probe_stock_left: len(0.0),
            probe_tool_offered: true,
            probe_stock_filled: (None, len(0.0)),
            overtravel: len(DEFAULT_OVERTRAVEL),
            probe_feed: String::new(),
            probe_clearance: len(DEFAULT_PROBE_CLEARANCE),
            probe_depth_typed: false,
            probe_depth: String::new(),
            probe_depth_made: None,
            probe_on: Default::default(),
            height_click: Default::default(),
            probe_angle: AngleSettings::default(),
            probe_print: Default::default(),
            saved_passes: None,
            as_saved: None,
            drag_grab: None,
            ask_again: None,
            refused: None,
            save_waits: None,
            measured: false,
            note: None,
            auto_name: String::new(),
            named_for: None,
            filled: Filled::default(),
            shop_feeds: Default::default(),
            clear: Default::default(),
            heights_from: Default::default(),
            shop_filled: Default::default(),
            cutting_feed_unseen: false,
            shop_as_saved: false,
            speed_base: None,
            exact: Default::default(),
        };
        form.put_speed(doc, SpeedBox::ProbeFeed, DEFAULT_PROBE_FEED);
        form.filled = Filled {
            top: Some(form.top.clone()),
            bottom: Some(form.bottom.clone()),
            clearance: Some(form.clearance.clone()),
            retract: Some(form.retract.clone()),
            engrave_top: Some(form.engrave_top.clone()),
            // The form's own zeros, so a roughing type's amount takes their place.
            radial_stock: Some(form.radial_stock.clone()),
            axial_stock: Some(form.axial_stock.clone()),
            pitch: Some(form.pitch.clone()),
            ..Filled::default()
        };
        let (suited, others) = tools_for(&p, strategy);
        if let Some(tool) = suited.first().or(others.first()) {
            form.take_tool(doc, tool);
        }
        // A new contour's stepdown is the tool's (`take_tool`), one full-depth pass when the
        // preset gives none (George, 2026-12-07).
        form
    }

    /// A new operation's form seeded from the shop's starting values (`None`: the shop has no
    /// file, and the form keeps its built-in values, which are the same numbers). Every value
    /// lands in a box the form shows and sends as it stands, so a saved operation never depends
    /// on the file (Verify Vera, plan "Lean forms and shop defaults").
    pub(crate) fn seeded(mut self, doc: &Document, program: &Value, shop: Option<ShopDefaults>) -> OperationForm {
        let Some(d) = shop else { return self };
        let len = |mm: f64| length_input::shown(doc, mm);
        let deg = |v: f64| format!("{} deg", trim_number(v));
        // The same top `new` started the heights from.
        let (_, top) = program_of(program).setup(&self.setup).and_then(stock_z).unwrap_or((0.0, 0.0));
        self.clearance = len(top + d.clearance_above);
        self.retract = len(top + d.retract_above);
        self.filled.clearance = Some(self.clearance.clone());
        self.filled.retract = Some(self.retract.clone());
        // The lead radius follows the tool, at the shop's share of its diameter (Verify Vera on
        // #462); the file's fixed `lead_radius` seeds nothing.
        if let Some(tool) = program_of(program).tool(&self.tool)
            && tool.diameter > 0.0
        {
            self.lead_radius = len(tool.diameter * d.lead_radius_of_diameter);
        }
        self.ramp_angle = deg(d.ramp_angle);
        self.finish_stepover = len(d.finish_stepover);
        self.tip_offset = len(d.chamfer_tip_offset);
        self.chamfer_cusp = d.chamfer_cusp;
        self.drill_feed_height = len(d.drill_feed_above);
        self.dwell = trim_number(d.drill_dwell);
        self.rigid = d.rigid_tap;
        self.heavy_bite = usize::from(d.heavy_bite.min(1));
        self.free_feed_typed = d.free_feed > 0.0;
        if self.free_feed_typed {
            self.put_speed(doc, SpeedBox::FreeFeed, d.free_feed);
        }
        self.bore_finish = d.bore_finish_turns.to_string();
        self.spring_pass = d.spring_pass;
        self.slope = deg(d.steep_angle);
        self.probe_clearance = len(d.probe_clearance);
        self.letter_height = len(d.engrave_height);
        self.depth = len(d.engrave_depth);
        self.engrave_clearance = len(d.engrave_clearance);
        if self.strategy == StrategyChoice::Engrave {
            self.put_speed(doc, SpeedBox::CuttingFeed, d.engrave_feed);
            self.put_speed(doc, SpeedBox::PlungeFeed, d.engrave_plunge);
        }
        self.shop = Some(d);
        self
    }

    /// The ends a facing operation is saved with: what it holds, keeping its run past the stock and
    /// its share of an arc when the form's tool is another size.
    fn saved_face_ends(&self, doc: &Document) -> Option<FaceEnds> {
        let ends = self.face_ends?;
        Some(doc.manufacture.tool(&self.tool).map_or(ends, |t| ends.for_another_tool(self.face_ends_tool, t.diameter)))
    }

    /// What a facing's row says: how far the cutter's edge runs past the stock, and the arc.
    fn face_ends_text(&self, doc: &Document) -> Option<String> {
        let d = doc.manufacture.tool(&self.tool)?.diameter;
        let ends = self.saved_face_ends(doc).unwrap_or_else(|| FaceEnds::for_tool(d));
        let shown = |mm: f64| length_input::shown(doc, mm);
        let (run, arc) = (ends.extension - 0.5 * d, shown(ends.arc_radius));
        // Saved with less than half the cutter: its edge never gets past the stock.
        Some(if run < 0.0 {
            tr!("ui.cam_op_face_ends_short", run = &shown(-run), arc = &arc).to_string()
        } else {
            tr!("ui.cam_op_face_ends_value", run = &shown(run), arc = &arc).to_string()
        })
    }

    /// How far above the top the clearance and retract start, mm: the shop's, else the built-in
    /// heights.
    pub(crate) fn above(&self, doc: &Document) -> (f64, f64) {
        above_for(doc, self.shop.as_ref())
    }

    /// A new lead's radius as a share of the tool's diameter: the shop's, else a quarter.
    fn lead_share(&self) -> f64 {
        self.shop.as_ref().map_or(0.25, |d| d.lead_radius_of_diameter)
    }

    /// An engraving's feed and plunge, mm/min: the shop's, else George's built-in values.
    fn engrave_feeds(&self) -> (f64, f64) {
        self.shop.as_ref().map_or((ENGRAVE_FEED, ENGRAVE_PLUNGE), |d| (d.engrave_feed, d.engrave_plunge))
    }

    /// The form for the operation `op` of the program, as it is saved.
    pub(crate) fn edit(doc: &Document, program: &Value, op: &str) -> Option<OperationForm> {
        let p = program_of(program);
        let setup = p.setups.iter().find(|s| s.operations.iter().any(|o| o.id == op))?;
        let o = setup.operations.iter().find(|o| o.id == op)?;
        let mut form = OperationForm::new(doc, program, &setup.id, StrategyChoice::Face);
        form.editing = Some(o.id.clone());
        form.measured = true;
        form.filled = Filled::default();
        form.shop_filled = Default::default();
        form.name = o.name.clone();
        form.tool = o.tool.clone();

        form.put_speed(doc, SpeedBox::Rpm, o.spindle_rpm);
        form.put_speed(doc, SpeedBox::CuttingFeed, o.cutting_feed);
        form.put_speed(doc, SpeedBox::PlungeFeed, o.plunge_feed);
        form.free_feed_typed = o.free_feed.is_some();
        if let Some(feed) = o.free_feed {
            form.put_speed(doc, SpeedBox::FreeFeed, feed);
        }
        form.coolant = COOLANTS.iter().position(|c| *c == o.coolant).unwrap_or(0);
        form.compensation = COMPENSATIONS.iter().position(|c| *c == o.compensation).unwrap_or(0);
        let strategy = match &o.kind {
            OperationKind::ThreeAxis(s) => Some(s),
            OperationKind::Positional { origin, x_axis, z_axis, strategy } => {
                form.work_plane = Some((*origin, *x_axis, *z_axis));
                form.orientation = 1;
                Some(strategy)
            }
            OperationKind::MultiAxis(_) => None,
        };
        match strategy.and_then(|s| StrategyChoice::of(s).map(|c| (c, s))) {
            Some((choice, s)) => {
                form.strategy = choice;
                form.cutting_feed_unseen = choice == StrategyChoice::Drill;
                form.read_strategy(doc, s);
                form.face_ends_tool = p.tool(&o.tool).map_or(0.0, |t| t.diameter);
            }
            None => {
                form.kept_kind = Some(o.kind.clone());
                form.work_plane = None;
                form.orientation = 0;
            }
        }
        // The boxes the shop's table filled follow it again once the tool or type changes.
        for filled in &o.feeds_filled {
            let field = ShopField::of(filled.field);
            if let Some(i) = ShopField::ALL.iter().position(|f| *f == field) {
                let text = form.shop_text(field).clone();
                if let Some(slot) = form.shop_filled.get_mut(i) {
                    *slot = Some(text);
                }
            }
        }
        form.shop_as_saved = true;
        // A saved name the form made is the form's: it follows the tool and type, and an old
        // one (the size in mm, the description's lead) is made again on opening.
        if form.kept_kind.is_none() && made_name(doc, p.tool(&o.tool), form.strategy, &o.name) {
            form.auto_name = o.name.clone();
        }
        form.as_saved = serde_json::to_value(o).ok().map(|op| AsSaved { op, speeds: form.speeds_shown() });
        Some(form)
    }

    fn read_strategy(&mut self, doc: &Document, s: &Strategy) {
        let len = |mm: f64| length_input::shown(doc, mm);
        match s {
            Strategy::Face { passes, ends } => {
                self.face_ends = *ends;
                self.read_passes(doc, passes);
            }
            Strategy::Contour2d { edges, passes, side, sides, stepovers, finish_passes, finish_stepover, tabs, entry, open_chain } => {
                self.geometry = edges.clone();
                self.contour_open_chain = *open_chain;
                self.open_chain_set = true;
                self.rough_passes = stepovers.to_string();
                self.finish_passes = finish_passes.to_string();
                // A contour saved with no finishing passes stores stepover 0; show the default so
                // adding a pass later doesn't run it on the same line (Bench Ben).
                self.finish_stepover = len(if *finish_stepover > 0.0 { *finish_stepover } else { FINISH_STEPOVER });
                self.contour_tabs = crate::manufacture_contour_tabs::TabRows::read(doc, tabs.as_ref());
                self.contour_entry = *entry;
                self.side = SIDES.iter().position(|x| x == side).unwrap_or(0);
                self.side_set = true;
                self.sided = edges.iter().cloned().collect();
                self.sides.clear();
                for LoopSide { edge, side } in sides {
                    if let Some(at) = SIDES.iter().position(|x| x == side).filter(|_| edges.contains(edge)) {
                        self.sides.entry(edge.clone()).or_insert(at);
                    }
                }
                self.read_passes(doc, passes);
                // One pass at full depth is left to follow the heights. One saved deeper than the
                // flutes stays as typed, and Generate says so in red (Verify Vera, 2026-12-23).
                let deep = passes.top - passes.bottom;
                let past = flutes_of(doc, &self.tool).and_then(|f| flute_passes(deep, f)).is_some_and(|(n, _)| n > 1);
                if passes.stepdown <= 0.0 || (passes.stepdown >= deep - 1e-6 && !past) {
                    self.stepdown.clear();
                }
            }
            Strategy::Pocket2d { faces, passes, rest } => {
                self.geometry = faces.clone();
                self.rest = *rest;
                self.read_passes(doc, passes);
            }
            Strategy::Adaptive2d { faces, passes, optimal_load, from_outside, heavy_bite, rest } => {
                self.geometry = faces.clone();
                self.rest = *rest;
                self.read_passes(doc, passes);
                self.optimal_load = len(*optimal_load);
                self.from_outside = *from_outside;
                self.heavy_bite = HEAVY_BITES.iter().position(|h| h == heavy_bite).unwrap_or(0);
            }
            Strategy::Bore { holes, internal, passes, pitch, radial_passes, finishing_passes, spring_pass, direction } => {
                self.geometry = holes.clone();
                self.internal = *internal;
                self.read_passes(doc, passes);
                self.bore_pitch = pitch.map(len).unwrap_or_default();
                self.bore_passes = radial_passes.map_or_else(|| tr!("ui.cam_op_bore_passes_all").to_string(), |n| n.to_string());
                self.bore_finish = finishing_passes.to_string();
                self.spring_pass = *spring_pass;
                self.bore_direction = BORE_DIRECTIONS.iter().position(|d| d == direction).unwrap_or(0);
            }
            Strategy::Trace { curves, passes, axial_offset, chamfer } => {
                self.geometry = curves.clone();
                self.read_passes(doc, passes);
                self.axial_offset = len(*axial_offset);
                self.trace_chamfer = chamfer.is_some();
                if let Some(c) = chamfer {
                    self.chamfer_width = len(c.width);
                }
            }
            Strategy::ThreadMill {
                holes,
                internal,
                pitch,
                thread,
                hand,
                starts,
                major_diameter,
                thread_depth,
                top,
                bottom,
                teeth_per_step,
                radial_passes,
                spring_pass,
                direction,
                feed_at,
            } => {
                self.thread_feed_at = *feed_at;
                let some = |v: &Option<f64>| v.map(len).unwrap_or_default();
                self.geometry = holes.clone();
                self.internal = *internal;
                self.thread = thread.clone().unwrap_or_default();
                if let Some(t) = named_thread(&self.thread) {
                    self.thread_series = thread_series(*internal).iter().position(|(item, _)| *item == t.series).unwrap_or(0);
                }
                self.pitch = len(*pitch);
                // The named thread's own is automatic, so another thread brings its own.
                let own = named_thread(&self.thread).map(|t| t.major_diameter);
                self.major = some(&major_diameter.filter(|d| own.is_none_or(|own| (d - own).abs() > 1e-9)));
                self.thread_depth = some(thread_depth);
                self.thread_top = some(top);
                self.thread_bottom = some(bottom);
                self.hand = HANDS.iter().position(|h| h == hand).unwrap_or(0);
                self.starts = starts.to_string();
                self.teeth_per_step = teeth_per_step.map(|m| m.to_string()).unwrap_or_default();
                self.radial_passes = radial_passes.to_string();
                self.spring_pass = *spring_pass;
                self.direction = DIRECTIONS.iter().position(|d| d == direction).unwrap_or(0);
            }
            Strategy::Slot { edges, passes } => {
                self.geometry = edges.clone();
                self.read_passes(doc, passes);
            }
            Strategy::Chamfer2d { edges, width, tip_offset, profile, cusp, past_model, open_chain, leads } => {
                self.chamfer_leads = Some(*leads);
                self.geometry = edges.clone();
                self.contour_open_chain = *open_chain;
                self.open_chain_set = true;
                self.chamfer_width = len(*width);
                self.chamfer_width_saved_old = (!*past_model).then_some(*width);
                self.tip_offset = len(*tip_offset);
                self.chamfer_profile = *profile;
                self.chamfer_cusp = *cusp;
            }
            Strategy::Drill { holes, cycle, chamfer, tip_through, break_through, to_stock_bottom, bottom_face, feed_height } => {
                self.geometry = holes.clone();
                self.drill_feed_height = len(feed_height.unwrap_or(DEFAULT_DRILL_FEED_HEIGHT));
                self.drill_feed_height_unset = feed_height.is_none();
                self.drill_depth = usize::from(*to_stock_bottom);
                self.drill_bottom_face.clone_from(bottom_face);
                self.tip_through = *tip_through;
                self.break_through = len(*break_through);
                self.hole_chamfer = chamfer.is_some();
                match *chamfer {
                    Some(HoleChamfer::Width { width }) => (self.hole_chamfer_by, self.hole_chamfer_size) = (0, len(width)),
                    Some(HoleChamfer::TopDiameter { diameter }) => (self.hole_chamfer_by, self.hole_chamfer_size) = (1, len(diameter)),
                    None => {}
                }
                let (index, peck, dwell, rigid) = match *cycle {
                    DrillCycle::Drill { dwell_s } => (0, None, Some(dwell_s), None),
                    DrillCycle::Peck { peck } => (1, Some(peck), None, None),
                    DrillCycle::ChipBreak { peck } => (2, Some(peck), None, None),
                    DrillCycle::Tap { rigid } => (3, None, None, Some(rigid)),
                    DrillCycle::Bore { dwell_s } => (4, None, Some(dwell_s), None),
                };
                self.cycle = index;
                if let Some(p) = peck {
                    self.peck = len(p);
                }
                if let Some(d) = dwell {
                    self.dwell = trim_number(d);
                }
                if let Some(r) = rigid {
                    self.rigid = r;
                }
            }
            Strategy::Adaptive3d {
                faces,
                passes,
                optimal_load,
                tolerance,
                boundary,
                surfaces,
                rest,
                fine_stepdown,
                flats,
                cap_openings,
                cover_undrilled,
            } => {
                self.read_holes(doc, *cap_openings, *cover_undrilled);
                self.optimal_load = len(*optimal_load);
                self.rest_3d = *rest;
                self.step_up = fine_stepdown.is_some();
                if let Some(f) = fine_stepdown {
                    self.fine_stepdown = len(*f);
                }
                self.flats = *flats;
                self.read_3d(doc, faces, passes, *tolerance, boundary, surfaces, None);
            }
            Strategy::Parallel3d {
                faces,
                passes,
                angle,
                tolerance,
                boundary,
                surfaces,
                direction,
                boundary_by,
                slope_from,
                slope_to,
                cap_openings,
                cover_undrilled,
            } => {
                self.read_holes(doc, *cap_openings, *cover_undrilled);
                self.boundary_by = *boundary_by;
                self.read_slopes(*slope_from, *slope_to);
                self.parallel_angle = format!("{} deg", trim_number(angle.to_degrees()));
                self.read_3d(doc, faces, passes, *tolerance, boundary, surfaces, Some(*direction));
            }
            Strategy::SteepShallow3d {
                faces,
                passes,
                slope,
                tolerance,
                boundary,
                surfaces,
                direction,
                cusp,
                overlap,
                shallow_angle,
                edge_band,
                boundary_by,
                slope_from,
                slope_to,
                shallow_passes,
                spiral,
                cap_openings,
                cover_undrilled,
            } => {
                self.read_holes(doc, *cap_openings, *cover_undrilled);
                self.boundary_by = *boundary_by;
                self.read_slopes(*slope_from, *slope_to);
                self.shallow_passes = *shallow_passes;
                self.spiral = *spiral;
                self.slope = format!("{} deg", trim_number(slope.to_degrees()));
                self.steep_extras = SteepExtras { cusp: *cusp, overlap: *overlap, shallow_angle: *shallow_angle, edge_band: *edge_band };
                self.read_3d(doc, faces, passes, *tolerance, boundary, surfaces, Some(*direction));
            }
            Strategy::Probe(probe) => {
                self.geometry = probe.target.clone();
                self.probe_kind_for.clone_from(&self.geometry);
                self.probe_kind_picked = None;
                self.probe_kind = PROBE_KINDS.iter().position(|k| *k == probe.probe).unwrap_or(0);
                self.overtravel = len(probe.overtravel);
                self.put_speed(doc, SpeedBox::ProbeFeed, probe.feed);
                self.probe_clearance = len(probe.clearance);
                self.probe_depth_typed = probe.depth.is_some();
                self.probe_depth = probe.depth.map(len).unwrap_or_default();
                self.probe_on = crate::manufacture_probe_pick::ProbePicks::read(probe);
                self.probe_print = probe.print;
                self.probe_stock_left = len(probe.stock_left);
                self.probe_corrects = false;
                self.probe_stock_filled = (None, self.probe_stock_left.clone());
                match &probe.update {
                    ProbeUpdate::WorkOffset => {}
                    ProbeUpdate::CheckSize { tolerance } => self.probe_size_tolerance = len(*tolerance),
                    ProbeUpdate::ToolOffset { tool, null_band, limit } => {
                        self.probe_corrects = true;
                        self.probe_update_tool = tool.clone();
                        self.probe_tool_offered = false;
                        self.probe_stock_filled.0 = Some(tool.clone());
                        self.probe_null_band = len(*null_band);
                        self.probe_limit = len(*limit);
                    }
                }
                self.probe_angle = probe.angle;
            }
            Strategy::Engrave(e) => {
                self.geometry = e.face.iter().cloned().collect();
                match &e.content {
                    EngraveContent::Text { text } => {
                        self.serial = false;
                        self.text = text.clone();
                    }
                    EngraveContent::SerialNumber { digits } => {
                        self.serial = true;
                        self.digits = digits.to_string();
                    }
                }
                self.start_x = len(e.start[0]);
                self.start_y = len(e.start[1]);
                self.engrave_top = len(e.top);
                self.letter_height = len(e.height);
                self.depth = len(e.depth);
                self.angle = format!("{} deg", trim_number(e.angle.to_degrees()));
                self.engrave_clearance = len(e.clearance);
                self.sharp_corners = e.sharp_corners;
            }
            _ => {}
        }
    }

    /// What every 3D strategy shares: its faces, passes, tolerance, boundary, surface groups and
    /// (finishing) direction.
    #[allow(clippy::too_many_arguments)]
    fn read_3d(
        &mut self,
        doc: &Document,
        faces: &[String],
        passes: &Passes,
        tolerance: f64,
        boundary: &Boundary3d,
        surfaces: &[SurfaceGroup],
        direction: Option<CutDirection>,
    ) {
        let len = |mm: f64| length_input::shown(doc, mm);
        self.geometry = faces.to_vec();
        self.read_passes(doc, passes);
        self.tolerance = len(tolerance);
        if let Some(d) = direction {
            self.cut_direction = CUT_DIRECTIONS.iter().position(|c| *c == d).unwrap_or(0);
        }
        (self.boundary, self.boundary_faces, self.boundary_region) = match boundary {
            Boundary3d::Stock => (0, Vec::new(), None),
            Boundary3d::Faces { faces } => (1, faces.clone(), None),
            Boundary3d::Part => (2, Vec::new(), None),
            Boundary3d::Region { loops } => (3, Vec::new(), Some(loops.clone())),
            Boundary3d::Box { .. } | Boundary3d::Circle { .. } | Boundary3d::Chain { .. } | Boundary3d::Sketch { .. } => (3, Vec::new(), None),
        };
        self.boundary_picks = (self.boundary == 3 && self.boundary_region.is_none()).then(|| boundary.clone());
        self.groups = surfaces
            .iter()
            .map(|g| {
                let (role, first, second) = match g.role {
                    SurfaceRole::Avoid { clearance } => (0, len(clearance), String::new()),
                    SurfaceRole::Cut { radial_stock_to_leave, axial_stock_to_leave } => (1, len(radial_stock_to_leave), len(axial_stock_to_leave)),
                    SurfaceRole::Ride { offset } => (2, len(offset), String::new()),
                };
                GroupForm { role, faces: g.faces.clone(), first, second, ..GroupForm::default() }
            })
            .collect();
    }

    fn read_passes(&mut self, doc: &Document, p: &Passes) {
        let len = |mm: f64| length_input::shown(doc, mm);
        self.saved_passes = Some(p.clone());
        self.top = len(p.top);
        self.bottom = len(p.bottom);
        self.stepdown = len(p.stepdown);
        self.stepover = len(p.stepover);
        self.radial_stock = len(p.radial_stock_to_leave);
        self.axial_stock = len(p.axial_stock_to_leave);
        self.clearance = len(p.clearance_height);
        self.retract = len(p.retract_height);
        // Heights nobody typed go on following what stands highest; a bottom, each bored hole's own.
        let follows = |of: fn(&HeightRefs) -> &HeightRef| p.height_refs.as_deref().is_some_and(|r| of(r).follows);
        self.filled.clearance = follows(|r| &r.clearance).then(|| self.clearance.clone());
        self.filled.retract = follows(|r| &r.retract).then(|| self.retract.clone());
        self.filled.top = follows(|r| &r.top).then(|| self.top.clone());
        self.filled.bottom = follows(|r| &r.bottom).then(|| self.bottom.clone());
        self.heights_from = crate::manufacture_height_from::HeightsFrom::saved(doc, p);
        self.ramp = p.ramp_angle.is_some();
        if let Some(a) = p.ramp_angle {
            self.ramp_angle = format!("{} deg", trim_number(a.to_degrees()));
        }
        self.lead_radius = len(p.lead_radius);
    }

    /// Choose `tool`: its id, and its first preset's speeds and feeds; the stepover and stepdown
    /// follow its diameter (the preset's when it gives them).
    pub(crate) fn take_tool(&mut self, doc: &Document, tool: &Tool) {
        let len = |mm: f64| length_input::shown(doc, mm);
        self.tool = tool.id.clone();
        self.leave_stock(doc, Some(tool));
        let preset = tool.presets.first();
        if let Some(p) = preset {
            self.put_speed(doc, SpeedBox::Rpm, p.spindle_rpm);
            self.put_speed(doc, SpeedBox::CuttingFeed, p.cutting_feed);
            self.put_speed(doc, SpeedBox::PlungeFeed, p.plunge_feed);
        }
        self.coolant = COOLANTS.iter().position(|c| *c == tool.coolant).unwrap_or(self.coolant);
        if self.strategy.is_probe() {
            self.spindle_rpm = "0".into();
            self.coolant = 0;
            return;
        }
        if self.strategy == StrategyChoice::Engrave {
            let (feed, plunge) = self.engrave_feeds();
            self.put_speed(doc, SpeedBox::CuttingFeed, feed);
            self.put_speed(doc, SpeedBox::PlungeFeed, plunge);
        }
        let d = tool.diameter;
        if d > 0.0 {
            let share = match self.strategy {
                StrategyChoice::Face => 0.7,
                _ => 0.4,
            };
            self.stepover = len(preset.and_then(|p| p.stepover).unwrap_or(d * share));
            self.stepdown = match (self.strategy, preset.and_then(|p| p.stepdown)) {
                (_, Some(s)) => len(self.within_tool(tool, s)),
                (StrategyChoice::Contour, None) => String::new(),
                (_, None) => len(self.within_tool(tool, d * 0.5)),
            };
            self.lead_radius = len(d * self.lead_share());
            self.optimal_load = len(preset.and_then(|p| p.stepover).unwrap_or(d * ADAPTIVE_LOAD));
        }
        // The tool's own values, until the shop's table answers for it.
        self.shop_filled = ShopField::ALL.map(|f| Some(self.shop_text(f).clone()));
        self.shop_feeds = Default::default();
        self.shop_as_saved = false;
        self.speed_base = None;
    }

    fn speed_text(&self, which: SpeedBox) -> &String {
        match which {
            SpeedBox::Rpm => &self.spindle_rpm,
            SpeedBox::CuttingFeed => &self.cutting_feed,
            SpeedBox::PlungeFeed => &self.plunge_feed,
            SpeedBox::ProbeFeed => &self.probe_feed,
            SpeedBox::FreeFeed => &self.free_feed,
        }
    }

    /// Put a speed (rev/min) or feed (mm/min) in its box, shown rounded and saved as it is.
    pub(crate) fn put_speed(&mut self, doc: &Document, which: SpeedBox, value: f64) {
        let text = if which == SpeedBox::Rpm { shown_rpm(value) } else { mm_per_min(doc, value) };
        let (slot, exact) = match which {
            SpeedBox::Rpm => (&mut self.spindle_rpm, &mut self.exact[0]),
            SpeedBox::CuttingFeed => (&mut self.cutting_feed, &mut self.exact[1]),
            SpeedBox::PlungeFeed => (&mut self.plunge_feed, &mut self.exact[2]),
            SpeedBox::ProbeFeed => (&mut self.probe_feed, &mut self.exact[3]),
            SpeedBox::FreeFeed => (&mut self.free_feed, &mut self.exact[4]),
        };
        slot.clone_from(&text);
        *exact = Some(ExactSpeed { unit: length_input::unit(doc).to_string(), text, value });
    }

    /// A speed or feed box read back: the value put in it while it still shows that one rounded,
    /// else as typed.
    pub(crate) fn read_speed(&self, doc: &Document, which: SpeedBox) -> solidcraft_engine::doc::Result<f64> {
        let text = self.speed_text(which);
        let [rpm, cutting, plunge, probe, free] = &self.exact;
        let (exact, kind) = match which {
            SpeedBox::Rpm => (rpm, ValueKind::Unitless),
            SpeedBox::CuttingFeed => (cutting, ValueKind::Length),
            SpeedBox::PlungeFeed => (plunge, ValueKind::Length),
            SpeedBox::ProbeFeed => (probe, ValueKind::Length),
            SpeedBox::FreeFeed => (free, ValueKind::Length),
        };
        match exact {
            Some(e) if e.text == text.trim() && (which == SpeedBox::Rpm || e.unit == length_input::unit(doc)) => Ok(e.value),
            _ => length_input::eval(doc, text, kind),
        }
    }

    /// The box a table value goes in.
    pub(crate) fn shop_text(&self, field: ShopField) -> &String {
        match field {
            ShopField::Rpm => &self.spindle_rpm,
            ShopField::CuttingFeed => &self.cutting_feed,
            ShopField::PlungeFeed => &self.plunge_feed,
            ShopField::Stepdown => &self.stepdown,
            ShopField::Stepover if self.is_adaptive() => &self.optimal_load,
            ShopField::Stepover => &self.stepover,
        }
    }

    fn shop_text_mut(&mut self, field: ShopField) -> &mut String {
        match field {
            ShopField::Rpm => &mut self.spindle_rpm,
            ShopField::CuttingFeed => &mut self.cutting_feed,
            ShopField::PlungeFeed => &mut self.plunge_feed,
            ShopField::Stepdown => &mut self.stepdown,
            ShopField::Stepover if self.is_adaptive() => &mut self.optimal_load,
            ShopField::Stepover => &mut self.stepover,
        }
    }

    /// The feed the chip load goes with: a drill cuts at its feed down the hole.
    fn feed_field(&self) -> ShopField {
        if self.strategy == StrategyChoice::Drill { ShopField::PlungeFeed } else { ShopField::CuttingFeed }
    }

    pub(crate) fn feed_text(&self) -> &str {
        self.shop_text(self.feed_field())
    }

    /// The feed the chip load goes with, mm/min, when it reads.
    pub(crate) fn feed_value(&self, doc: &Document) -> Option<f64> {
        self.read_speed(doc, SpeedBox::of(self.feed_field())?).ok()
    }

    #[cfg(test)]
    pub(crate) fn set_feed_text(&mut self, text: String) {
        *self.shop_text_mut(self.feed_field()) = text;
    }

    pub(crate) fn put_feed(&mut self, doc: &Document, feed: f64) {
        if let Some(which) = SpeedBox::of(self.feed_field()) {
            self.put_speed(doc, which, feed);
        }
    }

    /// The box that spaces the passes side by side: the stepover, or an adaptive's optimal load.
    pub(crate) fn spacing_text(&self) -> &str {
        self.shop_text(ShopField::Stepover).trim()
    }

    fn is_adaptive(&self) -> bool {
        matches!(self.strategy, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d)
    }

    /// The table's value for a box, and its text as the box shows it.
    pub(crate) fn shop_value(&self, doc: &Document, field: ShopField) -> Option<(ShopValue, String)> {
        let mut value = self.shop_feeds.answer()?.value(field)?.clone();
        // A feed goes with a speed: beside another speed it is offered for each turn the same.
        if FEEDS.contains(&field)
            && let Some(at) = self.shop_feeds.answer().and_then(|a| a.value(ShopField::Rpm)).map(|v| v.value)
            && shown_rpm(at) != self.spindle_rpm.trim()
            && let Some(rpm) = self.typed_rpm(doc)
        {
            value.value *= rpm / at;
            value.why.moved_to = Some(shown_rpm(rpm));
        }
        let shown = match field {
            ShopField::Rpm => shown_rpm(value.value),
            ShopField::CuttingFeed | ShopField::PlungeFeed => mm_per_min(doc, value.value),
            ShopField::Stepdown | ShopField::Stepover => length_input::shown(doc, value.value),
        };
        Some((value, shown))
    }

    /// The speed in the box, when it reads as one.
    pub(crate) fn typed_rpm(&self, doc: &Document) -> Option<f64> {
        length_input::eval(doc, &self.spindle_rpm, ValueKind::Unitless).ok().filter(|v| v.is_finite() && *v > 0.0)
    }

    /// A new speed moves the feeds nobody typed, so each turn feeds the same (Vera, 2026-12-23:
    /// half the speed at the full feed is twice the chip). A typed feed stays, and so do an
    /// engraving's and a probe's, which go with no speed.
    pub(crate) fn follow_speed(&mut self, doc: &Document) {
        if self.strategy == StrategyChoice::Engrave || self.strategy.is_probe() {
            return;
        }
        let Some(rpm) = self.typed_rpm(doc) else { return };
        let mut base = self.speed_base.take().unwrap_or(SpeedBase { rpm, feeds: [None, None] });
        for (slot, field) in base.feeds.iter_mut().zip(FEEDS) {
            let at = ShopField::ALL.iter().position(|f| *f == field);
            let last = at.and_then(|i| self.shop_filled.get(i)).and_then(Option::as_ref);
            let Some(which) = SpeedBox::of(field) else { continue };
            let text = self.shop_text(field).clone();
            if last != Some(&text) {
                *slot = None;
                continue;
            }
            match slot {
                Some((feed, shown)) if *shown == text => {
                    // Also when the speed is back where it started: the box is at the last one's.
                    self.put_speed(doc, which, *feed * rpm / base.rpm);
                    let to = self.shop_text(field).clone();
                    if let Some(last) = at.and_then(|i| self.shop_filled.get_mut(i)) {
                        *last = Some(to.clone());
                    }
                    *shown = to;
                }
                // Filled since: it goes with the speed there now.
                _ => *slot = self.read_speed(doc, which).ok().map(|feed| (feed * base.rpm / rpm, text)),
            }
        }
        self.speed_base = Some(base);
    }

    /// Whether the box holds the table's value, however it is written (`.25` for `0.25 in`).
    fn holds_shop(&self, doc: &Document, field: ShopField, shown: &str) -> bool {
        let text = self.shop_text(field);
        if text.trim() == shown {
            return true;
        }
        let read = |text: &str| match field {
            ShopField::Rpm => length_input::eval(doc, text, ValueKind::Unitless).ok(),
            _ => self.eval(doc, text, ValueKind::Length).ok(),
        };
        matches!((read(text), read(shown)), (Some(a), Some(b)) if (a - b).abs() <= 1e-6 * b.abs().max(1.0))
    }

    /// Put the table's value in a box.
    pub(crate) fn use_shop(&mut self, doc: &Document, field: ShopField) {
        let Some((value, shown)) = self.shop_value(doc, field) else { return };
        match SpeedBox::of(field) {
            Some(which) => self.put_speed(doc, which, value.value),
            None => self.shop_text_mut(field).clone_from(&shown),
        }
        match field {
            ShopField::Stepdown => self.wall_cusp_typed = false,
            ShopField::Stepover => self.cusp_typed = false,
            _ => {}
        }
        if let Some(i) = ShopField::ALL.iter().position(|f| *f == field)
            && let Some(last) = self.shop_filled.get_mut(i)
        {
            *last = Some(shown);
        }
    }

    /// A new answer from the table: fill every box the person has not typed in. The answer already
    /// puts the tool's preset for the material before the app's own speeds; the app's own stepdown
    /// or stepover never replaces one the tool gives. A contour keeps its one full-depth
    /// pass (George, 2026-12-07): there the table's stepdown is only offered.
    pub(crate) fn take_shop(&mut self, doc: &Document) {
        if self.shop_as_saved {
            return;
        }
        let preset = doc.manufacture.tool(&self.tool).and_then(|t| t.presets.first());
        for (i, field) in ShopField::ALL.into_iter().enumerate() {
            if (field == ShopField::Stepdown && self.strategy == StrategyChoice::Contour) || !self.shop_feeds.may_fill(field) {
                continue;
            }
            let Some((value, _)) = self.shop_value(doc, field) else { continue };
            let ours = self.shop_filled.get(i).and_then(Option::as_ref) == Some(self.shop_text(field));
            let tools_own = match field {
                ShopField::Stepdown => preset.is_some_and(|p| p.stepdown.is_some()),
                ShopField::Stepover => preset.is_some_and(|p| p.stepover.is_some()),
                _ => false,
            };
            if ours && !(tools_own && (value.from == Source::BuiltIn || self.shop_feeds.came_back())) {
                self.use_shop(doc, field);
            }
        }
        self.speed_base = None;
    }

    /// A new roughing operation leaves stock for the one that finishes, by its tool's size; any
    /// other type leaves none. An amount typed over (0 too) or saved stays.
    fn leave_stock(&mut self, doc: &Document, tool: Option<&Tool>) {
        let leaves = tool.filter(|_| self.strategy.roughs()).map_or(0.0, |t| rough_leaves(t.diameter));
        let shown = length_input::shown(doc, leaves);
        refill(&mut self.radial_stock, &mut self.filled.radial_stock, shown.clone());
        refill(&mut self.axial_stock, &mut self.filled.axial_stock, shown);
    }

    /// A new operation's name, the shop's way (George, 2026-12-06): the tool's code and what the
    /// operation does, `EM .5 Face`, then `EM .5 Face 1`, `2`... when the setup already has one.
    /// Made again when the tool or type changes, as long as the name box still holds the name made
    /// last (or nothing); a name typed in is never replaced. An operation being edited follows the
    /// same rule when its saved name is one the form made (George, 2026-12-08).
    pub(crate) fn name_by_default(&mut self, doc: &Document, program: &Value) {
        let stage = stage_word(self.strategy, self.leaves_stock(doc));
        let key = (self.tool.clone(), self.strategy, stage);
        if self.named_for.as_ref() == Some(&key) {
            return;
        }
        let ours = self.name.trim().is_empty() || self.name == self.auto_name;
        self.named_for = Some(key);
        if !ours {
            return;
        }
        let p = program_of(program);
        let editing = self.editing.as_deref();
        let taken: Vec<&str> = p
            .setup(&self.setup)
            .map(|s| s.operations.iter().filter(|o| Some(o.id.as_str()) != editing).map(|o| o.name.as_str()).collect())
            .unwrap_or_default();
        let name = default_name(doc, p.tool(&self.tool), self.strategy, stage, &taken);
        self.name = name.clone();
        self.auto_name = name;
    }

    /// Fill the boxes that would otherwise open blank from what drives them, every frame (George,
    /// 2026-12-17): a contour's stepdown is the full depth (one pass) unless the tool gives one, a
    /// bore's pitch 10% of the tool, and the hole size range the tool's diameter. A box the
    /// person typed in stays; one still holding the driven value follows its source.
    pub(crate) fn drive_defaults(&mut self, doc: &Document) {
        self.follow_values(doc, false);
    }

    /// Every box that follows a source, with what it holds and what the form last put in it.
    fn boxes_that_follow(&mut self) -> [(&String, &mut Option<String>); 22] {
        let spacing = if self.is_adaptive() { &self.optimal_load } else { &self.stepover };
        let [rpm, cutting, plunge, stepdown, across] = &mut self.shop_filled;
        let f = &mut self.filled;
        [
            (&self.spindle_rpm, rpm),
            (&self.cutting_feed, cutting),
            (&self.plunge_feed, plunge),
            (&self.stepdown, stepdown),
            (spacing, across),
            (&self.top, &mut f.top),
            (&self.bottom, &mut f.bottom),
            (&self.clearance, &mut f.clearance),
            (&self.retract, &mut f.retract),
            (&self.stepdown, &mut f.stepdown),
            (&self.bore_pitch, &mut f.bore_pitch),
            (&self.hole_from, &mut f.hole_from),
            (&self.hole_to, &mut f.hole_to),
            (&self.cap_width, &mut f.cap_width),
            (&self.radial_stock, &mut f.radial_stock),
            (&self.axial_stock, &mut f.axial_stock),
            (&self.pitch, &mut f.pitch),
            (&self.major, &mut f.major),
            (&self.thread_depth, &mut f.thread_depth),
            (&self.thread_top, &mut f.thread_top),
            (&self.thread_bottom, &mut f.thread_bottom),
            (&self.teeth_per_step, &mut f.teeth_per_step),
        ]
    }

    /// What [`Self::keep_typed`] needs from before the rows are drawn: the tool and type, and what
    /// each box that follows a source holds (`None` where it no longer follows).
    fn followers(&mut self) -> Followers {
        let of = (self.tool.clone(), self.strategy);
        let held = self.boxes_that_follow().map(|(text, last)| last.clone().filter(|l| l == text));
        Followers { of, held }
    }

    /// A box changed by hand while the rows were drawn follows its source no more, also when what
    /// is typed ends up the number the form had put there: a depth typed over the same depth stays
    /// when a pick is added. One a row filled itself, or a new tool or type did, still follows.
    fn keep_typed(&mut self, was: &Followers) {
        if (&was.of.0, was.of.1) != (&self.tool, self.strategy) {
            return;
        }
        for ((text, last), was) in self.boxes_that_follow().into_iter().zip(&was.held) {
            if was.is_some() && *last == *was && last.as_ref() != Some(text) {
                *last = None;
            }
        }
    }

    /// [`Self::drive_defaults`], with a box left blank while someone is `typing`; the boxes that
    /// follow the typed one still do.
    fn follow_values(&mut self, doc: &Document, typing: bool) {
        crate::manufacture_height_from::settle(doc, self, typing);
        let diameter = doc.manufacture.tool(&self.tool).map(|t| t.diameter).filter(|d| *d > 0.0);
        let shown = |mm: f64| length_input::shown(doc, mm);
        self.take_clear(doc, typing);
        if self.strategy == StrategyChoice::Contour {
            let top = self.eval(doc, &self.top, ValueKind::Length);
            let bottom = self.eval(doc, &self.bottom, ValueKind::Length);
            if let (Ok(t), Ok(b)) = (top, bottom) {
                let each = self.contour_passes(doc).map_or((t - b).max(0.0), |(_, each)| each);
                drive(&mut self.stepdown, &mut self.filled.stepdown, shown(each), typing);
            }
        }
        if self.strategy == StrategyChoice::ThreadMill {
            self.follow_thread(doc, typing);
        }
        // Cleared and left, a height goes back to what the picks, the part and the stock give.
        if let Some(b) = &self.bottoms {
            drive(&mut self.bottom, &mut self.filled.bottom, b.shown.clone(), typing);
        } else if let Some(b) = &self.part_bottom
            && self.bottom.trim().is_empty()
        {
            drive(&mut self.bottom, &mut self.filled.bottom, b.clone(), typing);
        }
        if let Some(t) = &self.measured_top
            && self.top.trim().is_empty()
        {
            drive(&mut self.top, &mut self.filled.top, t.clone(), typing);
        }
        // The widest opening to ride over: twice the tool in roughing, 1 in for a finish.
        let cap = match self.strategy {
            StrategyChoice::Adaptive3d => diameter.map(|d| d * CAP_TOOLS),
            StrategyChoice::Parallel | StrategyChoice::SteepShallow => Some(FINISH_CAP),
            _ => None,
        };
        if let Some(cap) = cap {
            drive(&mut self.cap_width, &mut self.filled.cap_width, shown(cap), typing);
        }
        let Some(d) = diameter else { return };
        if self.strategy == StrategyChoice::Bore {
            drive(&mut self.bore_pitch, &mut self.filled.bore_pitch, shown(d * BORE_PITCH_SHARE), typing);
        }
        if self.strategy.geometry() == Geometry::Holes {
            drive(&mut self.hole_from, &mut self.filled.hole_from, shown(d), typing);
            drive(&mut self.hole_to, &mut self.filled.hole_to, shown(d), typing);
        }
    }

    /// The even passes a contour left alone goes down in where its tool's flutes are shorter than
    /// the cut: how many, and how deep each (mm). `None` where one pass does it.
    fn contour_passes(&self, doc: &Document) -> Option<(usize, f64)> {
        let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let deep = at(&self.top)? - at(&self.bottom)? - at(&self.axial_stock).unwrap_or(0.0);
        flute_passes(deep, flutes_of(doc, &self.tool)?).filter(|(n, _)| *n > 1)
    }

    /// `stepdown` (mm) held to what `tool` can cut in this type of toolpath: its flutes, and in 3D
    /// Adaptive less, so its shank stays over the stock its round end leaves along the walls.
    pub(crate) fn within_tool(&self, tool: &Tool, stepdown: f64) -> f64 {
        tool.hold_stepdown(stepdown, self.strategy == StrategyChoice::Adaptive3d)
    }

    /// The flute length (mm) where 3D Adaptive's stepdown, left alone, is held under it for the shank.
    pub(crate) fn held_under_flutes(&self, doc: &Document) -> Option<f64> {
        let tool = doc.manufacture.tool(&self.tool).filter(|_| self.strategy == StrategyChoice::Adaptive3d)?;
        let most = tool.stepdown_over_foot().filter(|m| *m < tool.flute_length)?;
        let at = ShopField::ALL.iter().position(|f| *f == ShopField::Stepdown)?;
        let ours = self.shop_filled.get(at)?.as_ref() == Some(&self.stepdown);
        (ours && self.stepdown == length_input::shown(doc, most)).then_some(tool.flute_length)
    }

    /// Whether a contour's stepdown is the form's own, not one the person typed.
    fn stepdown_left_alone(&self) -> bool {
        self.stepdown.trim().is_empty() || self.filled.stepdown.as_deref() == Some(self.stepdown.as_str())
    }

    /// A thread mill's boxes show what the toolpath will use (George, 2026-12-23: nothing blank):
    /// the depth from the pitch, the major diameter from the thread or the hole, the heights from
    /// the holes, the teeth from the tool. They are saved as automatic until typed over.
    fn follow_thread(&mut self, doc: &Document, typing: bool) {
        let shown = |mm: f64| length_input::shown(doc, mm);
        let tool = doc.manufacture.tool(&self.tool);
        if self.editing.is_none()
            && let Some(own) = tool.and_then(|t| t.thread_pitch).filter(|p| *p > 0.0)
        {
            drive(&mut self.pitch, &mut self.filled.pitch, shown(own), typing);
        }
        let named = named_thread(&self.thread);
        let pitch = named.as_ref().map(|t| t.pitch).or_else(|| self.eval(doc, &self.pitch, ValueKind::Length).ok()).filter(|p| *p > 0.0);
        let sixty = tool.and_then(|t| t.profile_angle).is_none_or(|a| (a.to_degrees() - 60.0).abs() <= PROFILE_ANGLE_TOLERANCE_DEG);
        let [inside, outside] = [INTERNAL_DEPTH_PER_PITCH, EXTERNAL_DEPTH_PER_PITCH];
        let depth = pitch.filter(|_| sixty).map(|p| p * if self.internal { inside } else { outside });
        drive_known(&mut self.thread_depth, &mut self.filled.thread_depth, depth.map(shown), typing);

        // Holes of one operation may differ: only what they share can be shown as one number.
        let shared = |i: usize| {
            let first = self.walls.first()?[i];
            self.walls.iter().all(|w| (w[i] - first).abs() < 1e-6).then_some(first)
        };
        let (top, bottom, hole) = (shared(0), shared(1), shared(2));
        let deep = self.eval(doc, &self.thread_depth, ValueKind::Length).ok();
        let major = match (&named, self.internal) {
            (Some(t), _) => Some(t.major_diameter),
            (None, true) => hole.zip(deep).map(|(d, deep)| d + 2.0 * deep),
            (None, false) => hole,
        };
        drive_known(&mut self.major, &mut self.filled.major, major.map(shown), typing);
        drive_known(&mut self.thread_top, &mut self.filled.thread_top, top.map(shown), typing);
        drive_known(&mut self.thread_bottom, &mut self.filled.thread_bottom, bottom.map(shown), typing);
        // A tool that doesn't say how many teeth it has cuts as if it had one.
        let teeth = tool.map(|t| t.thread_teeth.unwrap_or(1).to_string());
        drive_known(&mut self.teeth_per_step, &mut self.filled.teeth_per_step, teeth, typing);
    }

    /// Clear: no geometry, and nothing measured off it, so no box keeps showing the old hole.
    fn clear_picks(&mut self) {
        self.auto_holes = false;
        self.modelled_chamfer_angle = None;
        self.geometry.clear();
        self.walls.clear();
        self.diameters.clear();
        self.note = None;
    }

    /// Whether the operation leaves stock to take off later: a radial or axial stock to leave
    /// above zero (a box that doesn't read counts as none).
    fn leaves_stock(&self, doc: &Document) -> bool {
        [&self.radial_stock, &self.axial_stock].iter().any(|t| length_input::eval(doc, t, ValueKind::Length).is_ok_and(|v| v > 1e-9))
    }

    /// Change the operation's type in place, keeping what still applies: the tool and its
    /// speeds, every height and pass typed, and the picked geometry when the new type takes the
    /// same kind (2D Contour, Slot and 2D Chamfer all take edges). Engraving has its own feeds,
    /// so going to or from it takes `tool`'s (or the engraving defaults) again.
    pub(crate) fn switch_strategy(&mut self, doc: &Document, tool: Option<&Tool>, choice: StrategyChoice) {
        if choice == self.strategy {
            return;
        }
        let was = self.strategy;
        // The boxes the form filled itself follow the shop's table into the new type.
        let mut ours = [false; 5];
        for ((ours, field), last) in ours.iter_mut().zip(ShopField::ALL).zip(&self.shop_filled) {
            *ours = last.as_ref() == Some(self.shop_text(field));
        }
        // The words a bore's Bottom box may hold are for holes: the height they stand for goes on.
        if self.bottom_text() != self.bottom {
            self.bottom = self.bottom_text().to_string();
            self.filled.bottom = Some(self.bottom.clone());
        }
        // The picks that stay are measured again only for a drill: one height till then, not words.
        if let Some(b) = &mut self.bottoms {
            b.shown.clone_from(&b.deepest);
        }
        self.strategy = choice;
        self.shop_as_saved = false;
        self.note = None;
        self.leave_stock(doc, tool);
        // Into a new contour: the tool's stepdown, else one pass; out of one, the other types'
        // default back (George, 2026-12-07). The ramp box is left as the programmer set it.
        if self.editing.is_none() && (choice == StrategyChoice::Contour) != (was == StrategyChoice::Contour) {
            let preset = tool.and_then(|t| t.presets.first()).and_then(|p| p.stepdown);
            self.stepdown = match (choice, preset, tool) {
                (_, Some(s), Some(t)) => length_input::shown(doc, self.within_tool(t, s)),
                (StrategyChoice::Contour, None, _) => String::new(),
                (_, None, Some(t)) if t.diameter > 0.0 => length_input::shown(doc, self.within_tool(t, t.diameter * 0.5)),
                _ => self.stepdown.clone(),
            };
            ours[3] = true;
        } else if ours[3]
            && (choice == StrategyChoice::Adaptive3d) != (was == StrategyChoice::Adaptive3d)
            && choice != StrategyChoice::Contour
            && let Some(t) = tool.filter(|t| t.diameter > 0.0)
        {
            // The tool's own depth, which the table's never replaces, or half its diameter where neither
            // has one, held for the new type.
            let own = t.presets.first().and_then(|p| p.stepdown).unwrap_or(t.diameter * 0.5);
            self.stepdown = length_input::shown(doc, self.within_tool(t, own));
        }
        self.pick_into = PickInto::Geometry;
        if choice.is_3d() && (!was.is_3d() || choice.tolerance() != was.tolerance()) {
            self.tolerance = length_input::shown(doc, choice.tolerance());
        }
        if tool.is_some_and(|t| !choice.takes_tool(t)) || choice.is_probe() != was.is_probe() {
            // Probes and cutters don't swap: the tool row takes the first one that fits.
            self.tool.clear();
        }
        if choice.geometry() != was.geometry() || choice.is_probe() || was.is_probe() {
            self.geometry.clear();
            self.bottoms = None;
        }
        if choice == StrategyChoice::ProbeGeometry {
            // A size is measured on the part's own walls, never on the stock box.
            self.probe_on = Default::default();
            if !PROBE_KINDS.get(self.probe_kind).is_some_and(|k| k.measures_size()) {
                self.probe_kind = SIZE_KIND;
            }
        }
        if (choice == StrategyChoice::Engrave) != (was == StrategyChoice::Engrave) {
            match (choice, tool.and_then(|t| t.presets.first())) {
                (StrategyChoice::Engrave, _) => {
                    let (feed, plunge) = self.engrave_feeds();
                    self.put_speed(doc, SpeedBox::CuttingFeed, feed);
                    self.put_speed(doc, SpeedBox::PlungeFeed, plunge);
                }
                (_, Some(p)) => {
                    self.put_speed(doc, SpeedBox::CuttingFeed, p.cutting_feed);
                    self.put_speed(doc, SpeedBox::PlungeFeed, p.plunge_feed);
                }
                _ => {}
            }
            (ours[1], ours[2]) = (true, true);
        } else if self.cutting_feed_unseen && was == StrategyChoice::Drill && choice != StrategyChoice::Drill {
            // A saved drill's cutting feed was never on the form: the tool's own, or blank for the
            // shop's table to fill, not one that looks typed (Vera, 2026-12-23).
            match tool.and_then(|t| t.presets.first()) {
                Some(p) => self.put_speed(doc, SpeedBox::CuttingFeed, p.cutting_feed),
                None => self.cutting_feed.clear(),
            }
            ours[1] = true;
        }
        self.cutting_feed_unseen &= choice == StrategyChoice::Drill;
        let mut filled: [Option<String>; 5] = Default::default();
        for ((slot, field), ours) in filled.iter_mut().zip(ShopField::ALL).zip(ours) {
            *slot = ours.then(|| self.shop_text(field).clone());
        }
        self.shop_filled = filled;
        self.speed_base = None;
    }

    /// What a face group's two boxes start with set to Cut (walls, floors), and set to anything
    /// else: a roughing type's groups leave what the rest of it leaves (Verify Vera, 2026-12-23).
    fn group_starts(&self, doc: &Document) -> [String; 3] {
        let zero = length_input::shown(doc, 0.0);
        if self.strategy.roughs() { [self.radial_stock.clone(), self.axial_stock.clone(), zero] } else { [zero.clone(), zero.clone(), zero] }
    }

    /// The face groups' boxes nobody typed in follow the type, the tool and the stock to leave.
    pub(crate) fn follow_groups(&mut self, doc: &Document) {
        let [walls, floors, zero] = self.group_starts(doc);
        for g in &mut self.groups {
            g.follow([&walls, &floors], &zero);
        }
    }

    /// Fill the heights from `measure`, the answer of `cam.geometry.measure` for the form's
    /// geometry: the top of the part (the stock's for Face), the floor or lowest edge for the
    /// bottom. A height the person typed is kept.
    pub(crate) fn take_heights(&mut self, doc: &Document, measure: &Value) {
        let len = |mm: f64| length_input::shown(doc, mm);
        let z = |key: &str| measure.get(key).and_then(Value::as_f64);
        let items = measure.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        let lowest = items.iter().filter_map(|i| i.get("z_min").and_then(Value::as_f64)).reduce(f64::min);
        if self.strategy == StrategyChoice::Engrave {
            // The picked face's height, else the top of the part.
            if let Some(t) = items.first().and_then(|i| i.get("z_max")).and_then(Value::as_f64).or(z("part_top")) {
                refill(&mut self.engrave_top, &mut self.filled.engrave_top, len(t));
            }
            return;
        }
        let (top, bottom) = match self.strategy {
            StrategyChoice::Face => (z("stock_top").or(z("part_top")), z("part_top")),
            // 3D: from the stock's top down to the lowest picked face, else the part's bottom
            // (never left at 0 for stock given as a body; George, 2026-12-07), else the stock's.
            s if s.is_3d() => (z("stock_top").or(z("part_top")), lowest.or(z("part_bottom")).or(z("stock_bottom"))),
            _ => (z("part_top"), lowest),
        };
        self.measured_top = top.map(len);
        self.part_bottom = z("part_bottom").map(len);
        if let Some(t) = top {
            refill(&mut self.top, &mut self.filled.top, len(t));
            if !self.take_clear(doc, true) && self.editing.is_none() {
                // Until what stands highest is read: over the stock and the part at least.
                let over = [z("stock_top"), z("part_top")].into_iter().flatten().fold(t, f64::max);
                let (clearance, retract) = self.above(doc);
                refill(&mut self.clearance, &mut self.filled.clearance, len(over + clearance));
                refill(&mut self.retract, &mut self.filled.retract, len(over + retract));
            }
        }
        // Those of picks taken away are not gone back to.
        self.bottoms = None;
        if let Some(b) = bottom {
            // Bored holes whose bottoms differ each stop at their own until one is typed.
            let differ = self.strategy == StrategyChoice::Bore
                && items.iter().filter_map(|i| i.get("z_min").and_then(Value::as_f64)).any(|z| len(z) != len(b));
            let shown = if differ { tr!("ui.cam_op_hint_each_hole").to_string() } else { len(b) };
            refill(&mut self.bottom, &mut self.filled.bottom, shown.clone());
            self.bottoms = Some(PickedBottoms { shown, deepest: len(b) });
        }
    }

    /// How much longer to wait for the heights being read before the form's toolpath is made;
    /// `None` when both are typed.
    pub(crate) fn wait_for_heights(&self) -> Option<std::time::Duration> {
        self.clear.wait().filter(|_| (self.rapids_filled_in() || self.heights_from.waits()) && self.strategy.has_passes())
    }

    /// Whether the clearance or the retract is the form's own.
    fn rapids_filled_in(&self) -> bool {
        let filled = |text: &str, by_form: &Option<String>| by_form.as_deref() == Some(text);
        self.strategy.has_passes() && (filled(&self.clearance, &self.filled.clearance) || filled(&self.retract, &self.filled.retract))
    }

    /// Whether the clearance or the retract on show may still go up over what is being read (a vise
    /// off the shop drive): saved now, a rapid could run lower than the stock or the jaws stand.
    pub(crate) fn heights_not_final(&self) -> bool {
        self.clear.reading() && self.rapids_filled_in()
    }

    /// Whether the clearance or the retract is the form's own and the vise was read for so long that
    /// a Save goes ahead without it.
    fn vise_not_read(&self) -> bool {
        self.clear.too_long() && self.rapids_filled_in()
    }

    /// Whether Save was pressed and waits for the heights: the line over the buttons says so.
    pub(crate) fn save_waits(&self) -> bool {
        self.save_waits.is_some()
    }

    /// What the form would save, less what it filled in by itself: that may still change while a
    /// pressed Save waits for the vise. A box typed over counts.
    fn pressed_on(&self, doc: &Document) -> PressedOn {
        let mut form = self.clone();
        let typed: Vec<Option<String>> = form.boxes_that_follow().map(|(text, last)| (last.as_ref() != Some(text)).then(|| text.clone())).into();
        // Heights in their order, so nothing is refused for these.
        for (text, last, z) in [
            (&mut form.clearance, &form.filled.clearance, "4"),
            (&mut form.retract, &form.filled.retract, "3"),
            (&mut form.top, &form.filled.top, "2"),
            (&mut form.bottom, &form.filled.bottom, "1"),
            (&mut form.stepdown, &form.filled.stepdown, "1"),
        ] {
            if last.as_ref() == Some(&*text) {
                *text = z.into();
            }
        }
        PressedOn { typed, call: form.command(doc) }
    }

    /// Whether `height`, the clearance or the retract, is the form's own and has been waiting for the
    /// vise long enough to say so.
    pub(crate) fn still_reading(&self, height: Height) -> bool {
        let filled = if height == Height::Clearance { &self.filled.clearance } else { &self.filled.retract };
        self.clear.reading_long() && filled.as_deref() == Some(height.text(self))
    }

    /// The clearance and retract over what the engine says stands highest, where nobody typed one
    /// (a box left blank counts, once nobody is `typing`). Returns whether it said.
    pub(crate) fn take_clear(&mut self, doc: &Document, typing: bool) -> bool {
        use crate::manufacture_clear_heights::height;
        if !self.strategy.has_passes() {
            return false;
        }
        let Some(over) = self.clear.answer().and_then(|c| Some((c.clearance.as_ref()?, c.retract.as_ref()?))) else { return false };
        let (clearance, retract) = self.above(doc);
        let retract = height(over.1, retract);
        let clearance = height(over.0, clearance).max(retract);
        // A clearance someone typed or measured from a jaw brings the retract down with it, as long
        // as it still clears what stands there: over it nothing would be cut.
        let own = self.filled.clearance.as_deref() != Some(self.clearance.as_str()) || self.heights_from.chosen(Height::Clearance);
        let own = own.then(|| self.eval(doc, &self.clearance, ValueKind::Length).ok()).flatten();
        let retract = own.filter(|c| *c > height(over.1, 0.0)).map_or(retract, |c| c.min(retract));
        drive(&mut self.clearance, &mut self.filled.clearance, length_input::shown(doc, clearance), typing);
        drive(&mut self.retract, &mut self.filled.retract, length_input::shown(doc, retract), typing);
        true
    }

    /// Show the feed when not cutting the cutting feed works out to, unless one was typed.
    fn follow_cutting_feed(&mut self, doc: &Document) {
        if !self.free_feed_typed
            && let Ok(cutting) = self.read_speed(doc, SpeedBox::CuttingFeed)
        {
            self.put_speed(doc, SpeedBox::FreeFeed, worked_out_free_feed(cutting));
        }
    }

    /// What the Bottom box stands for as a height: its text, or the deepest pick's own bottom while
    /// it says that each hole goes to its own.
    pub(crate) fn bottom_text(&self) -> &str {
        match &self.bottoms {
            Some(b) if self.bottom.trim() == tr!("ui.cam_op_hint_each_hole") => &b.deepest,
            _ => &self.bottom,
        }
    }

    /// The operation's kind as the program takes it, or why it cannot be made.
    /// A typed value, which may use the operation's tool's sizes: `-flute + .02` is .020 above the
    /// end of the flutes (George, 2026-12-09). Bare numbers beside a tool word are in the design's
    /// unit, as they are alone.
    pub(crate) fn eval(&self, doc: &Document, text: &str, kind: ValueKind) -> solidcraft_engine::doc::Result<f64> {
        eval_with_tool(doc, doc.manufacture.tool(&self.tool), text, kind)
    }

    /// The number of passes the Passes box asks for; `None`: as many as clear the hole. A boss
    /// has no such row, so what is left in the box never stops its Save.
    fn bore_passes_wanted(&self) -> Result<Option<u32>, String> {
        let text = self.bore_passes.trim();
        if text.is_empty() || text.to_lowercase() == tr!("ui.cam_op_bore_passes_all").to_lowercase() {
            return Ok(None);
        }
        match text.parse::<u32>().ok().filter(|n| (1..=MAX_BORE_PASSES).contains(n)) {
            Some(n) => Ok(Some(n)),
            None if !self.internal => Ok(None),
            None => Err(tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_bore_passes"), reason = text)),
        }
    }

    /// Sets what the probe measures to what measures the picked `faces`. A type chosen by hand (an
    /// angle, or a web with one wall picked yet) stays while it fits them, and one the picks set
    /// stays where no type does.
    pub(crate) fn measure_by(&mut self, faces: &ProbeFaces) {
        if self.probe_kind_picked != Some(self.probe_kind)
            && let Some(by_hand) = PROBE_KINDS.get(self.probe_kind)
        {
            if faces.fit(*by_hand) {
                return;
            }
            // An angle asked for along the other axis: the wall says which.
            let other = match by_hand {
                ProbeKind::AngleX => Some(ProbeKind::AngleY),
                ProbeKind::AngleY => Some(ProbeKind::AngleX),
                _ => None,
            };
            let other = other.filter(|k| faces.fit(*k)).and_then(|k| PROBE_KINDS.iter().position(|p| *p == k));
            if let Some(at) = other {
                self.probe_kind = at;
                return;
            }
        }
        let sizes = self.strategy == StrategyChoice::ProbeGeometry;
        let kind = faces.kind().filter(|k| !sizes || k.measures_size());
        if let Some(at) = kind.and_then(|kind| PROBE_KINDS.iter().position(|k| *k == kind)) {
            (self.probe_kind, self.probe_kind_picked) = (at, Some(at));
        }
    }

    /// What the part's picked faces are to a probe, once read.
    fn part_faces(&self) -> Option<&ProbeFaces> {
        self.probe_faces.as_ref().filter(|(of, _)| *of == self.geometry).and_then(|(_, faces)| faces.as_ref())
    }

    /// The types the Type list offers, as indexes into [`PROBE_KINDS`]: only those that measure what
    /// is picked, or a stock with no side of it picked. Empty: nothing is picked, or no one type measures it all.
    pub(crate) fn kinds_offered(&self, stock: Option<&Stock>) -> Vec<usize> {
        let sizes = self.strategy == StrategyChoice::ProbeGeometry;
        let now = PROBE_KINDS.get(self.probe_kind).copied();
        let faces = if self.probe_on.on_part() {
            if self.geometry.is_empty() {
                return Vec::new();
            }
            self.part_faces()
        } else {
            self.probe_on.faces()
        };
        let fits: Vec<ProbeKind> = match faces {
            // One chosen before that still wants another wall stays, so what a saved one is shows.
            Some(faces) => faces.kinds().into_iter().chain(now.filter(|k| faces.fit(*k))).collect(),
            None if self.probe_on.whole_stock() => {
                let round = matches!(stock, Some(Stock::Cylinder { .. } | Stock::Tube { .. }));
                // A saved one stays as it is: by walls of the part, or on a bar that isn't what its
                // typed stock says, one lying down or cut by an earlier setup.
                let kept = |k: &ProbeKind| self.probe_on.by_part_walls() || k.found_on_stock();
                whole_stock_kinds(round).iter().copied().chain(now.filter(kept)).collect()
            }
            // Not read yet, or it can't be: what it is stays as it is.
            None => now.into_iter().collect(),
        };
        let offered = |k: &ProbeKind| fits.contains(k) && (!sizes || k.measures_size() || now == Some(*k));
        PROBE_KINDS.iter().enumerate().filter(|(_, k)| offered(k)).map(|(i, _)| i).collect()
    }

    /// The picks that measure the top and the middle in one go, and whether they are what is picked
    /// now: on the stock, or round a top of the part picked by itself.
    pub(crate) fn top_and_center(&self, bar: Option<&Stock>) -> Option<(TopAndCenter, bool)> {
        if self.strategy != StrategyChoice::Probe {
            return None;
        }
        if !self.probe_on.on_part() {
            // The stock's sides go by the setup's axes, not a tilted plane's.
            return self.probe_on.top_and_center(bar.filter(|_| self.plane().is_none())).map(|(picks, now)| (TopAndCenter::Stock(picks), now));
        }
        let (top, walls) = self.probe_round_top.as_ref()?;
        let all: Vec<String> = std::iter::once(top).chain(walls).cloned().collect();
        let now = all.len() == self.geometry.len() && all.iter().all(|r| self.geometry.contains(r));
        (now || self.geometry == all[..1]).then_some((TopAndCenter::Part(all), now))
    }

    /// Picks the top and the walls round it, or with a type of [`PROBE_KINDS`] goes back to the top
    /// alone, or the whole stock.
    pub(crate) fn pick_top_and_center(&mut self, picks: TopAndCenter, instead: Option<usize>) {
        let round = match &picks {
            TopAndCenter::Stock(p) => p.len() == 2,
            TopAndCenter::Part(p) => p.len() == 2,
        };
        match picks {
            TopAndCenter::Stock(p) => self.probe_on.pick_all(if instead.is_some() { Vec::new() } else { p }),
            TopAndCenter::Part(mut p) => {
                if instead.is_some() {
                    p.truncate(1);
                }
                self.geometry = p;
            }
        }
        let middle = if round { ProbeKind::Boss } else { ProbeKind::RectBoss };
        if let Some(at) = instead.or_else(|| PROBE_KINDS.iter().position(|k| *k == middle)) {
            (self.probe_kind, self.probe_kind_picked) = (at, Some(at));
        }
    }

    /// Whether what to cut is still to be picked: there is nothing to make a toolpath of.
    pub(crate) fn nothing_picked(&self) -> bool {
        self.kept_kind.is_none()
            && !matches!(self.strategy.geometry(), Geometry::None | Geometry::Surface | Geometry::Surfaces)
            && self.geometry.is_empty()
    }

    /// Whether `refused`, what this form's Save said, still holds. A warning that the same Save
    /// again goes past stays up until then.
    fn still_refused(&self, doc: &Document, refused: &str) -> bool {
        self.ask_again.as_deref() == Some(refused) || self.save_command(doc).is_err_and(|why| why == refused)
    }

    /// Whether the probe measures the stock with nothing to pick (`ProbeKind::found_on_stock`).
    pub(crate) fn stock_alone(&self) -> bool {
        self.probe_on.whole_stock() && PROBE_KINDS.get(self.probe_kind).is_some_and(|k| k.found_on_stock())
    }

    pub(crate) fn kind(&self, doc: &Document) -> Result<Value, String> {
        if let Some(kept) = &self.kept_kind {
            return serde_json::to_value(kept).map_err(|e| e.to_string());
        }
        let len = |text: &str, label: String| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = &label, reason = &e.to_string()))
        };
        if self.strategy.is_probe()
            && !self.stock_alone()
            && let Some(need) = self.probe_on.needs(self.geometry.is_empty())
        {
            return Err(need.to_string());
        }
        if self.nothing_picked() {
            return Err(match self.strategy.geometry() {
                Geometry::Edges => tr!("ui.cam_op_need_edges").to_string(),
                Geometry::Floors => tr!("ui.cam_op_need_floors_or_edges").to_string(),
                _ => tr!("ui.cam_op_need_holes").to_string(),
            });
        }
        let passes = || -> Result<Passes, String> {
            let ramp_angle = if self.ramp {
                let a = self
                    .eval(doc, &self.ramp_angle, ValueKind::Angle)
                    .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_ramp_angle"), reason = &e.to_string()))?;
                Some(a)
            } else {
                None
            };
            let base = self.saved_passes.clone().unwrap_or_else(blank_passes);
            let top = len(&self.top, tr!("ui.cam_op_top").to_string())?;
            let bottom = len(self.bottom_text(), tr!("ui.cam_op_bottom").to_string())?;
            // A contour's stepdown left alone is saved as 0: one pass at full depth (George,
            // 2026-12-07), or as few even ones as the tool's flutes reach (2026-12-23).
            let stepdown = match self.strategy {
                StrategyChoice::Contour if self.stepdown_left_alone() => 0.0,
                StrategyChoice::Contour => len(&self.stepdown, tr!("ui.cam_op_stepdown").to_string())?.max(0.0),
                // A bore drops by its pitch and shows no stepdown: keep what was saved (Bench Ben).
                StrategyChoice::Bore => base.stepdown,
                _ => len(&self.stepdown, tr!("ui.cam_op_stepdown").to_string())?,
            };
            let clearance_height = len(&self.clearance, tr!("ui.cam_op_clearance").to_string())?;
            let retract_height = len(&self.retract, tr!("ui.cam_op_retract").to_string())?;
            // Saved before the engine said what stands highest too: the next form opened fills it in.
            let ours = |text: &String, filled: &Option<String>| filled.as_ref() == Some(text);
            // A bore's holes each go to their own bottom, not all to the deepest, until one is typed.
            let follows = [
                ours(&self.top, &self.filled.top),
                ours(&self.bottom, &self.filled.bottom),
                ours(&self.clearance, &self.filled.clearance),
                ours(&self.retract, &self.filled.retract),
            ];
            Ok(Passes {
                height_refs: crate::manufacture_height_from::refs(doc, self, [top, bottom, clearance_height, retract_height], follows),
                top,
                bottom,
                stepdown,
                stepover: len(&self.stepover, tr!("ui.cam_op_stepover").to_string())?,
                radial_stock_to_leave: len(&self.radial_stock, tr!("ui.cam_op_radial_stock").to_string())?,
                axial_stock_to_leave: len(&self.axial_stock, tr!("ui.cam_op_axial_stock").to_string())?,
                clearance_height,
                retract_height,
                ramp_angle,
                lead_radius: len(&self.lead_radius, tr!("ui.cam_op_lead_radius").to_string())?,
                ..base
            })
        };
        let geometry = self.geometry.clone();
        let strategy = match self.strategy {
            StrategyChoice::Face => Strategy::Face { passes: passes()?, ends: self.saved_face_ends(doc) },
            StrategyChoice::Contour => {
                let whole = |text: &str, label: &str| -> Result<u32, String> {
                    text.trim().parse::<u32>().map_err(|_| tr!("ui.cam_op_bad_value", field = label, reason = text.trim()))
                };
                let stepovers = whole(&self.rough_passes, tr!("ui.cam_op_rough_passes"))?;
                let finish_passes = whole(&self.finish_passes, tr!("ui.cam_op_finish_passes"))?;
                let finish_stepover = if finish_passes > 0 { len(&self.finish_stepover, tr!("ui.cam_op_finish_stepover").to_string())? } else { 0.0 };
                Strategy::Contour2d {
                    sides: self.loop_sides(&geometry),
                    edges: geometry,
                    passes: passes()?,
                    side: SIDES.get(self.side).copied().unwrap_or(Side::Outside),
                    stepovers,
                    finish_passes,
                    finish_stepover,
                    tabs: self.contour_tabs.tabs(|text| self.eval(doc, text, ValueKind::Length))?,
                    entry: self.contour_entry,
                    open_chain: self.contour_open_chain,
                }
            }
            StrategyChoice::Pocket => Strategy::Pocket2d { faces: geometry, passes: passes()?, rest: self.rest },
            StrategyChoice::Adaptive => Strategy::Adaptive2d {
                faces: geometry,
                passes: passes()?,
                optimal_load: len(&self.optimal_load, tr!("ui.cam_op_optimal_load").to_string())?,
                from_outside: self.from_outside,
                heavy_bite: HEAVY_BITES.get(self.heavy_bite).copied().unwrap_or_default(),
                rest: self.rest,
            },
            StrategyChoice::ThreadMill => self.thread_mill(doc, geometry)?,
            StrategyChoice::Bore => {
                let finishing_passes = self
                    .bore_finish
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_bore_finish"), reason = self.bore_finish.trim()))?;
                // The driven 10% of the tool is saved as no pitch, so it keeps following the tool.
                let driven = self.filled.bore_pitch.as_deref() == Some(self.bore_pitch.as_str());
                let pitch = if driven || self.bore_pitch.trim().is_empty() {
                    None
                } else {
                    Some(len(&self.bore_pitch, tr!("ui.cam_op_bore_pitch").to_string())?)
                };
                Strategy::Bore {
                    holes: geometry,
                    internal: self.internal,
                    passes: passes()?,
                    pitch,
                    radial_passes: self.bore_passes_wanted()?,
                    finishing_passes,
                    spring_pass: self.spring_pass,
                    direction: BORE_DIRECTIONS.get(self.bore_direction).copied().unwrap_or_default(),
                }
            }
            StrategyChoice::Trace => {
                let chamfer = if self.trace_chamfer {
                    Some(TraceChamfer { width: len(&self.chamfer_width, tr!("ui.cam_op_chamfer_width").to_string())?, tip_offset: 0.0 })
                } else {
                    None
                };
                Strategy::Trace {
                    curves: geometry,
                    passes: passes()?,
                    axial_offset: self
                        .eval(doc, &self.axial_offset, ValueKind::Length)
                        .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_axial_offset"), reason = &e.to_string()))?,
                    chamfer,
                }
            }
            StrategyChoice::Probe | StrategyChoice::ProbeGeometry => Strategy::Probe(self.probe(doc, geometry)?),
            StrategyChoice::Adaptive3d => {
                let cap_openings = self.cap(doc)?;
                let optimal_load = len(&self.optimal_load, tr!("ui.cam_op_optimal_load").to_string())?;
                let (tolerance, boundary, surfaces) = self.surfaces(doc)?;
                // Each level is cleared at `passes.stepover` radial width: the load.
                let passes = Passes { stepover: optimal_load, ..passes()? };
                let fine_stepdown = if self.step_up {
                    let f = self
                        .eval(doc, &self.fine_stepdown, ValueKind::Length)
                        .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_fine_stepdown"), reason = &e.to_string()))?;
                    if !(f.is_finite() && f > 0.0) {
                        return Err(tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_fine_stepdown"), reason = &trim_number(f)).to_string());
                    }
                    Some(f)
                } else {
                    None
                };
                Strategy::Adaptive3d {
                    faces: geometry,
                    passes,
                    optimal_load,
                    tolerance,
                    boundary,
                    surfaces,
                    rest: self.rest_3d,
                    fine_stepdown,
                    flats: self.flats,
                    cap_openings,
                    cover_undrilled: self.cover_undrilled,
                }
            }
            StrategyChoice::Parallel => {
                let cap_openings = self.cap(doc)?;
                let angle = self
                    .eval(doc, &self.parallel_angle, ValueKind::Angle)
                    .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_parallel_angle"), reason = &e.to_string()))?;
                let (tolerance, boundary, surfaces) = self.surfaces(doc)?;
                let direction = CUT_DIRECTIONS.get(self.cut_direction).copied().unwrap_or_default();
                let (slope_from, slope_to) = self.slopes(doc)?;
                Strategy::Parallel3d {
                    faces: geometry,
                    passes: passes()?,
                    angle,
                    tolerance,
                    boundary,
                    surfaces,
                    direction,
                    boundary_by: self.boundary_by,
                    slope_from,
                    slope_to,
                    cap_openings,
                    cover_undrilled: self.cover_undrilled,
                }
            }
            StrategyChoice::SteepShallow => {
                if self.slope.trim().is_empty() {
                    return Err(tr!("ui.cam_op_need_slope").to_string());
                }
                let slope = self
                    .eval(doc, &self.slope, ValueKind::Angle)
                    .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_slope"), reason = &e.to_string()))?;
                let (tolerance, boundary, surfaces) = self.surfaces(doc)?;
                let direction = CUT_DIRECTIONS.get(self.cut_direction).copied().unwrap_or_default();
                let SteepExtras { cusp, overlap, shallow_angle, edge_band } = self.steep_extras;
                let cap_openings = self.cap(doc)?;
                let (slope_from, slope_to) = self.slopes(doc)?;
                Strategy::SteepShallow3d {
                    faces: geometry,
                    passes: passes()?,
                    slope,
                    tolerance,
                    boundary,
                    surfaces,
                    direction,
                    cusp,
                    overlap,
                    shallow_angle,
                    edge_band,
                    boundary_by: self.boundary_by,
                    slope_from,
                    slope_to,
                    shallow_passes: self.shallow_passes,
                    spiral: self.spiral,
                    cap_openings,
                    cover_undrilled: self.cover_undrilled,
                }
            }
            StrategyChoice::Slot => Strategy::Slot { edges: geometry, passes: passes()? },
            StrategyChoice::Chamfer => {
                let width = len(&self.chamfer_width, tr!("ui.cam_op_chamfer_width").to_string())?;
                Strategy::Chamfer2d {
                    // Saved before Width meant the extra past a modelled chamfer: kept so unless the
                    // length itself changed (retyping it, in other units, or as the form shows it to six
                    // places of an inch, is no change).
                    past_model: self.chamfer_width_saved_old.is_none_or(|old| (old - width).abs() > SAME_WIDTH_MM),
                    edges: geometry,
                    width,
                    tip_offset: len(&self.tip_offset, tr!("ui.cam_op_tip_offset").to_string())?,
                    // A new one leads on and off by the tool's size (George, 2026-12-07); an edited one
                    // keeps what it was saved with.
                    leads: match self.chamfer_leads {
                        Some(saved) => saved,
                        None => {
                            doc.manufacture.tool(&self.tool).map(|t| Leads { radius: self.lead_share() * t.diameter, ..Leads::for_tool(t.diameter) })
                        }
                    },
                    profile: self.chamfer_profile,
                    cusp: self.chamfer_cusp,
                    open_chain: self.contour_open_chain,
                }
            }
            StrategyChoice::Engrave => Strategy::Engrave(self.engrave(doc)?),
            StrategyChoice::Drill => {
                let peck = || len(&self.peck, tr!("ui.cam_op_peck").to_string());
                let dwell = || {
                    self.eval(doc, &self.dwell, ValueKind::Unitless)
                        .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_dwell"), reason = &e.to_string()))
                };
                let cycle = match CYCLES.get(self.cycle).copied().unwrap_or("drill") {
                    "peck" => DrillCycle::Peck { peck: peck()? },
                    "chip_break" => DrillCycle::ChipBreak { peck: peck()? },
                    "tap" => DrillCycle::Tap { rigid: self.rigid },
                    "bore" => DrillCycle::Bore { dwell_s: dwell()? },
                    _ => DrillCycle::Drill { dwell_s: dwell()? },
                };
                let chamfer = if self.hole_chamfer {
                    // A tap can't chamfer; the form hides it while the box is ticked.
                    if matches!(cycle, DrillCycle::Tap { .. }) {
                        return Err(tr!("ui.cam_op_hole_chamfer_no_tap").to_string());
                    }
                    let label = if self.hole_chamfer_by == 1 { tr!("ui.cam_op_hole_chamfer_diameter") } else { tr!("ui.cam_op_hole_chamfer_width") };
                    let size = len(&self.hole_chamfer_size, label.to_string())?;
                    if size <= 0.0 {
                        return Err(tr!("ui.cam_op_bad_value", field = label, reason = self.hole_chamfer_size.trim()).to_string());
                    }
                    Some(if self.hole_chamfer_by == 1 { HoleChamfer::TopDiameter { diameter: size } } else { HoleChamfer::Width { width: size } })
                } else {
                    None
                };
                let above = len(&self.drill_feed_height, tr!("ui.cam_op_drill_feed_height").to_string())?;
                if above <= 0.0 {
                    let label = tr!("ui.cam_op_drill_feed_height");
                    return Err(tr!("ui.cam_op_bad_value", field = label, reason = self.drill_feed_height.trim()).to_string());
                }
                let as_saved = self.drill_feed_height_unset && (above - DEFAULT_DRILL_FEED_HEIGHT).abs() < 1e-3;
                Strategy::Drill {
                    holes: geometry,
                    cycle,
                    chamfer,
                    tip_through: self.tip_through,
                    break_through: len(&self.break_through, tr!("ui.cam_op_break_through").to_string())?,
                    to_stock_bottom: self.drill_depth == 1,
                    bottom_face: self.drill_bottom_face.clone(),
                    feed_height: (!as_saved).then_some(above),
                }
            }
        };
        let kind = match (self.orientation, self.work_plane) {
            (0, _) => OperationKind::ThreeAxis(strategy),
            (_, Some((origin, x_axis, z_axis))) => OperationKind::Positional { origin, x_axis, z_axis, strategy },
            (_, None) => return Err(tr!("ui.cam_op_plane_none").to_string()),
        };
        serde_json::to_value(kind).map_err(|e| e.to_string())
    }

    /// The probing the form describes; the feed is per minute in the design's unit, as the
    /// other feeds.
    fn probe(&self, doc: &Document, target: Vec<String>) -> Result<Probe, String> {
        let len = |text: &str, label: &str| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = label, reason = &e.to_string()))
        };
        let probe = PROBE_KINDS.get(self.probe_kind).copied().unwrap_or(ProbeKind::SurfaceZ);
        let sizes = self.strategy == StrategyChoice::ProbeGeometry;
        // Two sizes in one operation (a rectangle) are only checked: correcting the tool from both
        // would move it twice, and the choice is not shown on them.
        let update = if !sizes {
            ProbeUpdate::WorkOffset
        } else if self.probe_corrects && probe.corrects_tool() {
            if self.probe_update_tool.trim().is_empty() {
                return Err(tr!("ui.cam_op_probe_update_no_tool").to_string());
            }
            ProbeUpdate::ToolOffset {
                tool: self.probe_update_tool.clone(),
                null_band: len(&self.probe_null_band, tr!("ui.cam_op_probe_null_band"))?,
                limit: len(&self.probe_limit, tr!("ui.cam_op_probe_limit"))?,
            }
        } else {
            ProbeUpdate::CheckSize { tolerance: len(&self.probe_size_tolerance, tr!("ui.cam_op_probe_size_tolerance"))? }
        };
        let (target, picks) = self.probe_on.saved(target);
        Ok(Probe {
            probe,
            target,
            overtravel: len(&self.overtravel, tr!("ui.cam_op_overtravel"))?,
            feed: self
                .read_speed(doc, SpeedBox::ProbeFeed)
                .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_probe_feed"), reason = &e.to_string()))?,
            clearance: len(&self.probe_clearance, tr!("ui.cam_op_probe_clearance"))?,
            from_stock: self.probe_on.whole_stock(),
            picks,
            stock_left: if sizes { len(&self.probe_stock_left, tr!("ui.cam_op_probe_stock_left"))? } else { 0.0 },
            update,
            angle: self.probe_angle,
            print: self.probe_print,
            depth: if self.probe_depth_typed && probe != ProbeKind::SurfaceZ {
                Some(len(&self.probe_depth, tr!("ui.cam_op_probe_depth"))?)
            } else {
                None
            },
        })
    }

    /// What a saved toolpath does over the part's holes and openings.
    fn read_holes(&mut self, doc: &Document, cap: Option<f64>, cover: bool) {
        self.cover_undrilled = cover;
        self.cap_holes = cap.is_some();
        if let Some(w) = cap {
            self.cap_width = length_input::shown(doc, w);
            self.filled.cap_width = None;
        }
    }

    /// The widest opening to ride over, when the box is ticked.
    fn cap(&self, doc: &Document) -> Result<Option<f64>, String> {
        if !self.cap_holes {
            return Ok(None);
        }
        let bad = |reason: &str| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_cap_width"), reason = reason).to_string();
        let w = self.eval(doc, &self.cap_width, ValueKind::Length).map_err(|e| bad(&e.to_string()))?;
        if !(w.is_finite() && w > 0.0) {
            return Err(bad(&trim_number(w)));
        }
        Ok(Some(w))
    }

    /// A 3D operation's tolerance, boundary and surface groups as the form describes them. A
    /// boundary of faces with none picked, or a group with no faces, is refused with what to do.
    fn surfaces(&self, doc: &Document) -> Result<(f64, Boundary3d, Vec<SurfaceGroup>), String> {
        let len = |text: &str, label: &str| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = label, reason = &e.to_string()))
        };
        let tolerance = len(&self.tolerance, tr!("ui.cam_op_tolerance"))?;
        let boundary = match (self.boundary, &self.boundary_region) {
            (1, _) if self.boundary_faces.is_empty() => return Err(tr!("ui.cam_op_need_boundary_faces").to_string()),
            (1, _) => Boundary3d::Faces { faces: self.boundary_faces.clone() },
            (2, _) => Boundary3d::Part,
            (3, Some(loops)) => Boundary3d::Region { loops: loops.clone() },
            (3, None) => self.boundary_picks.clone().unwrap_or_default(),
            _ => Boundary3d::Stock,
        };
        let mut surfaces = Vec::new();
        for (i, g) in self.groups.iter().enumerate() {
            let number = (i + 1).to_string();
            if g.faces.is_empty() {
                return Err(tr!("ui.cam_op_need_group_faces", group = &number));
            }
            let role = match ROLES.get(g.role).copied().unwrap_or("avoid") {
                "cut" => SurfaceRole::Cut {
                    radial_stock_to_leave: len(&g.first, tr!("ui.cam_op_radial_stock"))?,
                    axial_stock_to_leave: len(&g.second, tr!("ui.cam_op_axial_stock"))?,
                },
                "ride" => SurfaceRole::Ride { offset: len(&g.first, tr!("ui.cam_op_group_offset"))? },
                _ => SurfaceRole::Avoid { clearance: len(&g.first, tr!("ui.cam_op_group_clearance"))? },
            };
            surfaces.push(SurfaceGroup { faces: g.faces.clone(), role });
        }
        Ok((tolerance, boundary, surfaces))
    }

    /// The thread milling the form describes. A named thread gives the pitch, starts, hand and
    /// (unless one is typed) the major diameter, read through the app's thread service; the
    /// strategy reads only numbers. Empty optional boxes are left to the thread or the hole.
    fn thread_mill(&self, doc: &Document, holes: Vec<String>) -> Result<Strategy, String> {
        let len = |text: &str, label: &str| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = label, reason = &e.to_string()))
        };
        let maybe =
            |text: &str, label: &str| -> Result<Option<f64>, String> { if text.trim().is_empty() { Ok(None) } else { len(text, label).map(Some) } };
        let whole = |text: &str, label: &str| -> Result<u32, String> {
            text.trim().parse::<u32>().map_err(|_| tr!("ui.cam_op_bad_value", field = label, reason = text.trim()))
        };
        // A box still holding what the form put there is saved as automatic: blank.
        fn typed<'a>(text: &'a str, filled: &Option<String>) -> &'a str {
            if filled.as_deref() == Some(text) { "" } else { text }
        }
        let filled = &self.filled;
        let name = self.thread.trim();
        let named = named_thread(name);
        if !name.is_empty() && named.is_none() {
            return Err(tr!("ui.cam_op_thread_unread", thread = name).to_string());
        }
        if let Some(t) = &named
            && !on_side(t, self.internal)
        {
            return Err(if self.internal {
                tr!("ui.cam_op_thread_not_hole", thread = name)
            } else {
                tr!("ui.cam_op_thread_not_shaft", thread = name)
            });
        }
        let major = maybe(typed(&self.major, &filled.major), tr!("ui.cam_op_major"))?;
        let (pitch, starts, hand, major) = match &named {
            Some(t) => (t.pitch, t.starts, if t.left_hand { ThreadHand::Left } else { ThreadHand::Right }, major.or(Some(t.major_diameter))),
            None => (
                len(&self.pitch, tr!("ui.cam_op_pitch"))?,
                whole(&self.starts, tr!("ui.cam_op_starts"))?,
                HANDS.get(self.hand).copied().unwrap_or_default(),
                major,
            ),
        };
        let teeth_per_step = Some(typed(&self.teeth_per_step, &filled.teeth_per_step)).filter(|t| !t.trim().is_empty());
        let teeth_per_step = teeth_per_step.map(|t| whole(t, tr!("ui.cam_op_teeth_per_step"))).transpose()?;
        Ok(Strategy::ThreadMill {
            holes,
            internal: self.internal,
            pitch,
            thread: named.map(|_| name.to_string()),
            hand,
            starts,
            major_diameter: major,
            thread_depth: maybe(typed(&self.thread_depth, &filled.thread_depth), tr!("ui.cam_op_thread_depth"))?,
            top: maybe(typed(&self.thread_top, &filled.thread_top), tr!("ui.cam_op_thread_top"))?,
            bottom: maybe(typed(&self.thread_bottom, &filled.thread_bottom), tr!("ui.cam_op_thread_bottom"))?,
            teeth_per_step,
            radial_passes: whole(&self.radial_passes, tr!("ui.cam_op_radial_passes"))?,
            spring_pass: self.spring_pass,
            direction: DIRECTIONS.get(self.direction).copied().unwrap_or_default(),
            feed_at: self.thread_feed_at,
        })
    }

    /// The engraving the form describes. Text and digits are checked by the program as the
    /// control's cycle would; here only that the values read.
    pub(crate) fn engrave(&self, doc: &Document) -> Result<Engrave, String> {
        let len = |text: &str, label: &str| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = label, reason = &e.to_string()))
        };
        let content = if self.serial {
            let digits = self
                .digits
                .trim()
                .parse::<u8>()
                .map_err(|_| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_digits"), reason = self.digits.trim()))?;
            EngraveContent::SerialNumber { digits }
        } else {
            if self.text.trim().is_empty() {
                return Err(tr!("ui.cam_op_need_text").to_string());
            }
            if let Some(bad) = cannot_engrave(&self.text) {
                return Err(tr!("ui.cam_op_engrave_bad_chars", chars = &bad).to_string());
            }
            EngraveContent::Text { text: self.text.trim().to_string() }
        };
        let angle = self
            .eval(doc, &self.angle, ValueKind::Angle)
            .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_angle"), reason = &e.to_string()))?;
        Ok(Engrave {
            content,
            start: [len(&self.start_x, tr!("ui.cam_op_start_x"))?, len(&self.start_y, tr!("ui.cam_op_start_y"))?],
            top: len(&self.engrave_top, tr!("ui.cam_op_face_height"))?,
            face: self.geometry.first().cloned(),
            height: len(&self.letter_height, tr!("ui.cam_op_letter_height"))?,
            depth: len(&self.depth, tr!("ui.cam_op_depth"))?,
            angle,
            clearance: len(&self.engrave_clearance, tr!("ui.cam_op_engrave_clearance"))?,
            sharp_corners: self.sharp_corners,
        })
    }

    /// What Save asks about before keeping an engraving that is deep or tall (George's add-in's
    /// limits), or `None`.
    pub(crate) fn engrave_warning(&self, doc: &Document) -> Option<String> {
        if self.strategy != StrategyChoice::Engrave || self.kept_kind.is_some() {
            return None;
        }
        let e = self.engrave(doc).ok()?;
        let mut why = Vec::new();
        if e.depth > ENGRAVE_DEEP + 1e-9 {
            why.push(tr!("ui.cam_op_engrave_deep", depth = &length_input::shown(doc, e.depth), limit = &length_input::shown(doc, ENGRAVE_DEEP)));
        }
        if e.height > ENGRAVE_TALL + 1e-9 {
            why.push(tr!("ui.cam_op_engrave_tall", height = &length_input::shown(doc, e.height), limit = &length_input::shown(doc, ENGRAVE_TALL)));
        }
        if why.is_empty() { None } else { Some(tr!("ui.cam_op_ask_again", why = &why.join(" "))) }
    }

    /// The work plane the geometry, heights and engraving start are in: `None` for the setup's
    /// WCS.
    pub(crate) fn plane(&self) -> Option<&Plane> {
        if self.orientation == 0 { None } else { self.work_plane.as_ref() }
    }

    /// Change the tool orientation to `orientation` with `plane` (`None` for the WCS). Picks
    /// made for another tool axis no longer fit, so they are cleared, and the heights start from
    /// the plane (its origin is on the picked face) until they are measured again.
    pub(crate) fn take_plane(&mut self, doc: &Document, orientation: usize, plane: Option<Plane>) {
        let before = self.plane().copied();
        self.orientation = orientation;
        self.work_plane = if orientation == 0 { None } else { plane };
        if orientation == 0 {
            self.plane_face = None;
            self.plane_x_edge = None;
            self.plane_flip = false;
            self.plane_info = None;
            self.plane_out_of_reach = false;
            self.plane_note = None;
        }
        let after = self.plane().copied();
        if before == after {
            return;
        }
        if !self.geometry.is_empty() {
            self.geometry.clear();
            self.note = Some(tr!("ui.cam_op_plane_picks_cleared").to_string());
        }
        // What the picks are is a question of the tool axis, the same faces picked again included.
        self.probe_kind_for.clear();
        (self.probe_faces, self.probe_round_top) = (None, None);
        self.probe_on.read_again();
        if after.is_some() {
            let len = |mm: f64| length_input::shown(doc, mm);
            self.top = len(0.0);
            self.engrave_top = len(0.0);
            let (clearance, retract) = self.above(doc);
            self.clearance = len(clearance);
            self.retract = len(retract);
        }
        crate::manufacture_height_from::read_again(self);
    }

    /// The operation as the form holds it now, unsaved, with its setup's id: what a toolpath made
    /// while the form is open is made from (George, 2026-12-09: "it should generate while you have
    /// the operation open"). `None` while a value doesn't read or no tool is picked. An operation
    /// being edited starts from its saved self (id, edits, preset), so OK keeps the same toolpath
    /// key; a new one is `draft`. Nothing is written to the design.
    pub(crate) fn draft(&self, doc: &Document, program: &Value) -> Option<(String, Operation)> {
        if self.choosing == Choosing::First {
            return None;
        }
        let mut form = self.clone();
        // A depth or size warning that asks again on Save doesn't stop the preview.
        form.ask_again = form.engrave_warning(doc);
        let (_, p) = form.command(doc).ok()?;
        let saved = self.editing.as_ref().and_then(|id| {
            let m = program_of(program);
            let (si, oi) = m.find_operation(id)?;
            m.setups.get(si)?.operations.get(oi).cloned()
        });
        let mut v = match saved {
            Some(op) => serde_json::to_value(op).ok()?,
            None => json!({"id": "draft", "name": "", "preset": null, "suppressed": false}),
        };
        let o = v.as_object_mut()?;
        for key in ["tool", "spindle_rpm", "cutting_feed", "plunge_feed", "coolant", "compensation", "kind", "name"] {
            if let Some(x) = p.get(key) {
                o.insert(key.into(), x.clone());
            }
        }
        serde_json::from_value::<Operation>(v).ok().map(|op| (self.setup.clone(), op))
    }

    /// What Save runs: [`OperationForm::command`], naming the boxes that still hold what the
    /// shop's table gave, so the operation remembers where they came from and follows a later
    /// change of its tool or material. The numbers shown are sent with them.
    pub(crate) fn save_command(&self, doc: &Document) -> Result<(&'static str, Value), String> {
        let (id, mut p) = self.command(doc)?;
        let fill = self.held_from_shop(doc);
        if let (Some(folder), false, Some(p)) = (self.shop_feeds.folder(), fill.is_empty(), p.as_object_mut()) {
            p.insert("feeds_folder".into(), json!(folder));
            // The window never waits on the drive for the numbers it already shows.
            let how = if self.shop_feeds.unreachable() { "feeds_folder_away" } else { "feeds_folder_as_read" };
            p.insert(how.into(), json!(true));
            p.insert("fill".into(), json!(fill));
        }
        Ok((id, p))
    }

    /// What to say beside a tap's feeds: the program feeds a tap one pitch a turn whatever is
    /// typed, and a tap with no pitch at the feed typed.
    fn tap_feed_note(&self, doc: &Document) -> Option<String> {
        let tool = doc.manufacture.tool(&self.tool).filter(|t| t.kind == ToolKind::Tap)?;
        if self.strategy != StrategyChoice::Drill || CYCLES.get(self.cycle) != Some(&"tap") {
            return None;
        }
        let Some(pitch) = tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0) else {
            return Some(tr!("ui.cam_op_tap_no_pitch").to_string());
        };
        let feed = pitch * self.typed_rpm(doc)?;
        let typed = self.read_speed(doc, SpeedBox::PlungeFeed).ok()?;
        ((typed - feed).abs() > 5e-3 * feed).then(|| {
            let (shown, unit) = (mm_per_min(doc, feed), length_input::unit(doc));
            tr!("ui.cam_op_tap_feed_is_pitch", feed = &format!("{shown} {unit}/min")).to_string()
        })
    }

    /// The boxes the form filled from the table and nobody typed in since. A feed beside a typed
    /// speed is left out: the command would scale it to that speed, and what is saved must be
    /// what is shown. So are the tool's own values, which would bring its coolant with them.
    fn held_from_shop(&self, doc: &Document) -> Vec<&'static str> {
        let ours = |field: ShopField| {
            let last = ShopField::ALL.iter().position(|f| *f == field).and_then(|i| self.shop_filled.get(i)).and_then(Option::as_ref);
            last == Some(self.shop_text(field))
                && self.shop_value(doc, field).is_some_and(|(v, shown)| v.from != Source::ToolPreset && self.holds_shop(doc, field, &shown))
        };
        let (rpm, cutting) = (ours(ShopField::Rpm), ours(ShopField::CuttingFeed));
        ShopField::ALL
            .into_iter()
            .filter(|f| match f {
                ShopField::CuttingFeed => rpm && cutting,
                ShopField::PlungeFeed => rpm && cutting && ours(*f),
                // A bore drops by its pitch and shows no stepdown: nothing was cut with the table's.
                ShopField::Stepdown => self.strategy != StrategyChoice::Bore && ours(*f),
                f => ours(*f),
            })
            .map(ShopField::key)
            .collect()
    }

    /// Whether the size measured corrects a tool, rather than only being checked.
    fn corrects_tool(&self) -> bool {
        self.probe_corrects && PROBE_KINDS.get(self.probe_kind).is_some_and(|k| k.corrects_tool())
    }

    /// Why the surface speed or chip load being typed can't be read: the speed and feed would be
    /// saved without it.
    fn unread_link(&self) -> Result<(), String> {
        match self.links.unread.iter().flatten().next() {
            Some((label, text)) => Err(tr!("ui.cam_op_bad_value", field = *label, reason = text.trim()).to_string()),
            None => Ok(()),
        }
    }

    /// The compensation's name when it isn't Computer: said while the fold it sits in is closed.
    pub(crate) fn compensation_word(&self) -> Option<&'static str> {
        (self.compensation > 0).then(|| compensation_names(self.strategy).get(self.compensation).copied()).flatten()
    }

    /// The side of the contour pick `pick`.
    pub(crate) fn side_of(&self, pick: &str) -> usize {
        self.sides.get(pick).copied().unwrap_or(self.side)
    }

    /// The loops of `picks` not on [`Self::side`], each under the first of its picks.
    fn loop_sides(&self, picks: &[String]) -> Vec<LoopSide> {
        let later = |i: usize| self.shown.rows.iter().any(|r| r.refs.contains(&i) && r.refs.first() != Some(&i));
        let listed = picks.iter().enumerate().filter(|(i, _)| !later(*i));
        listed
            .filter_map(|(_, pick)| {
                let side = SIDES.get(self.side_of(pick)).copied()?;
                (self.side_of(pick) != self.side).then(|| LoopSide { edge: pick.clone(), side })
            })
            .collect()
    }

    /// Puts the loop of pick row `row` on `side`. Where it is the only one, that is the contour's own.
    pub(crate) fn put_side(&mut self, row: usize, side: usize) {
        if self.shown.rows.len() == 1 {
            self.side = side;
            self.sides.clear();
            return;
        }
        let Some(row) = self.shown.rows.get(row) else { return };
        for pick in row.refs.iter().filter_map(|i| self.geometry.get(*i)) {
            if side == self.side {
                self.sides.remove(pick);
            } else {
                self.sides.insert(pick.clone(), side);
            }
        }
    }

    /// The compensation the form asks for: Computer on a strategy that isn't offered the choice.
    fn compensation(&self) -> Compensation {
        let offered = self.strategy.compensations();
        offered.get(self.compensation).copied().unwrap_or_default()
    }

    /// The speed and feed boxes as they read.
    fn speeds_shown(&self) -> [String; 3] {
        [self.spindle_rpm.clone(), self.cutting_feed.clone(), self.plunge_feed.clone()]
    }

    /// The command and parameters OK runs: `cam.operation.create` for a new operation, else
    /// `cam.operation.update`.
    pub(crate) fn command(&self, doc: &Document) -> Result<(&'static str, Value), String> {
        if self.tool.is_empty() {
            return Err(tr!("ui.cam_op_need_tool").to_string());
        }
        let kind = self.kind(doc)?;
        if let Some(warning) = self.engrave_warning(doc)
            && self.ask_again.as_ref() != Some(&warning)
        {
            return Err(warning);
        }
        let feed = |which: SpeedBox, label: String| {
            self.read_speed(doc, which).map_err(|e| tr!("ui.cam_op_bad_value", field = &label, reason = &e.to_string()))
        };
        let (rpm, cutting, plunge, coolant) = if self.strategy.is_probe() && self.kept_kind.is_none() {
            // A probe is never spun and never wet (the probing plan): its one feed is the probe's.
            // The boxes it does not show are not read, or Save would stop on one nobody can see.
            let probe_feed = feed(SpeedBox::ProbeFeed, tr!("ui.cam_op_probe_feed").to_string())?;
            (0.0, probe_feed, probe_feed, Coolant::Off)
        } else {
            let rpm = self
                .read_speed(doc, SpeedBox::Rpm)
                .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_spindle"), reason = &e.to_string()))?;
            let plunge = feed(SpeedBox::PlungeFeed, tr!("ui.cam_op_plunge_feed").to_string())?;
            // A drill shows one feed, the one down the hole; it stands in for a cutting feed that
            // nothing filled, or Save would stop on a box nobody can see (Vera, 2026-12-23).
            let one_feed = self.strategy == StrategyChoice::Drill && self.kept_kind.is_none() && self.cutting_feed.trim().is_empty();
            let cutting = if one_feed { plunge } else { feed(SpeedBox::CuttingFeed, tr!("ui.cam_op_cutting_feed").to_string())? };
            self.unread_link()?;
            (rpm, cutting, plunge, COOLANTS.get(self.coolant).copied().unwrap_or(Coolant::Off))
        };
        let coolant = serde_json::to_value(coolant).map_err(|e| e.to_string())?;
        // 0: worked out from the cutting feed, so it follows it.
        let free = match self.strategy == StrategyChoice::Adaptive
            && self.free_feed_typed
            && !self.free_feed.trim().is_empty()
            && self.kept_kind.is_none()
        {
            true => feed(SpeedBox::FreeFeed, tr!("ui.cam_op_free_feed").to_string())?,
            false => 0.0,
        };
        let mut p = json!({
            "tool": self.tool,
            "spindle_rpm": rpm,
            "cutting_feed": cutting,
            "plunge_feed": plunge,
            "free_feed": free,
            "coolant": coolant,
            "kind": kind,
        });
        // An imported toolpath keeps the compensation it came with.
        if self.kept_kind.is_none()
            && let Some(o) = p.as_object_mut()
        {
            o.insert("compensation".into(), serde_json::to_value(self.compensation()).map_err(|e| e.to_string())?);
        }
        let name = self.name.trim();
        if !name.is_empty()
            && let Some(o) = p.as_object_mut()
        {
            o.insert("name".into(), json!(name));
        }
        if let Some(saved) = &self.as_saved {
            keep_saved(&saved.op, &mut p);
            // Speeds and feeds are shown rounder than they are saved, so these go by the text.
            for ((key, was), now) in ["spindle_rpm", "cutting_feed", "plunge_feed"].into_iter().zip(&saved.speeds).zip(self.speeds_shown()) {
                if *was == now
                    && !self.strategy.is_probe()
                    && let (Some(v), Some(o)) = (saved.op.get(key), p.as_object_mut())
                {
                    o.insert(key.into(), v.clone());
                }
            }
        }
        match &self.editing {
            Some(op) => {
                if let Some(o) = p.as_object_mut() {
                    o.insert("operation".into(), json!(op));
                }
                Ok(("cam.operation.update", p))
            }
            None => {
                if let Some(o) = p.as_object_mut() {
                    o.insert("setup".into(), json!(self.setup));
                }
                // Saved only when on, and a new one that says nothing starts with it on: no is said.
                if matches!(self.strategy, StrategyChoice::Adaptive3d | StrategyChoice::Parallel | StrategyChoice::SteepShallow)
                    && !self.cover_undrilled
                    && let Some(kind) = p.get_mut("kind")
                {
                    // A tilted one holds its strategy inside.
                    let tilted = kind.get("strategy").is_some_and(Value::is_object);
                    let strategy = if tilted { kind.get_mut("strategy") } else { Some(kind) };
                    if let Some(o) = strategy.and_then(Value::as_object_mut) {
                        o.insert("cover_undrilled".into(), json!(false));
                    }
                }
                Ok(("cam.operation.create", p))
            }
        }
    }
}

/// An operation as the form was opened on it, and what its speed and feed boxes read then.
#[derive(Clone, Debug, PartialEq)]
pub struct AsSaved {
    op: Value,
    speeds: [String; 3],
}

/// Half of the last decimal place a length box shows (a millionth of an inch), in mm, and a hair.
const SHOWN_TO: f64 = 1.3e-5;

/// Puts back each number of `now` that is the saved one but for the box's rounding. Without it,
/// opening a finished toolpath and changing nothing makes it all over again (ShopPC-01,
/// 2026-12-23).
fn keep_saved(saved: &Value, now: &mut Value) {
    match (saved, now) {
        (Value::Object(saved), Value::Object(now)) => {
            for (key, v) in now.iter_mut() {
                if let Some(was) = saved.get(key) {
                    keep_saved(was, v);
                }
            }
        }
        (Value::Array(saved), Value::Array(now)) if saved.len() == now.len() => {
            for (was, v) in saved.iter().zip(now.iter_mut()) {
                keep_saved(was, v);
            }
        }
        (Value::Number(was), now) => {
            if let (Some(a), Some(b)) = (was.as_f64(), now.as_f64())
                && (a - b).abs() <= SHOWN_TO
            {
                *now = Value::Number(was.clone());
            }
        }
        _ => {}
    }
}

/// Passes with nothing set, under the form's values for a new operation. Every field is named, so
/// a field added to the model is a compile error here, never a value silently dropped.
fn blank_passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: 0.0,
        stepdown: 0.0,
        stepover: 0.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 0.0,
        retract_height: 0.0,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
    }
}

impl OperationForm {
    /// The range of slopes to finish, radians from flat.
    fn slopes(&self, doc: &Document) -> Result<(f64, f64), String> {
        use std::f64::consts::FRAC_PI_2;
        let angle = |text: &str| {
            self.eval(doc, text, ValueKind::Angle)
                .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_slopes"), reason = &e.to_string()).to_string())
        };
        let (from, to) = (angle(&self.slope_from)?, angle(&self.slope_to)?);
        // Upright to the last digit, which a file leaves out.
        let to = if (to - FRAC_PI_2).abs() < 1e-9 { FRAC_PI_2 } else { to };
        if from >= 0.0 && from < to && to <= FRAC_PI_2 { Ok((from, to)) } else { Err(tr!("ui.cam_op_bad_slopes").to_string()) }
    }

    fn read_slopes(&mut self, from: f64, to: f64) {
        let shown = |angle: f64| format!("{} deg", trim_number(angle.to_degrees()));
        (self.slope_from, self.slope_to) = (shown(from), shown(to));
    }
}

/// A number as a person would type it: no trailing zeros, no float noise.
pub(crate) fn trim_number(v: f64) -> String {
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" || text.is_empty() { "0".into() } else { text.into() }
}

/// What a selection gave a geometry input: the references, and how many picked items it could
/// not take (the wrong kind for this strategy, or with no name).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Picked {
    pub refs: Vec<String>,
    pub skipped: usize,
    /// Why the first item left out was left out, in shop words, when that can be said.
    pub why: Option<String>,
}

/// Where picks are judged: the session, its model, the setup and the tool orientation's work
/// plane (`None` = the setup's WCS).
pub(crate) struct Level<'a> {
    pub session: &'a solidcraft_engine::Session,
    pub state: &'a solidcraft_engine::doc::ModelState,
    pub setup: &'a str,
    pub plane: Option<&'a Plane>,
    /// Flat walls along the tool axis count as well as round ones (Bore: a slot's or pocket's
    /// walls, bored round their loop).
    pub walls: bool,
}

/// The references `selection` gives a strategy taking `want`, level to the tool orientation:
/// edges at one height along the tool axis by their edge names, flat faces facing up the tool
/// axis (pocket floors, an engraving's face) and round faces along it (holes' walls) by their
/// face names, each on its body. How a face sits comes from its exact surface (the engine's).
pub(crate) fn refs_from_selection(at: &Level, selection: &[Sel], want: Geometry) -> Picked {
    use solidcraft_engine::doc::naming;
    let st = at.state;
    let mut out = Picked::default();
    // The openings taken so far, by their edges: two sides of one selected together are one pick.
    let mut openings: Vec<(&str, Vec<usize>)> = Vec::new();
    for item in selection {
        let named = match (item, want) {
            (Sel::Edge { body, index, .. }, Geometry::Edges) => {
                let level = edge_is_level(st, at.session, at.setup, at.plane, body, *index);
                if !level && out.why.is_none() {
                    out.why = Some(tr!("ui.cam_op_why_edge_not_level").to_string());
                }
                st.body(body).filter(|_| level).and_then(|b| naming::edge_names(b).get(*index).cloned()).map(|n| format_geometry_ref(body, &n))
            }
            (Sel::Face { body, index, .. }, Geometry::Edges) => {
                if out.why.is_none() {
                    let floor = face_level(st, at.session, at.setup, at.plane, body, *index) == FaceLevel::Facing;
                    out.why = Some(if floor { tr!("ui.cam_op_why_floor_for_walls") } else { tr!("ui.cam_op_why_face_for_walls") }.to_string());
                }
                None
            }
            // An edge of an opening stands for its whole closed loop: everything inside it is
            // cleared (2026-12-22: no floor to pick).
            (Sel::Edge { body, index, .. }, Geometry::Floors) => {
                if openings.iter().any(|(b, edges)| b == body && edges.contains(index)) {
                    continue;
                }
                let round = opening_loop(at, body, *index);
                if round.is_none() && out.why.is_none() {
                    let level = edge_is_level(st, at.session, at.setup, at.plane, body, *index);
                    out.why = Some(if level { tr!("ui.cam_op_why_edge_no_loop") } else { tr!("ui.cam_op_why_edge_not_level") }.to_string());
                }
                round.and_then(|round| {
                    let name = naming::edge_names(st.body(body)?).get(*index).cloned()?;
                    openings.push((body.as_str(), round));
                    Some(format_geometry_ref(body, &name))
                })
            }
            (Sel::Face { body, index, .. }, Geometry::Surfaces) => {
                st.body(body).and_then(|b| naming::face_names(b).get(*index).map(|n| format_geometry_ref(body, n)))
            }
            (Sel::Face { body, index, .. }, Geometry::Floors | Geometry::Holes | Geometry::Surface) => st.body(body).and_then(|b| {
                let level = face_level(st, at.session, at.setup, at.plane, body, *index);
                let fits = match want {
                    Geometry::Floors | Geometry::Surface => level == FaceLevel::Facing,
                    _ => level == FaceLevel::Along || (at.walls && is_flat_wall(st, at.session, at.setup, at.plane, body, *index)),
                };
                if !fits && out.why.is_none() {
                    // Floors and an engraving's face say how the face sits; a hole op clicked on
                    // a floor says to click a wall (Verify Vera on #501).
                    out.why = match want {
                        Geometry::Floors | Geometry::Surface => Some(floor_why(at, body, *index)),
                        _ if level == FaceLevel::Facing => Some(tr!("ui.cam_op_why_floor_for_walls").to_string()),
                        _ => None,
                    };
                }
                if fits { naming::face_names(b).get(*index).map(|n| format_geometry_ref(body, n)) } else { None }
            }),
            _ => None,
        };
        match named {
            // One face gives an engraving its height: the first one picked.
            Some(_) if want == Geometry::Surface && !out.refs.is_empty() => out.skipped += 1,
            Some(r) if !out.refs.contains(&r) => out.refs.push(r),
            Some(_) => {}
            None => out.skipped += 1,
        }
    }
    out
}

/// The closed loop at one height edge `edge` lies in, the edges of an opening (or a boss) cleared
/// inside; `None` for an edge that is not level or whose loop does not close.
fn opening_loop(at: &Level, body: &str, edge: usize) -> Option<Vec<usize>> {
    if !edge_is_level(at.state, at.session, at.setup, at.plane, body, edge) {
        return None;
    }
    let round = solidcraft_engine::cmd::manufacture_plane::edge_loop(at.state, at.session, at.setup, at.plane, body, edge);
    if round.len() > 1 {
        return Some(round);
    }
    // One edge all the way round: a round opening.
    let all = at.state.body(body)?.edge_points();
    let (_, points) = all.get(edge)?;
    let (a, b) = (points.first()?, points.last()?);
    (points.len() > 2 && (a.x - b.x).abs().max((a.y - b.y).abs()).max((a.z - b.z).abs()) < 1e-6).then_some(round)
}

/// Why a clicked face is not a floor the tool looks straight down on: not flat, underneath, or
/// how many degrees it is turned from the tool axis (George, 2026-12-10: a click that was not
/// taken said nothing about why).
fn floor_why(at: &Level, body: &str, face: usize) -> String {
    use solidcraft_engine::cmd::manufacture_plane::face_tilt;
    match face_tilt(at.state, at.session, at.setup, at.plane, body, face) {
        None => tr!("ui.cam_op_why_not_flat").to_string(),
        Some(t) if t > std::f64::consts::PI - 1e-6 => tr!("ui.cam_op_why_underneath").to_string(),
        Some(t) => {
            let deg = (t.to_degrees() * 100.0).round() / 100.0;
            // A face a hair off square still says so, rather than "0°".
            if deg == 0.0 { tr!("ui.cam_op_why_tilted_tiny").to_string() } else { tr!("ui.cam_op_why_tilted", angle = &trim_number(deg)).to_string() }
        }
    }
}

/// The selected edges that are a hole's rim: level to the tool orientation and along a round
/// wall that runs with the tool axis, by their edge names (a drill's top-edge chamfer, George
/// 2026-12-07).
pub(crate) fn hole_rims(at: &Level, selection: &[Sel]) -> Vec<String> {
    use solidcraft_engine::doc::naming;
    let st = at.state;
    let mut out = Vec::new();
    for item in selection {
        let Sel::Edge { body, index, .. } = item else { continue };
        let Some(b) = st.body(body) else { continue };
        if !edge_is_level(st, at.session, at.setup, at.plane, body, *index) {
            continue;
        }
        let all = b.edge_points();
        let on_wall = all
            .get(*index)
            .is_some_and(|(faces, _)| faces.iter().any(|f| face_level(st, at.session, at.setup, at.plane, body, *f as usize) == FaceLevel::Along));
        if let Some(n) = naming::edge_names(b).get(*index).filter(|_| on_wall) {
            let r = format_geometry_ref(body, n);
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// The selected flat faces, however they sit, by their face names on their bodies: for picks
/// with no tool axis yet, such as the setup's saw cut (its plane may be any flat face).
pub(crate) fn flat_faces_from_selection(st: &solidcraft_engine::doc::ModelState, selection: &[Sel]) -> Picked {
    use solidcraft_engine::doc::naming;
    use solidcraft_engine::kernel::FaceSurface;
    let mut out = Picked::default();
    for item in selection {
        let named = match item {
            Sel::Face { body, index, .. } => st.body(body).and_then(|b| {
                matches!(solidcraft_engine::cmd::manufacture_true_shape::face_surface(&b.body, *index), Some(FaceSurface::Plane { .. }))
                    .then(|| naming::face_names(b).get(*index).map(|n| format_geometry_ref(body, n)))
                    .flatten()
            }),
            _ => None,
        };
        match named {
            Some(r) if !out.refs.contains(&r) => out.refs.push(r),
            Some(_) => {}
            None => out.skipped += 1,
        }
    }
    out
}

thread_local! {
    /// The thread service's answers the thread mill's rows ask every frame, kept: the last
    /// designation read, the series on each side, and the sizes of the series last shown.
    static READ: RefCell<Option<(String, Option<ScrewThread>)>> = const { RefCell::new(None) };
    static SERIES: RefCell<Vec<(bool, Rc<[(ThreadItem, String)]>)>> = const { RefCell::new(Vec::new()) };
    static SIZES: RefCell<Option<((ThreadItem, bool), Rc<[String]>)>> = const { RefCell::new(None) };
}

/// The thread a designation names, as the document reads it through the thread service; none for
/// an empty box or text it reads no thread of.
pub(crate) fn named_thread(text: &str) -> Option<ScrewThread> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    READ.with(|kept| {
        let mut kept = kept.borrow_mut();
        if let Some((t, read)) = kept.as_ref()
            && t == text
        {
            return read.clone();
        }
        let read = threads::read_shop_thread(text).ok();
        *kept = Some((text.to_string(), read.clone()));
        read
    })
}

/// Whether a named thread is cut on a side (a hole's when `internal`): the side of the class its
/// name gives (`2A` a shaft's, `6H` a hole's; exact case first, as ISO's 6g and 6G differ), else
/// whether the thread is made on that side at all.
pub(crate) fn on_side(t: &ScrewThread, internal: bool) -> bool {
    let side = side_of(internal);
    let Some(class) = &t.class else { return t.takes_side(internal) };
    let exact: Vec<_> = t.classes.iter().filter(|c| c.name == *class).collect();
    let named: Vec<_> = if exact.is_empty() { t.classes.iter().filter(|c| c.name.eq_ignore_ascii_case(class)).collect() } else { exact };
    if named.is_empty() { t.takes_side(internal) } else { named.iter().any(|c| c.side == side) }
}

fn side_of(internal: bool) -> ThreadSide {
    if internal { ThreadSide::Internal } else { ThreadSide::External }
}

/// The catalogue's series with sizes on a side (a hole's when `internal`), in its order, with
/// their names.
pub(crate) fn thread_series(internal: bool) -> Rc<[(ThreadItem, String)]> {
    SERIES.with(|kept| {
        if let Some((_, list)) = kept.borrow().iter().find(|(side, _)| *side == internal) {
            return list.clone();
        }
        let list: Rc<[(ThreadItem, String)]> = kernel_threads::items()
            .into_iter()
            .filter(|c| if internal { c.sides.internal } else { c.sides.external })
            .filter(|c| !kernel_threads::designations_on(c.item, side_of(internal)).is_empty())
            .map(|c| (c.item, c.name))
            .collect();
        kept.borrow_mut().push((internal, list.clone()));
        list
    })
}

/// A series' sizes as a hole (`internal`) or a shaft takes them, as the thread service lists them.
pub(crate) fn thread_sizes(series: ThreadItem, internal: bool) -> Rc<[String]> {
    SIZES.with(|kept| {
        if let Some((key, list)) = kept.borrow().as_ref()
            && *key == (series, internal)
        {
            return list.clone();
        }
        let list: Rc<[String]> = kernel_threads::designations_on(series, side_of(internal)).into();
        *kept.borrow_mut() = Some(((series, internal), list.clone()));
        list
    })
}

/// What an operation does, as its default name says it (after the tool's code).
fn strategy_word(choice: StrategyChoice) -> &'static str {
    match choice {
        StrategyChoice::Face => tr!("ui.cam_op_name_face"),
        StrategyChoice::Contour => tr!("ui.cam_op_name_contour"),
        StrategyChoice::Pocket => tr!("ui.cam_op_name_pocket"),
        StrategyChoice::Adaptive => tr!("ui.cam_op_name_adaptive"),
        StrategyChoice::Drill => tr!("ui.cam_op_name_drill"),
        StrategyChoice::ThreadMill => tr!("ui.cam_op_name_thread"),
        StrategyChoice::Bore => tr!("ui.cam_op_name_bore"),
        StrategyChoice::Trace => tr!("ui.cam_op_name_trace"),
        StrategyChoice::Slot => tr!("ui.cam_op_name_slot"),
        StrategyChoice::Chamfer => tr!("ui.cam_op_name_chamfer"),
        StrategyChoice::Engrave => tr!("ui.cam_op_name_engrave"),
        StrategyChoice::Adaptive3d => tr!("ui.cam_op_name_adaptive3d"),
        StrategyChoice::Parallel => tr!("ui.cam_op_name_parallel"),
        StrategyChoice::SteepShallow => tr!("ui.cam_op_name_steep_shallow"),
        StrategyChoice::Probe => tr!("ui.cam_op_name_probe"),
        StrategyChoice::ProbeGeometry => tr!("ui.cam_op_strategy_probe_geometry"),
    }
}

/// The shop's stage word for an operation (George, 2026-12-06): adaptive clearing roughs
/// (`RGH`); a cutting type that finishes walls or floors is a finish (`FN`), or a semi-finish
/// (`SF`) while it leaves stock. Facing, holes, tracing, chamfers, engraving and probing take none.
fn stage_word(choice: StrategyChoice, leaves_stock: bool) -> Option<&'static str> {
    match choice {
        _ if choice.roughs() => Some("RGH"),
        StrategyChoice::Contour
        | StrategyChoice::Pocket
        | StrategyChoice::Slot
        | StrategyChoice::Parallel
        | StrategyChoice::SteepShallow
        | StrategyChoice::Bore => Some(if leaves_stock { "SF" } else { "FN" }),
        _ => None,
    }
}

/// Every stage word a made name may end in.
const STAGE_WORDS: [&str; 3] = ["RGH", "SF", "FN"];

/// A tool size as a tool code writes it, in the tool's own unit whatever the design's unit
/// (George, 2026-12-08): an inch tool to four places with no leading zero (`.5`, `.0625`), a
/// metric tool in millimetres to three places, marked `mm` in an inch design (`16mm`, `R1.5`).
fn code_length(doc: &Document, mm: f64, metric_tool: bool) -> String {
    let trim = |v: f64, places: usize| {
        let text = format!("{v:.places$}");
        let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
        if text == "-0" || text.is_empty() { "0".to_string() } else { text }
    };
    if metric_tool {
        let unit = if length_input::unit(doc) == "in" { "mm" } else { "" };
        return format!("{}{unit}", trim(mm, 3));
    }
    let text = trim(mm / 25.4, 4);
    match text.strip_prefix("0.") {
        Some(rest) => format!(".{rest}"),
        None => text,
    }
}

/// Whether a diameter is a metric size: a whole tenth of a millimetre that is not also a whole
/// thousandth of an inch (12.7 is .500, so inch).
fn metric_size(mm: f64) -> bool {
    let whole = |v: f64| (v - v.round()).abs() < 1e-6;
    mm > 0.0 && whole(mm * 10.0) && !whole(mm / 25.4 * 1000.0)
}

/// The shop's short code for `tool`, made from the tool itself: its kind's letters and its size,
/// with the corner radius on a bull nose (`EM .5 R.03`, `BM .0625`, `BH 1`, `DR .201`). The tool's
/// description is left out: a size typed there by hand would name it twice (George, 2026-12-08).
fn tool_code(doc: &Document, tool: &Tool) -> String {
    let letters = match tool.kind {
        ToolKind::FlatEndMill | ToolKind::BullNoseEndMill => "EM",
        ToolKind::BallEndMill => "BM",
        ToolKind::ChamferMill => "CM",
        ToolKind::FaceMill => "FM",
        ToolKind::SlotMill => "SM",
        ToolKind::LollipopMill => "LM",
        ToolKind::TaperedMill => "TEM",
        ToolKind::DovetailMill => "DT",
        ToolKind::ThreadMill => "TM",
        ToolKind::Drill => "DR",
        ToolKind::SpotDrill => "SP",
        ToolKind::CenterDrill => "CD",
        ToolKind::CounterSink => "CSK",
        ToolKind::CounterBore => "CB",
        ToolKind::Reamer => "RM",
        ToolKind::BoringBar => "BH",
        ToolKind::Tap => "TAP",
        ToolKind::Probe => "PR",
        ToolKind::Other => "T",
    };
    let metric = metric_size(tool.diameter) || (length_input::unit(doc) != "in" && !inch_size(tool.diameter));
    let mut code = format!("{letters} {}", code_length(doc, tool.diameter, metric));
    let radius = tool.corner_radius;
    if radius > 0.0 && !matches!(tool.kind, ToolKind::BallEndMill) && radius < tool.diameter / 2.0 {
        code.push_str(&format!(" R{}", code_length(doc, radius, metric).trim_end_matches("mm")));
    }
    code
}

/// Whether a diameter is an inch size: a whole ten-thousandth of an inch.
fn inch_size(mm: f64) -> bool {
    let v = mm / 25.4 * 10_000.0;
    mm > 0.0 && (v - v.round()).abs() < 1e-6
}

/// Whether `name` is one the form would make for `tool` and `choice` (numbered or not), or one an
/// earlier form made (the size in the design's unit, or the description's lead): such a name is
/// the form's, and follows the tool and type when they change.
fn made_name(doc: &Document, tool: Option<&Tool>, choice: StrategyChoice, name: &str) -> bool {
    let word = strategy_word(choice);
    let base = match name.rsplit_once(' ') {
        Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => head,
        _ => name,
    };
    // Any stage word is the form's: it follows the stock to leave.
    let base = STAGE_WORDS.iter().find_map(|w| base.strip_suffix(w).and_then(|b| b.strip_suffix(' '))).unwrap_or(base);
    let Some(code) = base.strip_suffix(word).map(str::trim_end) else { return false };
    if code.is_empty() {
        return tool.is_none();
    }
    let Some(t) = tool else { return false };
    let mut codes = vec![tool_code(doc, t)];
    if let Some((lead, _)) = t.description.split_once('(') {
        codes.push(lead.trim().to_string());
    }
    let letters = tool_code(doc, t).split(' ').next().unwrap_or_default().to_string();
    let size = length_input::shown(doc, t.diameter);
    codes.push(format!("{letters} {}", size.trim_end_matches(" mm").trim_end_matches(" in").trim_end_matches('"')));
    codes.push(format!("{letters} {}", code_length_in(doc, t.diameter)));
    codes.iter().any(|c| c == code)
}

/// A size as the first named forms wrote it: in the design's unit.
fn code_length_in(doc: &Document, mm: f64) -> String {
    if length_input::unit(doc) == "in" {
        code_length(doc, mm, false)
    } else {
        let text = format!("{mm:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// A new operation's name: the tool's code, what the operation does and its stage, numbered
/// 1, 2... when the setup already has an operation by that name (`EM .5 Pocket SF 1`). Without a
/// tool, what it does alone.
fn default_name(doc: &Document, tool: Option<&Tool>, choice: StrategyChoice, stage: Option<&str>, taken: &[&str]) -> String {
    let word = strategy_word(choice);
    let mut base = match tool {
        Some(t) => format!("{} {word}", tool_code(doc, t)),
        None => word.to_string(),
    };
    if let Some(stage) = stage {
        base = format!("{base} {stage}");
    }
    if !taken.contains(&base.as_str()) {
        return base;
    }
    (1..).map(|n| format!("{base} {n}")).find(|name| !taken.contains(&name.as_str())).unwrap_or(base)
}

/// The setup's machine's tool library, as Preferences' library folder and the machine's library
/// name give it; `None` when either is blank.
fn library_key(app: &SolveApp, form: &OperationForm) -> Option<String> {
    let folder = app.preferences.cam_tool_library.trim();
    let m = &app.session.doc.manufacture;
    let machine = m.setup(&form.setup)?.machine.clone()?;
    let name = m.machines.iter().find(|x| x.id == machine)?.tool_library.clone()?;
    let name = name.trim();
    (!folder.is_empty() && !name.is_empty()).then(|| format!("{folder}\n{name}"))
}

/// Ask the shop's table for this tool, material and type, and fill the untouched boxes from a
/// new answer. A probe has no speeds, and an engraving keeps the shop's own engraving feeds.
pub(crate) fn read_shop_feeds(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    let tool = app.session.doc.manufacture.tool(&form.tool).cloned();
    let (Some(tool), Some(word), None) = (tool, form.strategy.model_word(), &form.kept_kind) else {
        form.shop_feeds = Default::default();
        return;
    };
    if crate::manufacture_shop_feeds::read_once(app, ctx, &mut form.shop_feeds, &form.setup, Some(word), &tool) {
        form.take_shop(&app.session.doc);
    }
}

/// Ask what stands highest over the form's operation, and put its heights over it.
pub(crate) fn read_clear(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    if !form.strategy.has_passes() || form.kept_kind.is_some() {
        return;
    }
    let saved = form.editing.as_ref().and_then(|id| {
        let m = &app.session.doc.manufacture;
        let (si, oi) = m.find_operation(id)?;
        m.setups.get(si)?.operations.get(oi)
    });
    let ask = solidcraft_engine::cmd::manufacture_clear_top::ClearAsk {
        setup: form.setup.clone(),
        before: form.editing.clone(),
        work_plane: form.plane().copied(),
        fixtures_ignored: saved.map(|o| o.fixtures_ignored.clone()).unwrap_or_default(),
    };
    if form.clear.read_once(app, ctx, ask) {
        form.take_clear(&app.session.doc, true);
    }
    crate::manufacture_height_from::read_faces(app, ctx, form);
    crate::manufacture_height_from::settle(&app.session.doc, form, true);
}

/// The clearance and retract boxes: the hover says what each stands over, and a height below it
/// says so under the box.
fn clear_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Option<Press> {
    use crate::manufacture_clear_heights::{below, hover, unread};
    use solidcraft_engine::schema::manufacture_toolpath::{StandsHighest, StockRead};
    let clear = form.clear.answer().cloned();
    let over = |retract: bool| clear.as_ref().and_then(|c| if retract { c.retract.as_ref() } else { c.clearance.as_ref() });
    let warn = |ui: &mut egui::Ui, form: &OperationForm, text: &str, retract: bool| {
        // Raw stock the toolpaths before it may cut is no reason to warn yet.
        let raw_for_now = |c: &solidcraft_engine::schema::manufacture_toolpath::ClearHeights| {
            retract && c.stock == StockRead::RawForNow && c.retract.as_ref().is_some_and(|h| h.by == StandsHighest::Stock)
        };
        if clear.as_ref().is_some_and(raw_for_now) {
            return;
        }
        if let (Ok(at), Some(over)) = (form.eval(doc, text, ValueKind::Length), over(retract))
            && let Some(line) = below(doc, at, over)
        {
            ui_kit::status_line(ui, &line, ui_kit::StatusTone::Error);
        }
    };
    let help = hover(tr!("ui.cam_op_tip_clearance"), over(false), None);
    let mut press = height_row(doc, ui, form, HeightPick::Clearance, tr!("ui.cam_op_clearance"), &help);
    warn(ui, form, &form.clearance, false);
    crate::manufacture_height_from::lost_line(ui, form, Height::Clearance);
    let help = hover(tr!("ui.cam_op_tip_retract"), over(true), clear.as_ref());
    press = height_row(doc, ui, form, HeightPick::Retract, tr!("ui.cam_op_retract"), &help).or(press);
    warn(ui, form, &form.retract, true);
    crate::manufacture_height_from::lost_line(ui, form, Height::Retract);
    if let Some((line, why)) = clear.as_ref().and_then(unread) {
        ui_kit::status_line(ui, &line, ui_kit::StatusTone::Warning).on_hover_text(why);
    }
    press
}

/// Read the machine's library once each time its folder or name changes (it reads the shared
/// drive): never every frame. A library that can't be read offers nothing.
pub(crate) fn read_library(app: &mut SolveApp, form: &mut OperationForm) {
    let Some(key) = library_key(app, form) else {
        form.library = None;
        return;
    };
    if form.library.as_ref().is_some_and(|(k, _)| *k == key) {
        return;
    }
    let (folder, name) = key.split_once('\n').unwrap_or_default();
    let tools = app
        .session
        .execute("cam.tools.library", &json!({ "folder": folder, "name": name }))
        .ok()
        .and_then(|v| v["library"]["tools"].as_array().cloned())
        .unwrap_or_default();
    form.library = Some((key, tools));
}

/// The library tools not in the job yet that `strategy` may use, in T order.
pub(crate) fn library_tools(program: &Value, form: &OperationForm, strategy: StrategyChoice) -> Vec<Tool> {
    let Some((_, lib)) = &form.library else { return Vec::new() };
    let job: Vec<Value> = program["tools"].as_array().cloned().unwrap_or_default();
    crate::manufacture_tools::job_then_library(&job, lib)
        .into_iter()
        .filter(|c| !c.in_job)
        .filter_map(|c| serde_json::from_value::<Tool>(c.tool).ok())
        .filter(|t| strategy.takes_tool(t))
        .collect()
}

/// A library tool into the job at its library number, or the next free one, and into the form.
/// Its id stays the library's, so adding it from the library again refreshes the same tool.
pub(crate) fn take_library_tool(app: &mut SolveApp, program: &Value, form: &mut OperationForm, mut tool: Value) {
    let wanted = tool["number"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    tool["number"] = json!(crate::manufacture_tools::free_number(program, wanted));
    match app.run("cam.tools.add", json!({"tools": [tool.clone()]})) {
        Ok(_) => {
            if let Ok(t) = serde_json::from_value::<Tool>(tool) {
                form.take_tool(&app.session.doc, &t);
            }
        }
        Err(e) => form.note = Some(e),
    }
}

/// The program's tools a strategy may use, split into those suited to it and the rest, each in
/// the program's order.
fn tools_for(p: &Manufacture, strategy: StrategyChoice) -> (Vec<&Tool>, Vec<&Tool>) {
    p.tools.iter().filter(|t| strategy.takes_tool(t)).partition(|t| strategy.suits(t))
}

/// The tool list's label for `tool`: its number and code (`T29 BM .0625`), made from the tool
/// itself, never its description (George, 2026-12-08).
fn tool_label(doc: &Document, tool: &Tool) -> String {
    tr!("ui.cam_op_tool_choice", number = &tool.number.to_string(), code = &tool_code(doc, tool))
}

/// A fresh press of Enter alone this frame, taken so nothing else acts on it too.
fn enter_pressed(ui: &mut egui::Ui) -> bool {
    ui.input_mut(|i| {
        let fresh = i.raw.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, modifiers, .. } if *modifiers == egui::Modifiers::NONE)
        });
        if fresh {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        }
        fresh
    })
}

/// What a fresh Enter does to the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnterDoes {
    /// Enter belongs to something else: a Browser rename, the command search, a list.
    Nothing,
    Save,
    /// Enter in a hole size box: Pick holes in range.
    HoleRange,
}

/// Enter saves only from the form's own fields, or with nothing focused and the pointer over
/// the form (Bench Ben, 2026-12-07); `focus` is the widget that had the keyboard as the last
/// frame ended (a text box gives it up as it takes Enter). Never while a list is open.
fn enter_does(ui: &egui::Ui, form: &OperationForm, focus: Option<egui::Id>) -> EnterDoes {
    let Some(area) = form.area else { return EnterDoes::Nothing };
    if egui::Popup::is_any_open(ui.ctx()) {
        return EnterDoes::Nothing;
    }
    match focus {
        Some(id) => match ui.ctx().read_response(id) {
            Some(r) if r.layer_id == ui.layer_id() && area.contains(r.rect.center()) => {
                if form.hole_boxes.is_some_and(|b| b.contains(r.rect.center())) { EnterDoes::HoleRange } else { EnterDoes::Save }
            }
            _ => EnterDoes::Nothing,
        },
        None if ui.rect_contains_pointer(area) => EnterDoes::Save,
        None => EnterDoes::Nothing,
    }
}

/// Draw the form for `form` and act on its buttons. `program` is `cam.program`'s answer. OK puts
/// the command in `run` (`cam.operation.create` or `cam.operation.update` and its parameters) for
/// the window to run after drawing; a value that can't be used is written to `error` instead.
/// Returns whether the form stays open (false once Cancel closes it).
pub(crate) fn show(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    program: &Value,
    form: &mut OperationForm,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    // A new form, or another view of it, opens at its top, not where the last one was left.
    if form.at_top != Some((form.strategy, form.choosing)) {
        form.at_top = Some((form.strategy, form.choosing));
        ui.scroll_to_cursor_animation(Some(egui::Align::TOP), egui::style::ScrollAnimation::none());
    }
    if !form.measured {
        form.measured = true;
        measure(app, form);
    }
    // A saved plane read back: check it against the setup's machine once.
    if form.kept_kind.is_none() && form.plane().is_some() && form.plane_info.is_none() && form.plane_note.is_none() {
        pick_plane(app, form, PlaneChange::Check);
    }
    crate::frame_watch::step(app, "toolpath form: measured, plane");
    form.name_by_default(&app.session.doc, program);
    // A box cleared to type a new number in stays clear until the person leaves it.
    let typing = form.focus.is_some_and(|id| ui.memory(|m| m.has_focus(id)) && egui::TextEdit::load_state(ui.ctx(), id).is_some());
    form.follow_values(&app.session.doc, typing);
    crate::frame_watch::step(app, "toolpath form: values followed");
    read_shop_feeds(app, Some(ui.ctx()), form);
    read_clear(app, Some(ui.ctx()), form);
    read_library(app, form);
    crate::frame_watch::step(app, "toolpath form: feeds, heights, tool library");
    holes_for_tool(app, form);
    refresh_shown(app, form);
    crate::frame_watch::step(app, "toolpath form: picks shown");
    let alone_now = ui.input(|i| i.modifiers.alt);
    preview_hover(app, form, alone_now);
    refresh_bore_count(app, form);
    refresh_drill_deep(app, form);
    crate::frame_watch::step(app, "toolpath form: Bore passes");
    refresh_tool_fit(app, Some(ui.ctx()), form);
    refresh_starting_tabs(app, form);
    let alone = ui.input(|i| i.modifiers.alt);
    live_pick(app, form, alone);
    if matches!(form.pick_into, PickInto::Height(_) | PickInto::PassAngle | PickInto::Tabs) {
        crate::manufacture_toolpath_view::hide_while_picking(ui.ctx());
    }
    if form.choosing != Choosing::No {
        let heading = if form.choosing == Choosing::First { tr!("cmd.cam.operation.create") } else { tr!("ui.cam_op_change_type") };
        ui_kit::text(ui, heading, ui_kit::Text::Heading("cam_op_form"));
    }
    // Enter saves, as Save does (George, 2026-12-07). A text box hands its value over as Enter
    // leaves it, so the typed value is saved too. Only Enter meant for the form counts.
    let focus = form.focus;
    let top = ui.next_widget_position();
    form.hole_boxes = None;
    crate::frame_watch::step(app, "toolpath form: before its rows");
    let was = form.followers();
    let mut press = draw(app, ui, program, form);
    form.keep_typed(&was);
    // An offset typed as Enter saves goes into its height first.
    crate::manufacture_height_from::settle(&app.session.doc, form, true);
    crate::frame_watch::step(app, "toolpath form: its rows");
    let does = enter_does(ui, form, focus);
    let enter = does != EnterDoes::Nothing && enter_pressed(ui);
    if enter && does == EnterDoes::HoleRange && matches!(press, Press::None) {
        press = Press::DiameterRange;
    }
    let save = enter && does == EnterDoes::Save && form.choosing == Choosing::No;
    // What Save asked for is there now: its red line goes (Bill, 2026-12-24: "Click the edges to
    // cut" stayed red over the edges picked since).
    if let Some(refused) = form.refused.take() {
        if form.still_refused(&app.session.doc, &refused) {
            form.refused = Some(refused);
        } else if *error == Some(refused) {
            *error = None;
        }
    }
    let said = error.clone();
    let open = {
        let doc = &app.session.doc;
        let f = &*form;
        if save {
            match f.save_command(doc) {
                Ok(call) => *run = Some(call),
                Err(e) => *error = Some(e),
            }
        }
        let first = f.choosing == Choosing::First;
        let params = || if first { Err(tr!("ui.cam_op_need_type").to_string()) } else { f.save_command(doc) };
        let open = crate::manufacture_window::form_buttons(ui, params, run, error);
        // A deep or tall engraving: the same Save again keeps it.
        let warning = f.engrave_warning(doc);
        if warning.is_some() && *error == warning {
            form.ask_again = warning;
        }
        open
    };
    // Pressed before the heights over the vise are in: saved as soon as they are.
    // Changed in the meantime, it waits for the next press.
    if form.heights_not_final() {
        if run.take().is_some() {
            form.save_waits = Some(form.pressed_on(&app.session.doc));
            ui.ctx().request_repaint();
        } else if form.save_waits.as_ref().is_some_and(|on| *on != form.pressed_on(&app.session.doc)) {
            form.save_waits = None;
        }
    } else if let Some(on) = form.save_waits.take()
        && run.is_none()
        && on == form.pressed_on(&app.session.doc)
    {
        match form.save_command(&app.session.doc) {
            Ok(call) => *run = Some(call),
            Err(e) => *error = Some(e),
        }
    }
    if run.is_some() && form.vise_not_read() {
        app.set_localized_status(tr!("ui.cam_op_saved_unread").to_string(), true);
    }
    if *error != said {
        form.refused.clone_from(error);
    }
    form.area = Some(egui::Rect::from_min_max(top, ui.min_rect().max));
    form.focus = ui.memory(|m| m.focused());
    match press {
        Press::None => {}
        Press::SameDiameter => {
            form.auto_holes = false;
            let sizes: Vec<f64> = form.diameters.iter().map(|(_, d)| *d).collect();
            add_holes(app, form, |d| sizes.iter().any(|s| (s - d).abs() <= HOLE_SIZE_TOL));
        }
        Press::DiameterRange => {
            form.auto_holes = false;
            let doc = &app.session.doc;
            let mm = |t: &str| length_input::eval(doc, t, ValueKind::Length).ok();
            match (mm(&form.hole_from), mm(&form.hole_to)) {
                (Some(a), Some(b)) => {
                    let (lo, hi) = (a.min(b), a.max(b));
                    add_holes(app, form, |d| d >= lo - HOLE_SIZE_TOL && d <= hi + HOLE_SIZE_TOL);
                }
                _ => form.note = Some(tr!("ui.cam_op_hole_range_need").to_string()),
            }
        }
        Press::Clear => {
            form.clear_picks();
        }
        Press::Remove(row) => {
            form.auto_holes = false;
            let mut gone = form.shown.rows.get(row).map(|r| r.refs.clone()).unwrap_or_default();
            gone.sort_unstable();
            for i in gone.into_iter().rev() {
                if i < form.geometry.len() {
                    form.geometry.remove(i);
                }
            }
            form.hover_row = None;
            measure(app, form);
        }
        Press::PickInto(into) => form.pick_into = into,
        Press::Tool(id) => {
            if let Some(tool) = program_of(program).tool(&id) {
                form.take_tool(&app.session.doc, tool);
            }
        }
        Press::LibraryTool(tool) => take_library_tool(app, program, form, tool),
        Press::Orientation(o) => {
            form.plane_note = None;
            form.take_plane(&app.session.doc, o, None);
            measure(app, form);
        }
        Press::Plane(change) => pick_plane(app, form, change),
        Press::Colour(colour) => pick_colour(app, form, colour),
        Press::AddGroup => {
            let zero = length_input::shown(&app.session.doc, 0.0);
            form.groups.push(GroupForm::new(&zero));
            form.pick_into = PickInto::Group(form.groups.len() - 1);
        }
        Press::RemoveGroup(i) => {
            if i < form.groups.len() {
                form.groups.remove(i);
                form.pick_into = PickInto::Geometry;
            }
        }
        Press::ChangeType => form.choosing = Choosing::Change,
        Press::Strategy(choice) => {
            form.choosing = Choosing::No;
            form.find_type.clear();
            *error = None;
            if choice == form.strategy {
                return open;
            }
            let tool = program_of(program).tool(&form.tool).cloned();
            form.switch_strategy(&app.session.doc, tool.as_ref(), choice);
            if choice == StrategyChoice::Bore {
                // The holes carried over are read for each its own bottom.
                measure(app, form);
            }
        }
    }
    open
}

/// Where a click in the view goes while the form is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickInto {
    /// The operation's geometry: a click adds what it hits, or takes it out when it is in.
    #[default]
    Geometry,
    /// The face the tool points at (Tool orientation), then back to the geometry.
    PlaneFace,
    /// The edge X runs along, then back to the geometry.
    PlaneEdge,
    /// The faces whose silhouette bounds a 3D operation, until Done.
    Boundary,
    /// A surface group's faces, until Done.
    Group(usize),
    /// One click on a face or edge sets this height, then back to the geometry. The toolpaths
    /// are hidden meanwhile, so they don't take the click (George, 2026-12-09).
    Height(HeightPick),
    /// One click on a straight edge or a face says which way the passes run,
    /// then back to the geometry.
    PassAngle,
    /// Where a contour's holding tabs stand, until Done. The toolpaths are hidden meanwhile.
    Tabs,
}

/// The height a click on the model sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeightPick {
    /// The top: the highest point of what was clicked.
    Top,
    /// The bottom: the lowest point of what was clicked.
    Bottom,
    Clearance,
    Retract,
}

impl HeightPick {
    fn height(self) -> Height {
        match self {
            HeightPick::Top => Height::Top,
            HeightPick::Bottom => Height::Bottom,
            HeightPick::Clearance => Height::Clearance,
            HeightPick::Retract => Height::Retract,
        }
    }
}

/// A height taken from a click, mm.
#[derive(Clone, Debug, PartialEq)]
pub struct PickedHeight {
    pub z: f64,
    /// The flat face it is on, for the height to go on following.
    pub from: Option<HeightFrom>,
}

/// Take what was just clicked in the view into the form, then clear the selection, so picking
/// needs no button (George, 2026-12-06). An edge click on a contour brings its whole level loop
/// (George's pick); with `alone` (Alt held) the edge alone.
pub(crate) fn live_pick(app: &mut SolveApp, form: &mut OperationForm, alone: bool) {
    if form.kept_kind.is_some() || app.session.selection.is_empty() {
        return;
    }
    match form.pick_into {
        PickInto::PlaneFace | PickInto::PlaneEdge => {
            let change = if form.pick_into == PickInto::PlaneFace { PlaneChange::Face } else { PlaneChange::Edge };
            form.pick_into = PickInto::Geometry;
            pick_plane(app, form, change);
            // Say where the next click goes (George, 2026-12-10: with nothing said, the form looked
            // stuck picking the tool orientation).
            if form.plane_note.is_none() && form.strategy.geometry() != Geometry::None {
                form.note = Some(tr!("ui.cam_op_plane_now_geometry").to_string());
            }
        }
        PickInto::Height(which) => {
            let z = selected_height(app, form, which);
            let point = app.session.selection.iter().find_map(|s| match s {
                Sel::Face { point, .. } | Sel::Edge { point, .. } => Some(*point),
                _ => None,
            });
            // With a vise there to click, the nearer of the two is what was meant.
            if !form.height_click.take_part(point, z.clone()) {
                match z {
                    Ok(z) => {
                        form.pick_into = PickInto::Geometry;
                        put_height(&app.session.doc, form, which, z);
                    }
                    // Still waiting for a click that gives one.
                    Err(why) => form.note = Some(why),
                }
            }
        }
        PickInto::PassAngle => match selected_angle(app, form) {
            Some(angle) => {
                form.pick_into = PickInto::Geometry;
                form.parallel_angle = format!("{} deg", trim_number(angle.to_degrees()));
                form.note = None;
            }
            None => form.note = Some(tr!("ui.cam_op_angle_need_pick").to_string()),
        },
        PickInto::Tabs => crate::manufacture_contour_tabs::pick(app, form),
        PickInto::Geometry if form.strategy.geometry() == Geometry::None => return,
        // The view's own click takes these (`manufacture_probe_pick::view`): the part under the
        // stock is not what was meant.
        PickInto::Geometry if form.strategy == StrategyChoice::Probe && !form.probe_on.on_part() => {}
        PickInto::Geometry | PickInto::Boundary | PickInto::Group(_) => toggle_picks(app, form, alone || form.single_edges),
    }
    let _ = app.run("select.set", json!({"items": []}));
}

/// The height of the clicked faces and edges of the design, mm, measured exact along the tool axis:
/// their highest point for the top, their lowest for the bottom.
///
/// # Errors
/// What to click, when nothing clicked has a height.
fn selected_height(app: &mut SolveApp, form: &OperationForm, which: HeightPick) -> Result<PickedHeight, String> {
    use solidcraft_engine::doc::naming;
    let need = || tr!("ui.cam_op_height_need_pick").to_string();
    let refs: Vec<String> = {
        let st = app.session.world_state().map_err(|_| need())?;
        app.session
            .selection
            .iter()
            .filter_map(|item| match item {
                Sel::Face { body, index, .. } => st.body(body).and_then(|b| naming::face_names(b).get(*index).map(|n| format_geometry_ref(body, n))),
                Sel::Edge { body, index, .. } => st.body(body).and_then(|b| naming::edge_names(b).get(*index).map(|n| format_geometry_ref(body, n))),
                _ => None,
            })
            .collect()
    };
    if refs.is_empty() {
        return Err(need());
    }
    // One face square to the tool is a level the height can go on following.
    let one_face = matches!(app.session.selection.as_slice(), [Sel::Face { .. }]);
    let mut params = json!({"setup": form.setup, "refs": refs});
    if let (Some((origin, x_axis, z_axis)), Some(o)) = (form.plane(), params.as_object_mut()) {
        o.insert("work_plane".into(), json!({"origin": origin, "x_axis": x_axis, "z_axis": z_axis}));
    }
    let answer = app.run("cam.geometry.measure", params).map_err(|_| need())?;
    let items = answer.get("items").and_then(Value::as_array).into_iter().flatten();
    let level = |i: &Value| Some((i.get("z_max")?.as_f64()? - i.get("z_min")?.as_f64()?).abs() < 1e-6);
    let flat = one_face && items.clone().all(|i| level(i) == Some(true));
    let z = match which {
        HeightPick::Bottom => items.filter_map(|i| i.get("z_min").and_then(Value::as_f64)).reduce(f64::min),
        _ => items.filter_map(|i| i.get("z_max").and_then(Value::as_f64)).reduce(f64::max),
    };
    let z = z.filter(|z| z.is_finite()).ok_or_else(need)?;
    Ok(PickedHeight { z, from: refs.into_iter().next().filter(|_| flat).map(|face| HeightFrom::Face { face }) })
}

/// The pass angle (radians) that runs along what was clicked; `None` when it gives no way to run.
fn selected_angle(app: &SolveApp, form: &OperationForm) -> Option<f64> {
    use solidcraft_engine::cmd::manufacture_plane::{RunsAlong, pass_angle};
    let st = app.session.world_state().ok()?;
    app.session.selection.iter().find_map(|item| {
        let (body, pick) = match item {
            Sel::Face { body, index, .. } => (body, RunsAlong::Face(*index)),
            Sel::Edge { body, index, .. } => (body, RunsAlong::Edge(*index)),
            _ => return None,
        };
        pass_angle(&st, &app.session, &form.setup, form.plane(), body, pick)
    })
}

/// Puts a picked height in its box, as the box shows it.
pub(crate) fn put_height(doc: &Document, form: &mut OperationForm, which: HeightPick, at: PickedHeight) {
    crate::manufacture_height_from::picked(doc, form, which.height(), at.z, at.from);
    form.note = None;
}

/// The small chamfer a form starts with (mm), a round size in the design's own unit.
fn small_chamfer(doc: &Document) -> f64 {
    if length_input::unit(doc) == "in" { 0.02 * 25.4 } else { 0.5 }
}

/// What the form says when a click picked nothing it takes.
fn need_note(want: Geometry) -> String {
    match want {
        Geometry::Edges => tr!("ui.cam_op_need_edges").to_string(),
        Geometry::Floors => tr!("ui.cam_op_need_floors_or_edges").to_string(),
        Geometry::Surface => tr!("ui.cam_op_need_face").to_string(),
        Geometry::Surfaces => tr!("ui.cam_op_need_any_face").to_string(),
        _ => tr!("ui.cam_op_need_holes").to_string(),
    }
}

/// Add the clicked items to the geometry, or take them out when all of them are in already.
fn toggle_picks(app: &mut SolveApp, form: &mut OperationForm, alone: bool) {
    use solidcraft_engine::cmd::manufacture_plane::{ChamferFace, hole_countersink};
    let Ok(st) = app.session.world_state() else { return };
    let into_geometry = form.pick_into == PickInto::Geometry;
    let want = if into_geometry { form.strategy.geometry() } else { Geometry::Surfaces };
    let only = if form.colour_only { form.colour.map(|c| (c, colours_of(app, form))) } else { None };
    // A drilling also takes a click on a hole's round top edge, chamfering or not: the engine
    // drills the round wall that meets it (Generate thread, 2026-12-07).
    let rims = into_geometry && form.strategy == StrategyChoice::Drill;
    let mut modelled: Option<ChamferFace> = None;
    // A hole picked for drilling with a countersink modelled at its top: the hole chamfer's
    // width comes from it (Vera, 2026-12-07).
    let mut countersink: Option<ChamferFace> = None;
    // Why a wall clicked stands for no loop, said in place of the general note.
    let mut wall_why: Option<String> = None;
    let picked = {
        let plane = form.plane();
        // Clicks keep to the chosen colour first, before a wall stands for its loop.
        let keep: Vec<Sel> = match &only {
            Some((colour, of)) => of.iter().filter(|(c, _)| c == colour).flat_map(|(_, faces)| faces.iter().cloned()).collect(),
            None => Vec::new(),
        };
        let clicked: Vec<&Sel> = app
            .session
            .selection
            .iter()
            .filter(|i| only.is_none() || !matches!(i, Sel::Face { .. }) || keep.iter().any(|k| same_face(k, i)))
            .collect();
        let mut items = Vec::new();
        for item in clicked {
            if rims && countersink.is_none() {
                countersink = match item {
                    Sel::Face { body, index, .. } => hole_countersink(&st, &app.session, &form.setup, plane, body, Some(*index), None),
                    Sel::Edge { body, index, .. } => hole_countersink(&st, &app.session, &form.setup, plane, body, None, Some(*index)),
                    _ => None,
                };
            }
            let (more, size, why) = expand_click(&st, &app.session, form, item, alone);
            items.extend(more);
            if why.is_some() && wall_why.is_none() {
                wall_why = why;
            }
            if let Some(size) = size {
                modelled.get_or_insert(size);
            }
        }
        let items = whole_faces(&st, form, &items, picking_into(form));
        let at = Level { session: &app.session, state: &st, setup: &form.setup, plane, walls: form.strategy == StrategyChoice::Bore };
        let mut picked = refs_from_selection(&at, &items, want);
        if rims {
            let tops = hole_rims(&at, &items);
            picked.skipped = picked.skipped.saturating_sub(tops.len());
            for r in tops {
                if !picked.refs.contains(&r) {
                    picked.refs.push(r);
                }
            }
        }
        if wall_why.is_some() {
            picked.why = wall_why;
        }
        picked
    };
    let before = form.geometry.len();
    take_picked(app, form, picked, want);
    form.auto_holes = false;
    if let Some(size) = modelled.filter(|_| form.geometry.len() > before) {
        take_chamfer_size(app, form, size);
    }
    if let Some(size) = countersink.filter(|_| form.geometry.len() > before) {
        form.hole_chamfer_by = 0;
        form.hole_chamfer_size = length_input::shown(&app.session.doc, size.width);
        form.note = Some(tr!("ui.cam_op_chamfer_from_model", width = &form.hole_chamfer_size).to_string());
    }
}

/// What one click on `item` stands for in the list being picked, with a modelled chamfer's size
/// when it picked one:
/// - a 2D chamfer's click on a chamfer already modelled (George, 2026-12-07) gives the edges along
///   its wall side, the sharp edge it replaced;
/// - an edge gives its whole level loop, unless `alone` (Alt, or Single edges);
/// - a wall (George, 2026-12-19: one wall gives the whole loop) gives the level loop on its
///   floor side for a contour, on its top for a 2D chamfer;
/// - anything else stands for itself, for [`refs_from_selection`] to take or leave.
fn expand_click(
    st: &solidcraft_engine::doc::ModelState,
    session: &solidcraft_engine::Session,
    form: &OperationForm,
    item: &Sel,
    alone: bool,
) -> (Vec<Sel>, Option<solidcraft_engine::cmd::manufacture_plane::ChamferFace>, Option<String>) {
    use solidcraft_engine::cmd::manufacture_plane::{NotAWall, chamfer_edges, chamfer_of_edge, edge_chain, wall_click};
    let into_geometry = form.pick_into == PickInto::Geometry;
    let want = if into_geometry { form.strategy.geometry() } else { Geometry::Surfaces };
    let chamfering = into_geometry && form.strategy == StrategyChoice::Chamfer;
    let walls = into_geometry && matches!(form.strategy, StrategyChoice::Contour | StrategyChoice::Chamfer);
    let plane = form.plane();
    let setup = form.setup.as_str();
    let edges_of = |body: &str, list: Vec<usize>, point| list.into_iter().map(|e| Sel::Edge { body: body.to_string(), index: e, point }).collect();
    let chain = match item {
        Sel::Face { body, index, .. } if chamfering => chamfer_edges(st, session, setup, plane, body, *index),
        Sel::Edge { body, index, .. } if chamfering => chamfer_of_edge(st, session, setup, plane, body, *index),
        _ => None,
    };
    if let (Some((edges, size)), Sel::Face { body, point, .. } | Sel::Edge { body, point, .. }) = (chain, item) {
        return (edges_of(body, edges, *point), Some(size), None);
    }
    match item {
        Sel::Edge { body, index, point } if want == Geometry::Edges && !alone => {
            // A trace may climb; every other edge operation cuts at one height.
            let level = form.strategy != StrategyChoice::Trace;
            (edges_of(body, edge_chain(st, session, setup, plane, body, *index, level).edges, *point), None, None)
        }
        // Another edge of a loop picked already stands for the one that was picked, so a second
        // click takes the loop out.
        Sel::Edge { body, index, point } if want == Geometry::Floors => {
            let at = Level { session, state: st, setup, plane, walls: false };
            let names = st.body(body).map(solidcraft_engine::doc::naming::edge_names).unwrap_or_default();
            let picked = |e: &usize| names.get(*e).is_some_and(|n| form.geometry.contains(&format_geometry_ref(body, n)));
            let edge = opening_loop(&at, body, *index).and_then(|round| round.into_iter().find(picked)).unwrap_or(*index);
            (vec![Sel::Edge { body: body.clone(), index: edge, point: *point }], None, None)
        }
        Sel::Face { body, index, point } if walls => match wall_click(st, session, setup, plane, body, *index, chamfering) {
            Ok(edges) => (edges_of(body, edges, *point), None, None),
            Err(why) => {
                let why = match why {
                    NotAWall::Floor => tr!("ui.cam_op_why_floor_for_walls"),
                    NotAWall::Underside => tr!("ui.cam_op_why_underside_for_walls"),
                    NotAWall::Slope => tr!("ui.cam_op_why_slope_for_walls"),
                    NotAWall::EdgeNotLevel => tr!("ui.cam_op_why_wall_edge_not_level"),
                    NotAWall::TwoLoops => tr!("ui.cam_op_why_wall_two_loops"),
                };
                (vec![item.clone()], None, Some(why.to_string()))
            }
        },
        other => (vec![other.clone()], None, None),
    }
}

/// The faces among `items` as the round faces they stand for, in the order picked. A hole, cone
/// or boss often comes in as two half faces, and one click means the whole of it: a list of faces
/// to cut gets every piece; a list of holes, or of what a probe measures, gets one piece for the
/// whole wall. Where `listed` holds some of its pieces already (an older job may name one half,
/// or both), it is those, so a click anywhere on it takes it out whole.
fn whole_faces(st: &solidcraft_engine::doc::ModelState, form: &OperationForm, items: &[Sel], listed: &[String]) -> Vec<Sel> {
    use solidcraft_engine::doc::naming;
    let into_geometry = form.pick_into == PickInto::Geometry;
    let want = if into_geometry { form.strategy.geometry() } else { Geometry::Surfaces };
    let one = want == Geometry::Holes || (into_geometry && form.strategy.is_probe());
    if !one && want != Geometry::Surfaces {
        return items.to_vec();
    }
    let mut out: Vec<Sel> = Vec::new();
    // The faces each kept piece stands for, by body.
    let mut covered: Vec<(&str, usize)> = Vec::new();
    for item in items {
        let Sel::Face { body, index, point } = item else {
            out.push(item.clone());
            continue;
        };
        if covered.contains(&(body.as_str(), *index)) {
            continue;
        }
        let pieces = whole_of(st, body, *index);
        covered.extend(pieces.iter().map(|p| (body.as_str(), *p)));
        let face = |index: usize| Sel::Face { body: body.clone(), index, point: *point };
        let in_list: Vec<usize> = st.body(body).map_or_else(Vec::new, |b| {
            let names = naming::face_names(b);
            pieces.iter().copied().filter(|p| names.get(*p).is_some_and(|n| listed.contains(&format_geometry_ref(body, n)))).collect()
        });
        if !in_list.is_empty() {
            out.extend(in_list.into_iter().map(face));
        } else if one {
            out.push(face(*index));
        } else {
            out.extend(pieces.into_iter().map(face));
        }
    }
    out
}

/// Every piece of the round face `index` is part of, itself first; a flat face is itself alone.
fn whole_of(st: &solidcraft_engine::doc::ModelState, body: &str, index: usize) -> Vec<usize> {
    st.body(body).map_or_else(|| vec![index], |b| solidcraft_engine::cmd::manufacture_plane::whole_round_faces(b, &[index]))
}

/// The list a pick goes into.
fn picking_into(form: &OperationForm) -> &[String] {
    match form.pick_into {
        PickInto::Boundary => &form.boundary_faces,
        PickInto::Group(i) => form.groups.get(i).map_or(&[], |g| &g.faces),
        _ => &form.geometry,
    }
}

/// A modelled chamfer picked: Width becomes what is cut past it, 0 to cut it as modelled
/// (George, 2026-12-22, like Fusion), with a note giving the modelled chamfer's own width; and
/// its angle, which [`chamfer_angle_off`] checks against the chosen tool.
fn take_chamfer_size(app: &SolveApp, form: &mut OperationForm, size: solidcraft_engine::cmd::manufacture_plane::ChamferFace) {
    form.chamfer_width = length_input::shown(&app.session.doc, 0.0);
    form.chamfer_width_saved_old = None;
    form.modelled_chamfer_angle = Some(size.angle);
    let modelled = length_input::shown(&app.session.doc, size.width);
    form.note = Some(tr!("ui.cam_op_chamfer_past_model", width = &modelled).to_string());
}

/// Two Width lengths closer than this (mm) are the same Width: above the form's own rounding
/// (six places of the design's unit, 0.0000005 in = 0.0000127 mm), far below a width anyone types.
const SAME_WIDTH_MM: f64 = 1e-4;

/// Chamfer mill sides this far (radians) from the modelled chamfer's slope don't cut it as modelled.
const CHAMFER_ANGLE_OFF: f64 = 0.5 * std::f64::consts::PI / 180.0;

/// The warning, kept apart from the form's other notes, when the chosen tool's side is not at
/// the picked modelled chamfer's slope (it would not cut the face as modelled); `None` for a
/// tool with no tip angle or no modelled chamfer picked.
pub(crate) fn chamfer_angle_off(doc: &Document, form: &OperationForm) -> Option<String> {
    let angle = form.modelled_chamfer_angle?;
    let flank = doc.manufacture.tool(&form.tool)?.tip_angle? / 2.0;
    let deg = |r: f64| format!("{}°", trim_number((r.to_degrees() * 100.0).round() / 100.0));
    ((flank - angle).abs() > CHAMFER_ANGLE_OFF).then(|| tr!("ui.cam_op_chamfer_angle_off", angle = &deg(angle), tool = &deg(flank)).to_string())
}

/// Every face of `colour` on the setup's part bodies into the list being picked, or out of it
/// when all of them are in already.
pub(crate) fn pick_colour(app: &mut SolveApp, form: &mut OperationForm, colour: [u8; 3]) {
    let Ok(st) = app.session.world_state() else { return };
    form.colour = Some(colour);
    let want = if form.pick_into == PickInto::Geometry { form.strategy.geometry() } else { Geometry::Surfaces };
    let faces: Vec<Sel> = colours_of(app, form).iter().filter(|(c, _)| *c == colour).flat_map(|(_, f)| f.iter().cloned()).collect();
    let picked = {
        // Each face of the colour stands for what a click on it would (selection plan, step 2):
        // a wall for its loop on a contour or chamfer, a floor for itself on a pocket, a hole's
        // wall for its hole. Faces the operation can't use are left out and counted.
        let mut items: Vec<Sel> = Vec::new();
        let mut wall_why: Option<String> = None;
        for face in &faces {
            let (more, _, why) = expand_click(&st, &app.session, form, face, false);
            for m in more {
                if !items.contains(&m) {
                    items.push(m);
                }
            }
            if wall_why.is_none() {
                wall_why = why;
            }
        }
        let items = whole_faces(&st, form, &items, picking_into(form));
        let at = Level { session: &app.session, state: &st, setup: &form.setup, plane: form.plane(), walls: form.strategy == StrategyChoice::Bore };
        let mut picked = refs_from_selection(&at, &items, want);
        if wall_why.is_some() {
            picked.why = wall_why;
        }
        picked
    };
    take_picked(app, form, picked, want);
    form.auto_holes = false;
}

/// Whether two picks are the same face or the same edge.
fn same_pick(a: &Sel, b: &Sel) -> bool {
    same_face(a, b) || matches!((a, b), (Sel::Edge { body: x, index: i, .. }, Sel::Edge { body: y, index: j, .. }) if x == y && i == j)
}

/// Whether two picks are the same face.
fn same_face(a: &Sel, b: &Sel) -> bool {
    matches!((a, b), (Sel::Face { body: x, index: i, .. }, Sel::Face { body: y, index: j, .. }) if x == y && i == j)
}

/// The faces by colour the form last built, and what they were built from.
#[derive(Clone, Debug, Default)]
pub(crate) struct ColourCache {
    built_from: Option<ColourKey>,
    colours: Rc<Vec<([u8; 3], Vec<Sel>)>>,
}

#[derive(Clone, Debug)]
struct ColourKey {
    model: std::sync::Arc<solidcraft_engine::doc::ModelState>,
    setup: String,
    bodies: Vec<String>,
    paint: solidcraft_engine::doc::appearance::Appearances,
}

/// [`face_colours`] for the form's setup, from the form's cache while nothing it reads changed.
pub(crate) fn colours_of(app: &SolveApp, form: &mut OperationForm) -> Rc<Vec<([u8; 3], Vec<Sel>)>> {
    let doc = &app.session.doc;
    let Ok(model) = app.session.world_state() else { return Rc::default() };
    let bodies = doc.manufacture.setup(&form.setup).map(|s| s.part_bodies.as_slice()).unwrap_or_default();
    let fresh = form
        .colour_cache
        .built_from
        .as_ref()
        .is_some_and(|k| std::sync::Arc::ptr_eq(&k.model, &model) && k.setup == form.setup && k.bodies == bodies && k.paint == doc.appearances);
    if !fresh {
        let key = ColourKey { model, setup: form.setup.clone(), bodies: bodies.to_vec(), paint: doc.appearances.clone() };
        form.colour_cache = ColourCache { built_from: Some(key), colours: Rc::new(face_colours(app, &form.setup)) };
    }
    form.colour_cache.colours.clone()
}

/// The pick list as the form shows it, and what it was built from.
#[derive(Clone, Debug, Default)]
pub(crate) struct Shown {
    built_from: Option<(std::sync::Arc<solidcraft_engine::doc::ModelState>, Vec<String>, Vec<(String, f64)>, bool)>,
    pub(crate) rows: Vec<PickRow>,
}

/// One row of the pick list: what it says, the picks in it (indices into the geometry) and
/// those picks on the model.
#[derive(Clone, Debug)]
pub(crate) struct PickRow {
    pub(crate) label: String,
    pub(crate) refs: Vec<usize>,
    pub(crate) sels: Vec<Sel>,
    /// What the row is, for the count line over the list.
    pub(crate) kind: RowKind,
    /// How long a contour's loop is, mm.
    pub(crate) length: Option<f64>,
    /// Where a contour's loop has its number on the part, halfway along its first edge.
    pub(crate) at: Option<solidcraft_kernel::api::record::Vec3>,
}

/// How long the edges `sels` are together, mm, and the point halfway along the first; none where the
/// kernel has no exact curve for one of them.
fn loop_measures(st: &solidcraft_engine::doc::ModelState, sels: &[Sel]) -> (Option<f64>, Option<solidcraft_kernel::api::record::Vec3>) {
    let measure = |s: &Sel| {
        let Sel::Edge { body, index, .. } = s else { return None };
        let exact = st.body(body)?.body.edge_exact(*index)?;
        solidcraft_kernel::curves::length_and_midpoint(exact.parameters(), Some(exact.interval))
    };
    let first = sels.first().and_then(measure);
    let rest: Option<f64> = sels.iter().skip(1).map(|s| measure(s).map(|(length, _)| length)).sum();
    (first.zip(rest).map(|((length, _), rest)| length + rest), first.map(|(_, mid)| mid.into()))
}

/// The count line over an edge list: loops, chains and single edges, each when there are any
/// ("Loops: 2, Edges: 1").
fn edge_counts(rows: &[PickRow]) -> String {
    let n = |k: RowKind| rows.iter().filter(|r| r.kind == k).count();
    let (loops, chains, edges) = (n(RowKind::Loop).to_string(), n(RowKind::Chain).to_string(), (n(RowKind::Edge) + n(RowKind::Ring)).to_string());
    let mut parts = Vec::new();
    if loops != "0" {
        parts.push(tr!("ui.cam_op_count_loops", count = &loops).to_string());
    }
    if chains != "0" {
        parts.push(tr!("ui.cam_op_count_chains", count = &chains).to_string());
    }
    if edges != "0" {
        parts.push(tr!("ui.cam_op_edges_picked", count = &edges).to_string());
    }
    if parts.is_empty() { tr!("ui.cam_op_edges_picked", count = "0").to_string() } else { parts.join(", ") }
}

/// What one pick row stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    Loop,
    Chain,
    Edge,
    /// One edge that is a whole loop by itself, a hole's rim.
    Ring,
    Hole,
    Face,
    Missing,
}

/// Edges whose heights differ by no more than this (mm) are at one Z in the pick list's words.
const Z_SAME: f64 = 1e-6;

/// Build the pick rows again when the model or the picks changed.
pub(crate) fn refresh_shown(app: &SolveApp, form: &mut OperationForm) {
    let Ok(st) = app.session.world_state() else { return };
    let edges = form.pick_into == PickInto::Geometry && form.strategy.geometry() == Geometry::Edges;
    let fresh = form
        .shown
        .built_from
        .as_ref()
        .is_some_and(|(m, g, d, e)| std::sync::Arc::ptr_eq(m, &st) && *g == form.geometry && *d == form.diameters && *e == edges);
    if !fresh {
        form.shown = Shown { rows: pick_rows(app, &st, form, edges), built_from: Some((st, form.geometry.clone(), form.diameters.clone(), edges)) };
        form.hover_row = None;
        if matches!(form.strategy, StrategyChoice::Contour | StrategyChoice::Chamfer) && edges && !form.open_chain_set {
            let open = open_picks(&form.shown.rows);
            set_open_chain(form, open);
        }
        if form.strategy == StrategyChoice::Contour && edges {
            sides_by_walls(app, form);
        }
    }
}

/// Whether a contour's picks leave open ends: a chain of edges that doesn't close, or an edge
/// picked alone. One click takes a whole loop or chain, so a lone edge was picked as one on
/// purpose and only it is cut (2026-12-22: one edge at each end of a
/// block; it used to mean its whole loop).
pub(crate) fn open_picks(rows: &[PickRow]) -> bool {
    rows.iter().any(|r| matches!(r.kind, RowKind::Chain | RowKind::Edge))
}

/// Puts each loop of a contour on its air side: inside a pocket's or a window's and round a boss's or
/// the part's own. One settled before stays, and one picked after a person chose On is On too.
fn sides_by_walls(app: &SolveApp, form: &mut OperationForm) {
    let picks: BTreeSet<&String> = form.geometry.iter().collect();
    form.sides.retain(|pick, _| picks.contains(pick));
    form.sided.retain(|pick| picks.contains(pick));
    form.unread_sides.retain(|pick| picks.contains(pick));
    // A file names a loop by one of its picks, and a pick can join two: the first listed is the
    // side of them all, as it is for the cut.
    for row in &form.shown.rows {
        let picks = || row.refs.iter().filter_map(|i| form.geometry.get(*i));
        let Some(first) = picks().next() else { continue };
        match form.sides.get(first).copied() {
            Some(side) => form.sides.extend(picks().map(|pick| (pick.clone(), side))),
            None => picks().for_each(|pick| {
                form.sides.remove(pick);
            }),
        }
    }
    if form.contour_open_chain {
        return;
    }
    let Ok(st) = app.session.world_state() else { return };
    let new = |r: &PickRow| !form.side_set || !r.refs.iter().any(|i| form.geometry.get(*i).is_some_and(|pick| form.sided.contains(pick)));
    let on = form.side == 2 && form.side_set;
    let new: Vec<(usize, &PickRow)> = form.shown.rows.iter().enumerate().filter(|(_, r)| new(r)).collect();
    // All at once: each asked about by itself reads the whole part again.
    let first = |r: &PickRow| match r.sels.first() {
        Some(Sel::Edge { body, index, .. }) if !on => Some((body.clone(), *index)),
        _ => None,
    };
    let firsts: Vec<Option<(String, usize)>> = new.iter().map(|(_, r)| first(r)).collect();
    let asked: Vec<(&str, usize)> = firsts.iter().flatten().map(|(body, index)| (body.as_str(), *index)).collect();
    let mut inside =
        solidcraft_engine::cmd::manufacture_plane::contours_inside_each(&st, &app.session, &form.setup, form.plane(), &asked).into_iter();
    let mut by_wall = |asked: &Option<(String, usize)>| asked.as_ref().and_then(|_| inside.next().flatten()).map(usize::from);
    let found: Vec<(usize, Option<usize>)> = new.iter().zip(&firsts).map(|((i, _), asked)| (*i, by_wall(asked))).collect();
    let unread = new.iter().zip(&found).filter(|((_, r), (_, side))| !on && side.is_none() && matches!(r.kind, RowKind::Loop | RowKind::Ring));
    let unread: Vec<String> = unread.flat_map(|((_, r), _)| r.refs.iter().filter_map(|i| form.geometry.get(*i)).cloned()).collect();
    form.unread_sides.extend(unread);
    if !form.side_set {
        form.sides.clear();
        if let Some(first) = found.iter().find_map(|(_, side)| *side) {
            form.side = first;
        }
    }
    for (row, side) in found {
        form.put_side(row, side.unwrap_or(form.side));
    }
    form.sided = form.geometry.iter().cloned().collect();
}

/// Ticks or unticks Open chain, keeping the closed-chain side the person had and putting it back
/// when the box is unticked.
pub(crate) fn set_open_chain(form: &mut OperationForm, open: bool) {
    if open == form.contour_open_chain {
        return;
    }
    if open {
        form.closed_side = Some((form.side, form.sides.clone()));
        // An open chain is cut on its air side or on the edge, never the metal side.
        let open = |side: usize| if side == 2 { 2 } else { 0 };
        form.side = open(form.side);
        let base = form.side;
        form.sides.values_mut().for_each(|side| *side = open(*side));
        form.sides.retain(|_, side| *side != base);
    } else if let Some((side, sides)) = form.closed_side.take() {
        (form.side, form.sides) = (side, sides);
    }
    form.contour_open_chain = open;
}

/// What a click on an edge takes: its whole loop, that edge alone, or, for a contour and a chamfer,
/// the edges picked as an open chain and nothing past their ends. One choice by hand stays.
fn pick_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let chains = matches!(form.strategy, StrategyChoice::Contour | StrategyChoice::Chamfer);
    let ways = [tr!("ui.cam_op_pick_loop"), tr!("ui.cam_op_pick_edge"), tr!("ui.cam_op_pick_chain")];
    let ways = if chains { &ways[..] } else { &ways[..2] };
    // Edges that happen to leave an open chain are no Chain by hand: the pick stays as it was.
    let was = match (chains && form.contour_open_chain && form.open_chain_set, form.single_edges) {
        (true, _) => 2,
        (false, single) => usize::from(single),
    };
    let mut now = was;
    ui_kit::row(ui, tr!("ui.cam_op_row_pick"), |ui| ui_kit::segmented(ui, &mut now, ways, ui_kit::Segments::default()));
    if now != was {
        choose_pick(form, now);
    }
}

/// A click takes a whole loop (0), an edge alone (1) or a chain (2) from now on. Only Chain says by
/// hand that the picks are open; with the others that goes by what is picked, so an edge picked
/// alone is cut alone.
pub(crate) fn choose_pick(form: &mut OperationForm, pick: usize) {
    form.single_edges = pick == 1;
    if matches!(form.strategy, StrategyChoice::Contour | StrategyChoice::Chamfer) {
        form.open_chain_set = pick == 2;
        let open = pick == 2 || open_picks(&form.shown.rows);
        set_open_chain(form, open);
    }
}

/// Something read off the part for the form's values, and what it was read from.
#[derive(Clone, Debug)]
pub(crate) struct PartRead<T> {
    pub(crate) read: Option<T>,
    built_from: Option<ReadKey>,
    /// Being read, for the values it was started on.
    pub(crate) job: Option<Arc<ReadJob<T>>>,
}

impl<T> Default for PartRead<T> {
    fn default() -> Self {
        Self { read: None, built_from: None, job: None }
    }
}

/// The session, its revision, the tool, and what of the operation a read goes by.
pub(crate) type ReadKey = (u64, u64, String, Value);

/// A read of the part on a worker thread; stopped when nobody waits for it any more.
#[derive(Debug)]
pub(crate) struct ReadJob<T> {
    of: ReadKey,
    stop: Arc<AtomicBool>,
    pub(crate) answer: Arc<OnceLock<Option<T>>>,
}

impl<T> Drop for ReadJob<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts `job` on a worker thread, which has the form drawn again when it is done.
#[cfg(not(target_arch = "wasm32"))]
fn start_read<T, J>(ctx: &egui::Context, of: ReadKey, job: J) -> Option<ReadJob<T>>
where
    T: Send + Sync + 'static,
    J: FnOnce(&AtomicBool) -> Option<T> + Send + 'static,
{
    let (stop, answer) = (Arc::new(AtomicBool::new(false)), Arc::new(OnceLock::new()));
    let (quit, put, ctx) = (Arc::clone(&stop), Arc::clone(&answer), ctx.clone());
    std::thread::Builder::new()
        .name("form's read of the part".into())
        .spawn(move || {
            // A panic leaves no answer rather than a form that waits for ever.
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&quit))).unwrap_or(None);
            let _ = put.set(read);
            ctx.request_repaint();
        })
        .ok()?;
    Some(ReadJob { of, stop, answer })
}

impl<T: Clone + Send + Sync + 'static> PartRead<T> {
    /// Whether the read for `key` has ended, with an answer or without one.
    pub(crate) fn settled(&self, key: &ReadKey) -> bool {
        self.built_from.as_ref() == Some(key)
    }

    /// Whether the read last asked for has ended, with an answer or without one.
    pub(crate) fn ended(&self) -> bool {
        self.built_from.is_some()
    }

    /// Nothing to read: no answer, and the one being read is stopped.
    pub(crate) fn clear(&mut self) {
        self.read = None;
        self.built_from = None;
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    /// The answer for `key`, read again when that changed: on a worker thread with `ctx`, so a big
    /// part never holds the form up, else at once. `begin` takes what is read off the design. No
    /// answer while there is none for the values as they are now, never one of others (Verify
    /// Vera, 2026-12-23).
    pub(crate) fn follow<J>(&mut self, ctx: Option<&egui::Context>, key: ReadKey, begin: impl FnOnce() -> Option<J>)
    where
        J: FnOnce(&AtomicBool) -> Option<T> + Send + 'static,
    {
        if self.built_from.as_ref() == Some(&key) {
            return;
        }
        self.read = None;
        self.built_from = None;
        if let Some(job) = &self.job {
            let Some(answer) = job.answer.get().cloned() else {
                // One read at a time: an older one is stopped, and the next starts when it has ended.
                if job.of != key {
                    job.stop.store(true, Ordering::Relaxed);
                }
                return;
            };
            let current = job.of == key && !job.stop.load(Ordering::Relaxed);
            self.job = None;
            if current {
                self.read = answer;
                self.built_from = Some(key);
                return;
            }
        }
        let Some(job) = begin() else {
            self.built_from = Some(key);
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ctx) = ctx {
            match start_read(ctx, key.clone(), job) {
                Some(job) => self.job = Some(Arc::new(job)),
                // No thread to be had: no line rather than a form held up.
                None => self.built_from = Some(key),
            }
            return;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
        self.read = job(&AtomicBool::new(false));
        self.built_from = Some(key);
    }
}

/// `kind` with only the values a read of the picks goes by, `passes` those of its passes.
fn read_by(kind: &Value, passes: &[&str]) -> Value {
    let mut by = kind.clone();
    let strategy = if by.get("strategy").is_some_and(Value::is_object) { by.get_mut("strategy") } else { Some(&mut by) };
    if let Some(at) = strategy.and_then(Value::as_object_mut) {
        at.retain(|k, _| ["strategy", "faces", "edges", "side", "from_outside", "open_chain", "passes"].contains(&k.as_str()));
        if let Some(p) = at.get_mut("passes").and_then(Value::as_object_mut) {
            p.retain(|k, _| passes.contains(&k.as_str()));
        }
    }
    by
}

/// Read again how the tool goes with the picks when either changed ([`PartRead::follow`]).
pub(crate) fn refresh_tool_fit(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    let reads = matches!(form.strategy, StrategyChoice::Pocket | StrategyChoice::Adaptive | StrategyChoice::Contour);
    let kind = if reads && form.kept_kind.is_none() && !form.geometry.is_empty() { form.kind(&app.session.doc).ok() } else { None };
    let Some(kind) = kind else { return form.tool_fit.clear() };
    // Not the values the fit doesn't go by, so typing a feed or a height never reads the part again.
    let by = read_by(&kind, &["bottom", "axial_stock_to_leave", "radial_stock_to_leave"]);
    let key = (app.session.uid, app.session.revision, form.tool.clone(), by);
    form.tool_fit.follow(ctx, key, || {
        let kind = serde_json::from_value::<OperationKind>(kind).ok()?;
        let job = begin_picks_fit(&app.session, &form.setup, form.editing.as_deref(), &form.tool, &kind)?;
        Some(move |stop: &AtomicBool| job.run(stop))
    });
}

/// A contour's tab boxes nobody typed in follow the picks. Between two reads they stay as they are.
pub(crate) fn refresh_starting_tabs(app: &SolveApp, form: &mut OperationForm) {
    let start = match &form.tool_fit.read {
        Some(PicksRead { tabs: Some(tabs), .. }) => tabs.clone(),
        None if !form.geometry.is_empty() => return,
        _ => Tabs::starting(0.0, 0.0),
    };
    form.contour_tabs.follow(&app.session.doc, &start);
}

/// What the form says of a tool too big for the picks: first where it doesn't go in, in orange,
/// then the stock it leaves in corners, which is everyday roughing.
pub(crate) fn tool_fit_lines(doc: &Document, form: &OperationForm) -> Vec<(String, ui_kit::StatusTone)> {
    let (Some(fit), Some(tool)) = (form.tool_fit.read.as_ref().map(|r| r.fit), doc.manufacture.tool(&form.tool)) else { return Vec::new() };
    let len = |mm: f64| length_input::shown(doc, mm);
    let stock = length_input::eval(doc, &form.radial_stock, ValueKind::Length).unwrap_or(0.0).max(0.0);
    let needs = len(tool.diameter + 2.0 * stock);
    let mut out = Vec::new();
    // Which pockets it is about, when there are several.
    let of = |line: String, count: usize| {
        if fit.pockets < 2 {
            line
        } else {
            tr!("ui.cam_op_fit_in_pockets", line = &line, count = &count.to_string(), all = &fit.pockets.to_string()).to_string()
        }
    };
    // Read off the picks: shown to .0001 in or .001 mm, not to the last digit of the arithmetic.
    let scale = solidcraft_engine::doc::expr::unit_info(length_input::unit(doc)).map_or(1.0, |(_, scale)| scale);
    let places = if length_input::unit(doc) == "in" { 1e4 } else { 1e3 };
    let read = |mm: f64| len((mm / scale * places).round() / places * scale);
    if let Some((count, width)) = fit.shut {
        out.push((of(tr!("ui.cam_op_fit_shut", needs = &needs, width = &read(width)).to_string(), count), ui_kit::StatusTone::Warning));
    }
    if let Some((count, width)) = fit.necked {
        out.push((of(tr!("ui.cam_op_fit_neck", needs = &needs, width = &read(width)).to_string(), count), ui_kit::StatusTone::Warning));
    }
    let corners = match (fit.tight, fit.sharp) {
        (None, 0) => return out,
        (None, sharp) => tr!("ui.cam_op_fit_sharp", count = &sharp.to_string()),
        (Some((tight, radius)), 0) => tr!("ui.cam_op_fit_tight", count = &tight.to_string(), radius = &read(radius)),
        (Some((tight, radius)), sharp) => {
            tr!("ui.cam_op_fit_tight_and_sharp", count = &tight.to_string(), radius = &read(radius), sharp = &sharp.to_string())
        }
    };
    out.push((of(corners.to_string(), fit.cornered), ui_kit::StatusTone::Dim));
    out
}

/// A round hole's number of passes, and how many All takes.
fn bore_passes_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_bore_passes"), |ui| {
        ui_kit::text_row(ui, tr!("ui.cam_op_bore_passes"), &mut form.bore_passes, tr!("ui.cam_op_bore_passes_all"))
    });
    if let Some((few, many)) = form.bore_count.read.and_then(|c| c.all) {
        let count = if few == many { few.to_string() } else { format!("{few}-{many}") };
        ui_kit::status_line(ui, &tr!("ui.cam_op_bore_passes_count", count = &count), ui_kit::StatusTone::Dim);
    }
}

/// Something the engine works out of the form's values, and what it was read from.
#[derive(Clone, Debug)]
pub(crate) struct WorkedOut<T> {
    pub(crate) read: Option<T>,
    /// The session, its revision, the toolpaths made so far (an earlier drill's may just have
    /// landed) and changes of the fixture files, the tool and the operation as the form had it.
    built_from: Option<(u64, u64, (u64, u64), String, Value)>,
    /// How many times that came back with nothing: it is read again up to [`WORKED_OUT_TRIES`].
    tries: u8,
}

impl<T> Default for WorkedOut<T> {
    fn default() -> Self {
        Self { read: None, built_from: None, tries: 0 }
    }
}

/// How often a reading that came back with nothing is tried, so one failed read never leaves the row
/// blank until the form changes, and a lasting one costs three reads and not one a frame.
const WORKED_OUT_TRIES: u8 = 3;

impl<T> WorkedOut<T> {
    /// Reads again when the design, a toolpath, the tool or the operation changed.
    fn follow(&mut self, app: &SolveApp, tool: &str, kind: Value, read: impl FnOnce(&OperationKind) -> Option<T>) {
        // The fixture files are read beside the window: asked again once they are in.
        let files = solidcraft_engine::cmd::manufacture_fixture_files::fixture_files_changed();
        let key = (app.session.uid, app.session.revision, (toolpaths_made(), files), tool.to_string(), kind);
        let same = self.built_from.as_ref() == Some(&key);
        if same && (self.read.is_some() || self.tries >= WORKED_OUT_TRIES) {
            return;
        }
        self.tries = if same { self.tries + 1 } else { 1 };
        self.read = serde_json::from_value::<OperationKind>(key.4.clone()).ok().and_then(|k| read(&k));
        self.built_from = Some(key);
    }
}

/// Count a bore's passes again when the design, a toolpath or the form's values changed. While a value can't
/// be read, only the row stays as it was: a count of the old values would be wrong.
pub(crate) fn refresh_bore_count(app: &SolveApp, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Bore || form.kept_kind.is_some() {
        return;
    }
    let Ok(kind) = form.kind(&app.session.doc) else {
        if let Some(read) = &mut form.bore_count.read {
            read.all = None;
            read.applies |= form.geometry.is_empty();
        }
        form.bore_count.built_from = None;
        return;
    };
    let mut count = std::mem::take(&mut form.bore_count);
    count.follow(app, &form.tool, kind, |k| bore_passes(&app.session, &form.setup, form.editing.as_deref(), &form.tool, k));
    form.bore_count = count;
}

/// Reads how deep a drill goes again when the design, a toolpath or the form's values changed.
pub(crate) fn refresh_drill_deep(app: &SolveApp, form: &mut OperationForm) {
    let mut deep = std::mem::take(&mut form.drill_deep);
    if form.strategy != StrategyChoice::Drill || form.kept_kind.is_some() || form.geometry.is_empty() {
        return;
    }
    if let Ok(kind) = form.kind(&app.session.doc) {
        deep.follow(app, &form.tool, kind, |k| drill_depths(&app.session, &form.setup, form.editing.as_deref(), &form.tool, k));
        form.drill_deep = deep;
    }
}

/// The picks as rows: a whole loop of picked edges is one "Loop n (k edges)" row, a hole says its
/// diameter, and no row shows a persistent name.
fn pick_rows(app: &SolveApp, st: &solidcraft_engine::doc::ModelState, form: &OperationForm, edges: bool) -> Vec<PickRow> {
    use solidcraft_engine::cmd::manufacture_plane::{edge_chain, edge_height, edge_loop, face_height};
    use solidcraft_engine::doc::naming;
    let doc = &app.session.doc;
    let floors = form.pick_into == PickInto::Geometry && form.strategy.geometry() == Geometry::Floors;
    let bodies: Vec<String> = doc.manufacture.setup(&form.setup).map(|s| s.part_bodies.clone()).unwrap_or_default();
    let holes = form.pick_into == PickInto::Geometry && form.strategy.geometry() == Geometry::Holes;
    // Each body's names: its faces' (or edges') and, for holes, its edges' too (a drill's
    // chamfered hole picked by its top edge).
    let mut names: Vec<(String, Vec<String>, Vec<String>)> = Vec::new();
    let resolved: Vec<Option<(String, usize, bool)>> = form
        .geometry
        .iter()
        .map(|r| {
            let (body, name) = parse_geometry_ref(r);
            let candidates: Vec<&str> = match body {
                Some(b) => vec![b],
                None => bodies.iter().map(String::as_str).collect(),
            };
            candidates.into_iter().find_map(|b| {
                if !names.iter().any(|(n, _, _)| n == b) {
                    let (main, rims) = st
                        .body(b)
                        .map(|body| {
                            if edges {
                                (naming::edge_names(body), Vec::new())
                            } else if holes || floors {
                                (naming::face_names(body).to_vec(), naming::edge_names(body))
                            } else {
                                (naming::face_names(body).to_vec(), Vec::new())
                            }
                        })
                        .unwrap_or_default();
                    names.push((b.to_string(), main, rims));
                }
                let (_, main, rims) = names.iter().find(|(n, _, _)| n == b)?;
                match main.iter().position(|n| n == name) {
                    Some(i) => Some((b.to_string(), i, edges)),
                    None => rims.iter().position(|n| n == name).map(|i| (b.to_string(), i, true)),
                }
            })
        })
        .collect();
    let several = {
        let mut seen: Vec<&str> = resolved.iter().flatten().map(|(b, _, _)| b.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len() > 1
    };
    let sel = |b: &str, i: usize, edge: bool| {
        let point = solidcraft_kernel::api::record::Vec3::new(0.0, 0.0, 0.0);
        if edge { Sel::Edge { body: b.to_string(), index: i, point } } else { Sel::Face { body: b.to_string(), index: i, point } }
    };
    let mut used = vec![false; resolved.len()];
    let mut rows = Vec::new();
    let (mut loops, mut chains, mut singles) = (0, 0, 0);
    for i in 0..resolved.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let Some((body, index, is_edge)) = &resolved[i] else {
            let name = parse_geometry_ref(&form.geometry[i]).1;
            rows.push(PickRow {
                label: tr!("ui.cam_op_row_missing", name = name).to_string(),
                refs: vec![i],
                sels: Vec::new(),
                kind: RowKind::Missing,
                length: None,
                at: None,
            });
            continue;
        };
        let mut members = vec![i];
        let mut chain = false;
        let mut capped = false;
        let mut ring = false;
        // The pieces of one round face are one row, and light together.
        let pieces = if *is_edge || form.strategy.geometry() == Geometry::Floors { Vec::new() } else { whole_of(st, body, *index) };
        if pieces.len() > 1 {
            members = (0..resolved.len())
                .filter(|&j| !used[j] || j == i)
                .filter(|&j| resolved[j].as_ref().is_some_and(|(b, f, edge)| !edge && b == body && pieces.contains(f)))
                .collect();
        }
        if edges {
            let found = |lp: &[usize]| -> Vec<usize> {
                (0..resolved.len()).filter(|&j| resolved[j].as_ref().is_some_and(|(b, e, _)| b == body && lp.contains(e))).collect()
            };
            let lp = edge_loop(st, &app.session, &form.setup, form.plane(), body, *index);
            let in_loop = found(&lp);
            if lp.len() > 1 && in_loop.len() == lp.len() {
                members = in_loop;
            } else {
                let level = form.strategy != StrategyChoice::Trace;
                let ch = edge_chain(st, &app.session, &form.setup, form.plane(), body, *index, level);
                let in_chain = found(&ch.edges);
                ring = ch.closed && ch.edges.len() == 1;
                if ch.edges.len() > 1 && in_chain.len() == ch.edges.len() {
                    members = in_chain;
                    // A smooth chain that closes keeps the loop meaning and reads as a loop.
                    chain = !ch.closed;
                    capped = ch.capped;
                }
            }
        }
        for &j in &members {
            used[j] = true;
        }
        // Where a level row is (selection plan, step 3): one height along the tool axis, read
        // exactly, shown as Z in the operation's frame.
        let z = if edges {
            let heights: Vec<Option<[f64; 2]>> = members
                .iter()
                .filter_map(|&j| resolved[j].as_ref())
                .map(|(b, e, _)| edge_height(st, &app.session, &form.setup, form.plane(), b, *e))
                .collect();
            match heights.first() {
                Some(Some([lo, _])) if heights.iter().all(|h| h.is_some_and(|[a, b]| b - a <= Z_SAME && (a - lo).abs() <= Z_SAME)) => {
                    Some(length_input::shown(doc, *lo))
                }
                _ => None,
            }
        } else if floors && *is_edge {
            edge_height(st, &app.session, &form.setup, form.plane(), body, *index).map(|[lo, _]| length_input::shown(doc, lo))
        } else if floors {
            face_height(st, &app.session, &form.setup, form.plane(), body, *index).map(|h| length_input::shown(doc, h))
        } else {
            None
        };
        let count = members.len().to_string();
        let (label, kind) = if chain {
            chains += 1;
            let n = chains.to_string();
            let label = match &z {
                Some(z) => tr!("ui.cam_op_row_chain_z", n = &n, count = &count, z = z).to_string(),
                None => tr!("ui.cam_op_row_chain", n = &n, count = &count).to_string(),
            };
            (label, RowKind::Chain)
        } else if edges && members.len() > 1 {
            loops += 1;
            let n = loops.to_string();
            let label = match &z {
                Some(z) => tr!("ui.cam_op_row_loop_z", n = &n, count = &count, z = z).to_string(),
                None => tr!("ui.cam_op_row_loop", n = &n, count = &count).to_string(),
            };
            (label, RowKind::Loop)
        } else if floors && *is_edge {
            loops += 1;
            let n = loops.to_string();
            let label = match &z {
                Some(z) => tr!("ui.cam_op_row_inside_loop_z", n = &n, z = z).to_string(),
                None => tr!("ui.cam_op_row_inside_loop", n = &n).to_string(),
            };
            (label, RowKind::Loop)
        } else {
            singles += 1;
            let n = singles.to_string();
            match (form.diameters.iter().find(|(r, _)| *r == form.geometry[i]), &z) {
                _ if holes && *is_edge => (tr!("ui.cam_op_row_hole_top", n = &n).to_string(), RowKind::Hole),
                (Some((_, d)), _) if holes => {
                    (tr!("ui.cam_op_row_hole_d", n = &n, diameter = &length_input::shown(doc, *d)).to_string(), RowKind::Hole)
                }
                _ if holes => (tr!("ui.cam_op_row_hole", n = &n).to_string(), RowKind::Hole),
                (_, Some(z)) if edges => (tr!("ui.cam_op_row_edge_z", n = &n, z = z).to_string(), if ring { RowKind::Ring } else { RowKind::Edge }),
                _ if edges => (tr!("ui.cam_op_row_edge", n = &n).to_string(), if ring { RowKind::Ring } else { RowKind::Edge }),
                (_, Some(z)) => (tr!("ui.cam_op_row_floor_z", n = &n, z = z).to_string(), RowKind::Face),
                _ => (tr!("ui.cam_op_row_face", n = &n).to_string(), RowKind::Face),
            }
        };
        let label = if capped {
            // A walk that hit the limit says so, so a cut-short chain is never taken for a whole one.
            format!("{label} {}", tr!("ui.cam_op_row_capped", count = &solidcraft_engine::cmd::manufacture_plane::CHAIN_CAP.to_string()))
        } else {
            label
        };
        let label = if several { format!("{body}: {label}") } else { label };
        let round = if floors && *is_edge {
            opening_loop(&Level { session: &app.session, state: st, setup: &form.setup, plane: form.plane(), walls: false }, body, *index)
        } else {
            None
        };
        let sels: Vec<Sel> = if pieces.len() > 1 {
            pieces.iter().map(|&f| sel(body, f, false)).collect()
        } else if let Some(round) = round {
            round.into_iter().map(|e| sel(body, e, true)).collect()
        } else {
            members.iter().filter_map(|&j| resolved[j].as_ref().map(|(b, e, edge)| sel(b, *e, *edge))).collect()
        };
        let (length, at) = if edges && form.strategy == StrategyChoice::Contour { loop_measures(st, &sels) } else { (None, None) };
        rows.push(PickRow { label, refs: members, sels, kind, length, at });
    }
    rows
}

/// Work out what a click on the face or edge under the pointer would add ([`expand_click`]), once
/// per hovered item, and keep it for [`highlighted`]: the whole loop a wall or an edge stands for
/// is lit before the click. Nothing is lit for an item the list would not take.
fn preview_hover(app: &SolveApp, form: &mut OperationForm, alone: bool) {
    let item = match app.viewport.hover.as_ref() {
        Some(crate::viewport::Hit::Face { body, index, point, .. }) => Some(Sel::Face { body: body.clone(), index: *index, point: *point }),
        Some(crate::viewport::Hit::Edge { body, index, point, .. }) => Some(Sel::Edge { body: body.clone(), index: *index, point: *point }),
        _ => None,
    };
    let picking = matches!(form.pick_into, PickInto::Geometry | PickInto::Boundary | PickInto::Group(_));
    let (Some(item), Ok(st)) = (item.filter(|_| picking && form.kept_kind.is_none()), app.session.world_state()) else {
        form.hover_pick = (String::new(), Vec::new());
        form.hover_out = false;
        form.hover_on = None;
        return;
    };
    let (body, index, edge) = match &item {
        Sel::Face { body, index, .. } => (body, *index, false),
        Sel::Edge { body, index, .. } => (body, *index, true),
        _ => return,
    };
    // The preview is what a click would pick: keyed on everything that click reads, the
    // design's revision included (Verify Vera on the picking plan).
    let key = format!(
        "{:p}|{}|{}|{body}|{index}|{edge}|{:?}|{:?}|{:?}|{alone}|{}|{:?}|{:?}",
        std::sync::Arc::as_ptr(&st),
        app.session.revision,
        form.setup,
        form.strategy,
        form.pick_into,
        form.plane(),
        form.single_edges,
        form.geometry,
        form.boundary_faces
    );
    if form.hover_pick.0 == key {
        return;
    }
    let into_geometry = form.pick_into == PickInto::Geometry;
    let want = if into_geometry { form.strategy.geometry() } else { Geometry::Surfaces };
    let (sels, picked) = if want == Geometry::None {
        (Vec::new(), false)
    } else {
        let (items, _, _) = expand_click(&st, &app.session, form, &item, alone || form.single_edges);
        let items = whole_faces(&st, form, &items, picking_into(form));
        let at = Level { session: &app.session, state: &st, setup: &form.setup, plane: form.plane(), walls: form.strategy == StrategyChoice::Bore };
        let refs = refs_from_selection(&at, &items, want).refs;
        // A click on what is all picked already takes it out (take_picked): shown so.
        let list = match form.pick_into {
            PickInto::Boundary => Some(&form.boundary_faces),
            PickInto::Group(i) => form.groups.get(i).map(|g| &g.faces),
            _ => Some(&form.geometry),
        };
        let out = want != Geometry::Surface && !refs.is_empty() && list.is_some_and(|l| refs.iter().all(|r| l.contains(r)));
        // Every piece of a round face lights, also where one piece stands for the whole of it.
        let lit = items.into_iter().flat_map(|i| match i {
            Sel::Face { body, index, point } if want != Geometry::Floors => {
                whole_of(&st, &body, index).into_iter().map(|index| Sel::Face { body: body.clone(), index, point }).collect()
            }
            // An opening's edge lights its whole loop.
            Sel::Edge { body, index, point } if want == Geometry::Floors => {
                opening_loop(&at, &body, index).unwrap_or_default().into_iter().map(|e| Sel::Edge { body: body.clone(), index: e, point }).collect()
            }
            other => vec![other],
        });
        if refs.is_empty() { (Vec::new(), false) } else { (lit.collect(), out) }
    };
    // Right after a click the view shows what it did, not what the next one would do: the hole just
    // picked is lit under the pointer, one just taken out isn't.
    let on = (body.clone(), index, edge);
    let clicked = form.hover_on.as_ref().is_some_and(|h| h.on == on && (h.clicked || h.picked != picked));
    form.hover_on = Some(HoverOn { on, picked, clicked });
    form.hover_pick = (key, sels);
    form.hover_out = picked != clicked;
}

/// [`OperationForm::hover_on`]: the body, the face's or the edge's index, and whether it is an edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverOn {
    on: (String, usize, bool),
    picked: bool,
    clicked: bool,
}

/// The open form's own look at what the pointer is on, as the view has just worked it out: drawn
/// before the view, the form alone would light the picks a frame late.
pub(crate) fn hover_now(app: &mut SolveApp, alone: bool) {
    let Some(mut w) = app.manufacture.take() else { return };
    if let Some(crate::manufacture_window::Form::Operation(form)) = &mut w.form {
        preview_hover(app, form, alone);
    }
    app.manufacture = Some(w);
}

/// Whether a form is open whose picks the view lights ([`highlighted`]).
pub(crate) fn lights(app: &SolveApp) -> bool {
    app.manufacture.as_ref().is_some_and(|w| matches!(w.form, Some(crate::manufacture_window::Form::Operation(_))))
}

/// What an open operation form lights on the model: its picks, or only the row the pointer is on.
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    let Some(crate::manufacture_window::Form::Operation(f)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else {
        return Vec::new();
    };
    // Measured on the stock or a fixture, the part's picks are out of it, and so are unlit.
    if f.strategy == StrategyChoice::Probe && !f.probe_on.on_part() {
        return Vec::new();
    }
    match f.hover_row.and_then(|r| f.shown.rows.get(r)) {
        Some(row) => row.sels.clone(),
        // Over something picked already, it goes unlit: the click would take it out.
        None if f.hover_out => {
            f.shown.rows.iter().flat_map(|r| r.sels.iter().cloned()).filter(|s| !f.hover_pick.1.iter().any(|h| same_pick(h, s))).collect()
        }
        None => f.shown.rows.iter().flat_map(|r| r.sels.iter().cloned()).chain(f.hover_pick.1.iter().cloned()).collect(),
    }
}

/// The colours the faces of the setup's part bodies are shown in, each with its faces as picks,
/// in the order first met: a face's own colour (painted here or brought in with a STEP file), else
/// its body's. Faces with neither are left out.
pub(crate) fn face_colours(app: &SolveApp, setup: &str) -> Vec<([u8; 3], Vec<Sel>)> {
    let doc = &app.session.doc;
    let Ok(st) = app.session.world_state() else { return Vec::new() };
    let Some(s) = doc.manufacture.setup(setup) else { return Vec::new() };
    let to8 = |c: [f32; 3]| c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut out: Vec<([u8; 3], Vec<Sel>)> = Vec::new();
    for name in &s.part_bodies {
        let Some(b) = st.body(name) else { continue };
        let count = solidcraft_engine::doc::naming::face_names(b).len();
        let own = doc.face_colors(b);
        let body = doc.body_color(b);
        for index in 0..count {
            let colour = own.iter().rev().find(|(i, _)| *i == index).map(|(_, l)| l.rgb()).or(body);
            let Some(colour) = colour.map(to8) else { continue };
            let face = Sel::Face { body: name.clone(), index, point: solidcraft_kernel::api::record::Vec3::new(0.0, 0.0, 0.0) };
            match out.iter_mut().find(|(c, _)| *c == colour) {
                Some((_, faces)) => faces.push(face),
                None => out.push((colour, vec![face])),
            }
        }
    }
    out
}

/// Put what a pick gave into the list being picked: added, or taken out when all of it is in.
fn take_picked(app: &mut SolveApp, form: &mut OperationForm, picked: Picked, want: Geometry) {
    let into_geometry = form.pick_into == PickInto::Geometry;
    if picked.refs.is_empty() {
        form.note = Some(picked.why.unwrap_or_else(|| need_note(want)));
        return;
    }
    form.note = (picked.skipped > 0).then(|| match &picked.why {
        Some(why) => format!("{} {why}", tr!("ui.cam_op_skipped", count = &picked.skipped.to_string())),
        None => tr!("ui.cam_op_skipped", count = &picked.skipped.to_string()).to_string(),
    });
    let list = match form.pick_into {
        PickInto::Boundary => &mut form.boundary_faces,
        PickInto::Group(i) => match form.groups.get_mut(i) {
            Some(g) => &mut g.faces,
            None => return,
        },
        _ => &mut form.geometry,
    };
    if want == Geometry::Surface {
        *list = picked.refs;
    } else if picked.refs.iter().all(|r| list.contains(r)) {
        list.retain(|g| !picked.refs.contains(g));
    } else {
        for r in picked.refs {
            if !list.contains(&r) {
                list.push(r);
            }
        }
    }
    if into_geometry {
        measure_what_was_picked(app, form);
        measure(app, form);
    }
}

/// Sets what a probing measures by the part's picked faces, when those changed since it was last
/// set or read. Faces on the stock and the fixtures are read in `manufacture_probe_pick`.
fn measure_what_was_picked(app: &SolveApp, form: &mut OperationForm) {
    if !form.strategy.is_probe() || !form.probe_on.on_part() {
        return;
    }
    let changed = form.probe_kind_for != form.geometry;
    if !changed && form.probe_faces.as_ref().is_some_and(|(of, _)| *of == form.geometry) {
        return;
    }
    form.probe_kind_for.clone_from(&form.geometry);
    let (Ok(st), Some(setup)) = (app.session.world_state(), app.session.doc.manufacture.setup(&form.setup)) else { return };
    let faces = probe_faces(&st, setup, form.plane(), &form.geometry);
    if let Some(faces) = faces.as_ref().filter(|_| changed) {
        form.measure_by(faces);
    }
    // Read with the top picked by itself, and kept while the walls round it are picked with it.
    let round = |top: &String| walls_round_top(&st, setup, form.plane(), top).map(|walls| (top.clone(), walls));
    if let [top] = &form.geometry[..] {
        form.probe_round_top = round(top);
    } else if form.probe_round_top.is_none() && faces.as_ref().is_some_and(ProbeFaces::top_first) {
        // A saved one: the top is any of its picks.
        form.probe_round_top = form.geometry.iter().find_map(round);
    }
    form.probe_faces = Some((form.geometry.clone(), faces));
}

/// Fill the heights from the exact geometry (`cam.geometry.measure`). Where that command is not
/// there or refuses, the heights stay as they are for the person to type.
pub(crate) fn measure(app: &mut SolveApp, form: &mut OperationForm) {
    let heights = form.strategy.has_passes() || form.strategy == StrategyChoice::Engrave;
    // Holes are measured for their sizes even where the heights come from elsewhere.
    let sizes = form.strategy.geometry() == Geometry::Holes;
    if !(heights || sizes) || solidcraft_engine::find_command("cam.geometry.measure").is_none() {
        return;
    }
    let mut params = json!({"setup": form.setup, "refs": form.geometry});
    if let (Some((origin, x_axis, z_axis)), Some(o)) = (form.plane(), params.as_object_mut()) {
        o.insert("work_plane".into(), json!({"origin": origin, "x_axis": x_axis, "z_axis": z_axis}));
    }
    if let Ok(answer) = app.run("cam.geometry.measure", params) {
        let items = answer.get("items").and_then(Value::as_array).into_iter().flatten();
        let walls = items.clone().map(|i| {
            let z = |key: &str| i.get(key).and_then(Value::as_f64);
            let round = i.get("kind").and_then(Value::as_str) == Some("cylinder");
            if round { Some([z("z_max")?, z("z_min")?, z("diameter")?]) } else { None }
        });
        form.walls = walls.collect::<Option<Vec<_>>>().unwrap_or_default();
        form.diameters = items.filter_map(|i| Some((i.get("ref")?.as_str()?.to_string(), i.get("diameter")?.as_f64()?))).collect();
        if heights {
            form.take_heights(&app.session.doc, &answer);
        }
    }
}

/// How close a hole must be to a drill's diameter for the drill to be picked for it, mm.
const DRILL_FITS: f64 = 0.01;

/// A new drilling picks every hole of its tool's size (George, 2026-12-07: the holes for the
/// tool, in one operation), once per tool, while its holes are empty or still that pick; holes
/// picked by hand are never replaced.
pub(crate) fn holes_for_tool(app: &mut SolveApp, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Drill || form.editing.is_some() || form.kept_kind.is_some() || form.tool.is_empty() {
        return;
    }
    // A chamfering tool's size says nothing of the holes': holes picked by the drill's size go.
    if form.hole_chamfer {
        if form.auto_holes {
            form.geometry.clear();
            form.auto_holes = false;
            form.note = None;
        }
        form.auto_holes_for = None;
        return;
    }
    if form.auto_holes_for.as_deref() == Some(form.tool.as_str()) {
        return;
    }
    form.auto_holes_for = Some(form.tool.clone());
    if !(form.geometry.is_empty() || form.auto_holes) {
        return;
    }
    let Some(d) = app.session.doc.manufacture.tool(&form.tool).map(|t| t.diameter).filter(|d| *d > 0.0) else { return };
    form.geometry.clear();
    add_holes(app, form, |h| (h - d).abs() <= DRILL_FITS);
    form.auto_holes = !form.geometry.is_empty();
    let size = length_input::shown(&app.session.doc, d);
    form.note = Some(tr!("ui.cam_op_holes_for_tool", count = &form.geometry.len().to_string(), size = &size).to_string());
}

/// How close two hole diameters must be to count as the same size, mm.
const HOLE_SIZE_TOL: f64 = 0.001;

/// Every hole in the setup's part bodies the strategy can take, with its diameter, as
/// `cam.geometry.measure` reads them.
pub(crate) fn all_holes(app: &mut SolveApp, form: &OperationForm) -> Vec<(String, f64)> {
    use solidcraft_engine::doc::naming;
    let Ok(st) = app.session.world_state() else { return Vec::new() };
    let bodies: Vec<String> = app.session.doc.manufacture.setup(&form.setup).map(|s| s.part_bodies.clone()).unwrap_or_default();
    let faces: Vec<Sel> = bodies
        .iter()
        .filter_map(|b| st.body(b).map(|body| (b, naming::face_names(body).len())))
        .flat_map(|(b, n)| {
            (0..n).map(move |index| Sel::Face { body: b.clone(), index, point: solidcraft_kernel::api::record::Vec3::new(0.0, 0.0, 0.0) })
        })
        .collect();
    let refs = {
        let at = Level { session: &app.session, state: &st, setup: &form.setup, plane: form.plane(), walls: false };
        let walls: Vec<Sel> = faces
            .into_iter()
            .filter(|f| {
                matches!(f, Sel::Face { body, index, .. } if face_level(&st, &app.session, &form.setup, form.plane(), body, *index) == FaceLevel::Along)
            })
            .collect();
        // A wall in two halves is one hole.
        refs_from_selection(&at, &whole_faces(&st, form, &walls, &form.geometry), Geometry::Holes).refs
    };
    if refs.is_empty() || solidcraft_engine::find_command("cam.geometry.measure").is_none() {
        return Vec::new();
    }
    let mut params = json!({"setup": form.setup, "refs": refs});
    if let (Some((origin, x_axis, z_axis)), Some(o)) = (form.plane(), params.as_object_mut()) {
        o.insert("work_plane".into(), json!({"origin": origin, "x_axis": x_axis, "z_axis": z_axis}));
    }
    let Ok(answer) = app.run("cam.geometry.measure", params) else { return Vec::new() };
    let items = answer.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    items.iter().filter_map(|i| Some((i.get("ref")?.as_str()?.to_string(), i.get("diameter")?.as_f64()?))).collect()
}

/// Add to the picks every hole whose diameter passes `keep`, and say how many came in.
fn add_holes(app: &mut SolveApp, form: &mut OperationForm, keep: impl Fn(f64) -> bool) {
    let before = form.geometry.len();
    for (r, d) in all_holes(app, form) {
        if keep(d) && !form.geometry.contains(&r) {
            form.geometry.push(r);
        }
    }
    let added = form.geometry.len() - before;
    form.note = Some(tr!("ui.cam_op_holes_added", count = &added.to_string()).to_string());
    measure(app, form);
}

/// What a Tool orientation button asks of the work plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaneChange {
    /// Make it from the selected flat face.
    Face,
    /// Lay X along the selected edge.
    Edge,
    /// Take X from the WCS again.
    WcsX,
    Flip,
    /// Check the plane as it is against the setup's machine.
    Check,
}

/// The first face (or edge) in `selection`, by reference.
fn first_pick(st: &solidcraft_engine::doc::ModelState, selection: &[Sel], edge: bool) -> Option<String> {
    use solidcraft_engine::doc::naming;
    selection.iter().find_map(|item| match (item, edge) {
        (Sel::Face { body, index, .. }, false) => st.body(body).and_then(|b| naming::face_names(b).get(*index).map(|n| format_geometry_ref(body, n))),
        (Sel::Edge { body, index, .. }, true) => st.body(body).and_then(|b| naming::edge_names(b).get(*index).map(|n| format_geometry_ref(body, n))),
        _ => None,
    })
}

fn three(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    match a.as_slice() {
        [x, y, z] => Some([x.as_f64()?, y.as_f64()?, z.as_f64()?]),
        _ => None,
    }
}

/// What `cam.work_plane` answered, for the form: the rotary positions, else what it did not check.
pub(crate) fn plane_info(answer: &Value) -> String {
    let turns: Vec<String> = answer
        .get("rotary")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(|p| Some(format!("{}{}", p.get("address")?.as_str()?, trim_number(p.get("degrees")?.as_f64()?)))).collect())
        .unwrap_or_default();
    match answer.get("note").and_then(Value::as_str) {
        Some(note) => note.to_string(),
        None if turns.is_empty() => tr!("ui.cam_op_plane_no_turn").to_string(),
        None => tr!("ui.cam_op_plane_rotary", angles = &turns.join(" ")),
    }
}

/// Make, change or check the form's work plane through `cam.work_plane`. A refusal (not a flat
/// face, an edge along the tool axis) is kept in `plane_note` and the plane stays as it was; a
/// plane the machine can't turn to is taken, with why shown in red.
pub(crate) fn pick_plane(app: &mut SolveApp, form: &mut OperationForm, change: PlaneChange) {
    let Ok(st) = app.session.world_state() else { return };
    let (mut face, mut edge, mut flip) = (form.plane_face.clone(), form.plane_x_edge.clone(), form.plane_flip);
    match change {
        PlaneChange::Face => match first_pick(&st, &app.session.selection, false) {
            Some(f) => {
                face = Some(f);
                edge = None;
                flip = false;
            }
            None => {
                form.plane_note = Some(tr!("ui.cam_op_plane_need_face").to_string());
                return;
            }
        },
        PlaneChange::Edge => match first_pick(&st, &app.session.selection, true) {
            Some(e) => edge = Some(e),
            None => {
                form.plane_note = Some(tr!("ui.cam_op_plane_need_edge").to_string());
                return;
            }
        },
        PlaneChange::WcsX => edge = None,
        PlaneChange::Flip => flip = !flip,
        PlaneChange::Check => {}
    }
    let params = match (&face, form.work_plane) {
        (Some(f), _) if change != PlaneChange::Check => json!({"setup": form.setup, "face": f, "x_edge": edge, "flip": flip}),
        (_, Some((origin, x_axis, z_axis))) => {
            // A saved plane (no face to make it from again): flip X in place, keep the rest.
            let x_axis = if change == PlaneChange::Flip { x_axis.map(|c| -c) } else { x_axis };
            if change == PlaneChange::Edge || change == PlaneChange::WcsX {
                form.plane_note = Some(tr!("ui.cam_op_plane_face_first").to_string());
                return;
            }
            json!({"setup": form.setup, "plane": {"origin": origin, "x_axis": x_axis, "z_axis": z_axis}})
        }
        (_, None) => {
            let note = if change == PlaneChange::Face { tr!("ui.cam_op_plane_need_face") } else { tr!("ui.cam_op_plane_face_first") };
            form.plane_note = Some(note.to_string());
            return;
        }
    };
    match app.run("cam.work_plane", params) {
        Ok(answer) => {
            let plane = (three(&answer["origin"]), three(&answer["x_axis"]), three(&answer["z_axis"]));
            let (Some(o), Some(x), Some(z)) = plane else { return };
            form.plane_face = face;
            form.plane_x_edge = edge;
            form.plane_flip = flip;
            form.plane_info = Some(plane_info(&answer));
            form.plane_out_of_reach = answer.get("reachable").and_then(Value::as_bool) == Some(false);
            form.plane_note = None;
            form.take_plane(&app.session.doc, 1, Some((o, x, z)));
            if change != PlaneChange::Check {
                measure(app, form);
            }
        }
        Err(e) => form.plane_note = Some(e),
    }
}

enum Press {
    None,
    Orientation(usize),
    Plane(PlaneChange),
    Clear,
    /// Take the picks of this pick list row out (a whole loop at once).
    Remove(usize),
    /// Add every hole the diameter of one already picked.
    SameDiameter,
    /// Add every hole whose diameter is in the typed range.
    DiameterRange,
    PickInto(PickInto),
    Tool(String),
    /// A tool from the setup's machine's library, to bring into the job and use.
    LibraryTool(Value),
    Strategy(StrategyChoice),
    /// Show the operation types to pick another.
    ChangeType,
    AddGroup,
    RemoveGroup(usize),
    /// Every face of this colour into (or out of) the list being picked.
    Colour([u8; 3]),
}

/// The By colour row: a swatch per face colour with its face count; the colour clicked, if any.
/// The swatches are the model's own colours (data, not theme), outlined in the theme's selection
/// stroke when it is the colour last picked.
fn draw_colours(ui: &mut egui::Ui, colours: &[([u8; 3], Vec<Sel>)], current: Option<[u8; 3]>) -> Option<[u8; 3]> {
    let mut clicked = None;
    tip(ui, tr!("ui.cam_op_tip_by_colour"), |ui| {
        ui_kit::row(ui, tr!("ui.cam_op_by_colour"), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (c, faces) in colours {
                    let size = egui::vec2(ui.spacing().interact_size.y, ui.spacing().interact_size.y);
                    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                    let stroke = if current == Some(*c) { ui.visuals().selection.stroke } else { ui.visuals().widgets.inactive.bg_stroke };
                    ui.painter().rect(rect.shrink(2.0), 3.0, egui::Color32::from_rgb(c[0], c[1], c[2]), stroke, egui::StrokeKind::Outside);
                    let resp = resp.backing_on_hover_text(tr!("ui.cam_op_colour_faces", count = &faces.len().to_string()));
                    if resp.clicked() {
                        clicked = Some(*c);
                    }
                }
            })
            .response
        })
    });
    clicked
}

/// One row with its hover explanation on the label.
pub(crate) fn tip<R>(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui_kit::with_row_label_tooltip(ui, text, add)
}

/// How far a facing runs past the stock and its arc, to read: the cutter sets them. One saved with
/// its own says so, with a button back to the cutter's.
fn face_ends_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let Some(text) = form.face_ends_text(doc) else { return };
    let help = if form.face_ends.is_some() { tr!("ui.cam_op_face_ends_own") } else { tr!("ui.cam_op_tip_face_ends") };
    tip(ui, help, |ui| ui_kit::value_row(ui, tr!("ui.cam_op_face_ends"), &text));
    if form.face_ends.is_some() && action(ui, "cam_op_face_ends_cutter", tr!("ui.cam_op_face_ends_cutter"), tr!("ui.cam_op_tip_face_ends_cutter")) {
        form.face_ends = None;
    }
}

/// The names of the compensations `strategy` offers, in the list's order; Computer alone (or
/// none) where there is nothing to choose.
fn compensation_names(strategy: StrategyChoice) -> Vec<&'static str> {
    let names = [
        tr!("ui.cam_op_compensation_computer"),
        tr!("ui.cam_op_compensation_wear"),
        tr!("ui.cam_op_compensation_inverse"),
        tr!("ui.cam_op_compensation_control"),
    ];
    names.into_iter().take(strategy.compensations().len()).collect()
}

/// The form: what to cut and how deep up front, the rarely changed settings in one closed fold.
fn draw(app: &SolveApp, ui: &mut egui::Ui, program: &Value, form: &mut OperationForm) -> Press {
    let doc = &app.session.doc;
    let p = program_of(program);
    let mut press = Press::None;

    if form.choosing != Choosing::No {
        let now = (form.choosing == Choosing::Change).then_some(form.strategy);
        return layout::pick_type(ui, now, &mut form.find_type).map_or(Press::None, Press::Strategy);
    }
    if form.kept_kind.is_none() {
        if layout::header(ui, form) {
            press = Press::ChangeType;
        }
    } else {
        tip(ui, tr!("ui.cam_op_tip_name"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_name"), &mut form.name, tr!("ui.cam_op_name_hint")));
        ui_kit::status_line(ui, tr!("ui.cam_op_no_form"), ui_kit::StatusTone::Dim);
    }

    layout::section(ui, tr!("ui.cam_op_section_tool"));
    // Tool: probes for probing, anything else for cutting.
    let strategy = if form.kept_kind.is_some() { StrategyChoice::Face } else { form.strategy };
    // The ones suited to the strategy first, under their own heading; the rest below.
    let (suited, others) = tools_for(&p, strategy);
    // Then the setup's machine's library tools not in the job yet (Tess's job tool list, George
    // 2026-12-07: get the tools ready first, or pick one as you go), suited ones first.
    let library: Vec<Tool> = library_tools(program, form, strategy);
    let (lib_suited, lib_others): (Vec<&Tool>, Vec<&Tool>) = library.iter().partition(|t| strategy.suits(t));
    let lib_all: Vec<&Tool> = lib_suited.into_iter().chain(lib_others).collect();
    if suited.is_empty() && others.is_empty() && lib_all.is_empty() {
        let none = if strategy.is_probe() { tr!("ui.cam_op_no_probes") } else { tr!("ui.cam_op_no_tools") };
        ui_kit::status_line(ui, none, ui_kit::StatusTone::Warning);
    } else {
        let current = suited.iter().chain(&others).find(|t| t.id == form.tool);
        let shown = current.map(|t| tool_label(doc, t)).unwrap_or_default();
        let mut picked = None;
        let mut from_library = None;
        tip(ui, tr!("ui.cam_op_tip_tool"), |ui| {
            ui_kit::row(ui, tr!("ui.cam_op_tool"), |ui| {
                ui_kit::dropdown_menu(ui, "cam_op_tool", &shown, |ui| {
                    let groups = [
                        (tr!("ui.cam_op_tools_suited"), "cam_op_tools_suited", &suited),
                        (tr!("ui.cam_op_tools_other"), "cam_op_tools_other", &others),
                    ];
                    for (heading, id, group) in groups {
                        if group.is_empty() {
                            continue;
                        }
                        if !suited.is_empty() && (!others.is_empty() || !lib_all.is_empty()) {
                            ui_kit::text(ui, heading, ui_kit::Text::Note(id));
                        }
                        for t in group.iter() {
                            if ui_kit::list_picker(ui, &format!("cam_op_tool:{}", t.id), &tool_label(doc, t), t.id == form.tool).clicked() {
                                picked = Some(t.id.clone());
                            }
                        }
                    }
                    if !lib_all.is_empty() {
                        ui_kit::text(ui, tr!("ui.cam_op_tools_library"), ui_kit::Text::Note("cam_op_tools_library"));
                        for t in &lib_all {
                            if ui_kit::list_picker(ui, &format!("cam_op_library_tool:{}", t.id), &tool_label(doc, t), false).clicked() {
                                from_library = serde_json::to_value(t).ok();
                            }
                        }
                    }
                })
            })
        });
        let first = suited.first().or(others.first());
        if let Some(t) = from_library {
            press = Press::LibraryTool(t);
        }
        match picked {
            Some(id) if id != form.tool => press = Press::Tool(id),
            _ if current.is_none() => {
                if let Some(t) = first {
                    press = Press::Tool(t.id.clone());
                }
            }
            _ => {}
        }
    }

    if form.kept_kind.is_some() {
        draw_feeds(app, ui, form);
        return press;
    }

    // Speeds and feeds change on nearly every operation, so they are at the top, by the tool they
    // go with (George, 2026-12-23).
    if !form.strategy.is_probe() {
        draw_feeds(app, ui, form);
    }

    // Tool orientation: on the form where the machine can tilt or the op is on a face; in the
    // More fold on a 3-axis machine (lean forms plan, Vera).
    let orientation_here = orientation_on_form(doc, form);
    if orientation_here || form.strategy.geometry() != Geometry::None {
        let what = match form.strategy.geometry() {
            Geometry::Holes => tr!("ui.cam_op_section_holes"),
            _ if form.strategy.is_probe() => tr!("ui.cam_op_section_probe"),
            _ => tr!("ui.cam_op_section_cut"),
        };
        layout::section(ui, what);
    }
    let picked = draw_geometry(app, ui, &p, form);
    if !matches!(picked, Press::None) {
        press = picked;
    }
    if orientation_here && let Some(p) = orientation_rows(ui, form) {
        press = p;
    }

    let how = match form.strategy {
        StrategyChoice::Drill => tr!("ui.cam_op_section_cycle"),
        StrategyChoice::Probe | StrategyChoice::ProbeGeometry => tr!("ui.cam_op_section_touch"),
        s if s.has_passes() => tr!("ui.cam_op_section_depths"),
        _ => tr!("ui.cam_op_section_size"),
    };
    // What the boxes follow is on the heading's hover.
    let follows = if form.strategy.has_passes() { layout::follows(doc, form) } else { String::new() };
    layout::section_with_tip(ui, how, &follows);
    draw_strategy(app, ui, &p, form);
    if form.strategy.has_passes() {
        let depths = layout::beside_picture(ui, form, doc, |ui, form, hot| draw_depths(doc, &p, ui, form, hot));
        if !matches!(depths, Press::None) {
            press = depths;
        }
        draw_contour_passes(doc, ui, form);
        if form.strategy == StrategyChoice::Face {
            face_ends_row(doc, ui, form);
        }
    }

    form.follow_groups(doc);

    // Everything else: heights, entry, the rarely changed rows. Closed until opened, except that
    // it opens by itself, once, when a row in it is not at the shop default (lean forms plan).
    let off = off_shop(doc, form);
    if off.iter().any(|(r, _)| *r != Rare::Dwell) && !form.more_opened {
        let id = ui.make_persistent_id("cam_op_more");
        ui.ctx().data_mut(|d| d.insert_persisted(id, true));
        form.more_opened = true;
    }
    // Its row waits in the fold, whose closed line names a choice other than Computer.
    let compensations = compensation_names(form.strategy);
    if compensations.len() > 1 {
        form.compensation = form.compensation.min(compensations.len() - 1);
    }
    let more = ui_kit::section(ui, "cam_op_more", tr!("ui.cam_op_more"), false, |ui| {
        if !orientation_here && let Some(p) = orientation_rows(ui, form) {
            press = p;
        }
        // Under the fold (George, 2026-12-23: "Cutter comp should be under the fold").
        if compensations.len() > 1 {
            tip(ui, tr!("ui.cam_op_tip_compensation"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam_op_compensation"), "cam_op_compensation", &mut form.compensation, &compensations)
            });
        }
        rare_rows(doc, &p, ui, form, &off);
        if form.strategy.is_probe() {
            draw_probe_more(doc, ui, form);
        }
        if form.strategy.has_passes() {
            if let Some(p) = clear_rows(doc, ui, form) {
                press = p;
            }
            tip(ui, tr!("ui.cam_op_tip_ramp"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_ramp"), &mut form.ramp));
            if form.ramp {
                tip(ui, tr!("ui.cam_op_tip_ramp_angle"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_ramp_angle"), &mut form.ramp_angle));
            }
            tip(ui, tr!("ui.cam_op_tip_lead_radius"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_lead_radius"), &mut form.lead_radius));
        }
        if form.strategy == StrategyChoice::Adaptive {
            let bites = [tr!("ui.cam_op_heavy_bite_slow"), tr!("ui.cam_op_heavy_bite_even")];
            tip(ui, tr!("ui.cam_op_tip_heavy_bite"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam_op_heavy_bite"), "cam_op_heavy_bite", &mut form.heavy_bite, &bites)
            });
        }
        if form.strategy == StrategyChoice::ThreadMill {
            draw_thread_more(ui, form);
        }
        if form.strategy.is_3d() {
            let more = draw_3d_more(doc, ui, form);
            if !matches!(more, Press::None) {
                press = more;
            }
        }
        if form.strategy == StrategyChoice::Engrave {
            tip(ui, tr!("ui.cam_op_tip_engrave_clearance"), |ui| {
                ui_kit::expr_row_positive(ui, tr!("ui.cam_op_engrave_clearance"), &mut form.engrave_clearance)
            });
            tip(ui, tr!("ui.cam_op_tip_sharp_corners"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_sharp_corners"), &mut form.sharp_corners));
        }
    });
    if more.is_none() {
        let line = layout::more_line(form);
        if !line.is_empty() {
            ui_kit::status_line(ui, &line, ui_kit::StatusTone::Dim);
        }
    }
    press
}

/// The picked geometry: what a click does, the picks as rows, and the quicker ways to pick.
fn draw_geometry(app: &SolveApp, ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm) -> Press {
    let mut press = Press::None;
    let geometry = form.strategy.geometry();
    let elsewhere = form.strategy == StrategyChoice::Probe && crate::manufacture_probe_pick::rows(ui, p, form);
    // However the picks changed: clicked, taken off a row, by color, or back from the stock.
    measure_what_was_picked(app, form);
    if geometry != Geometry::None && !elsewhere {
        // A round face in two halves is one row, and counts once.
        let whole = geometry != Geometry::Edges && !form.shown.rows.is_empty();
        let count = if whole { form.shown.rows.len() } else { form.geometry.len() }.to_string();
        let what = match geometry {
            Geometry::Edges if !form.shown.rows.is_empty() => edge_counts(&form.shown.rows),
            Geometry::Edges => tr!("ui.cam_op_edges_picked", count = &count),
            Geometry::Floors => {
                let loops = form.shown.rows.iter().filter(|r| r.kind == RowKind::Loop).count();
                if loops == 0 {
                    tr!("ui.cam_op_floors_picked", count = &count).to_string()
                } else {
                    let floors = form.geometry.len().saturating_sub(loops).to_string();
                    tr!("ui.cam_op_floors_loops_picked", floors = &floors, loops = &loops.to_string()).to_string()
                }
            }
            Geometry::Surface if form.geometry.is_empty() => tr!("ui.cam_op_no_face").to_string(),
            Geometry::Surface => tr!("ui.cam_op_face_picked").to_string(),
            Geometry::Surfaces if form.geometry.is_empty() && form.strategy.is_probe() => tr!("ui.cam_op_probe_none_picked").to_string(),
            Geometry::Surfaces if form.geometry.is_empty() => tr!("ui.cam_op_all_faces").to_string(),
            Geometry::Surfaces => tr!("ui.cam_op_faces_picked", count = &count),
            _ => tr!("ui.cam_op_holes_picked", count = &count),
        };
        let help = if geometry == Geometry::Floors { tr!("ui.cam_op_tip_floors_or_edges") } else { tr!("ui.cam_op_tip_geometry") };
        tip(ui, help, |ui| ui_kit::value_row(ui, tr!("ui.cam_op_geometry"), &what));
        let how = if matches!(form.pick_into, PickInto::PlaneFace | PickInto::PlaneEdge | PickInto::Height(_)) {
            tr!("ui.cam_op_pick_geometry_back")
        } else if form.pick_into == PickInto::PassAngle {
            tr!("ui.cam_op_pick_next_angle")
        } else if form.pick_into == PickInto::Tabs {
            tr!("ui.cam_op_tabs_picking")
        } else if form.pick_into != PickInto::Geometry {
            tr!("ui.cam_op_pick_elsewhere")
        } else if geometry == Geometry::Edges {
            tr!("ui.cam_op_pick_edges_how")
        } else {
            tr!("ui.cam_op_pick_how")
        };
        ui_kit::status_line(ui, how, ui_kit::StatusTone::Dim);
        if geometry == Geometry::Edges {
            tip(ui, tr!("ui.cam_op_pick_edges_how"), |ui| pick_row(ui, form));
        }
        // Faces by colour (pick by colour, George 2026-12-07): for every face list.
        // A contour's or 2D chamfer's colour takes the loops of its walls (selection plan, step 2).
        let walls = geometry == Geometry::Edges && matches!(form.strategy, StrategyChoice::Contour | StrategyChoice::Chamfer);
        let takes_faces =
            form.pick_into != PickInto::Geometry || walls || matches!(geometry, Geometry::Floors | Geometry::Holes | Geometry::Surfaces);
        if takes_faces
            && !matches!(form.pick_into, PickInto::PlaneFace | PickInto::PlaneEdge | PickInto::Height(_) | PickInto::PassAngle | PickInto::Tabs)
        {
            let colours = colours_of(app, form);
            if !colours.is_empty() {
                if let Some(c) = draw_colours(ui, &colours, form.colour) {
                    press = Press::Colour(c);
                }
                if form.colour.is_some() {
                    tip(ui, tr!("ui.cam_op_tip_colour_only"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_colour_only"), &mut form.colour_only));
                }
            }
        }
        // One row a picked loop, hole or face, in shop words; the pointer on a row lights just it.
        let mut hover = None;
        let sided = form.strategy == StrategyChoice::Contour;
        let mut turned = None;
        for (i, row) in form.shown.rows.iter().enumerate() {
            let pick = row.refs.first().and_then(|r| form.geometry.get(*r)).filter(|_| sided && row.kind != RowKind::Missing);
            let line = match pick {
                Some(pick) => {
                    let side = form.side_of(pick);
                    let (names, tips) = side_names(form.contour_open_chain);
                    // An open chain has two: the air side and on the edge.
                    let last = names.len() - 1;
                    let was = if form.contour_open_chain { usize::from(side == 2) } else { side.min(last) };
                    let mut at = was;
                    let long = row.length.map_or_else(|| row.label.clone(), |mm| short_length(&app.session.doc, mm));
                    let said = format!("{}\n{tips}", row.label);
                    let line = crate::manufacture_rows::picked_with(
                        ui,
                        Some(i + 1),
                        false,
                        &long,
                        &said,
                        tr!("ui.cam_op_pick_remove"),
                        Some((&names, &mut at)),
                    );
                    // A press on the side it is on settles it too: a guessed one asks for a look.
                    if line.chosen {
                        turned = Some((i, if form.contour_open_chain && at == 1 { 2 } else { at }));
                    }
                    line
                }
                None => crate::manufacture_rows::picked(ui, &row.label, tr!("ui.cam_op_pick_remove")),
            };
            if line.removed {
                press = Press::Remove(i);
            }
            if line.pointed {
                hover = Some(i);
            }
        }
        if let Some((row, side)) = turned {
            form.put_side(row, side);
            form.side_set = true;
            for pick in form.shown.rows.get(row).into_iter().flat_map(|r| &r.refs).filter_map(|i| form.geometry.get(*i)) {
                form.unread_sides.remove(pick);
            }
        }
        for row in unread_loops(form) {
            ui_kit::status_line(ui, &tr!("ui.cam_op_side_unread", row = &(row + 1).to_string()), ui_kit::StatusTone::Warning);
        }
        form.hover_row = hover;
        if form.geometry.len() > 1 && action(ui, "cam_op_clear", tr!("ui.cam_op_clear"), tr!("ui.cam_op_tip_clear")) {
            press = Press::Clear;
        }
        // Holes by size (George, 2026-12-07): every hole the size of those picked, or in a range.
        if form.pick_into == PickInto::Geometry && form.strategy.geometry() == Geometry::Holes {
            if !form.diameters.is_empty()
                && tip(ui, tr!("ui.cam_op_tip_same_diameter"), |ui| whole_button(ui, "cam_op_same_diameter", tr!("ui.cam_op_same_diameter")))
            {
                press = Press::SameDiameter;
            }
            let boxes = tip(ui, tr!("ui.cam_op_tip_hole_range"), |ui| {
                ui.scope(|ui| {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_hole_from"), &mut form.hole_from);
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_hole_to"), &mut form.hole_to);
                })
                .response
                .rect
            });
            form.hole_boxes = Some(boxes);
            if tip(ui, tr!("ui.cam_op_tip_hole_range"), |ui| whole_button(ui, "cam_op_hole_range", tr!("ui.cam_op_hole_range"))) {
                press = Press::DiameterRange;
            }
        }
        for (line, tone) in tool_fit_lines(&app.session.doc, form) {
            ui_kit::status_line(ui, &line, tone);
        }
        if let Some(note) = &form.note {
            ui_kit::status_line(ui, note, ui_kit::StatusTone::Warning);
        }
    }

    press
}

/// A button in the boxes' column, wider where its words need it.
fn whole_button(ui: &mut egui::Ui, key: &str, words: &str) -> bool {
    let room = ui_kit::ContentWidth::button(ui, words) + solidcraft_theme::Tokens::get().space_8;
    ui_kit::with_control_room(ui, room, |ui| ui_kit::action_row(ui, key, words))
}

/// A choice in the boxes' column, wider where one of its choices needs it.
fn whole_choice_row(ui: &mut egui::Ui, label: &str, key: &str, at: &mut usize, names: &[&str]) {
    let room = ui_kit::ContentWidth::dropdown(ui, names) + solidcraft_theme::Tokens::get().space_24;
    ui_kit::with_control_room(ui, room, |ui| ui_kit::choice_row(ui, label, key, at, names));
}

/// The slopes a 3D finish cuts, from and to.
fn slopes_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_slopes"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_slopes"), &[tr!("ui.cam_op_unit_from"), tr!("ui.cam_op_unit_to")], |ui, i| match i {
            0 => {
                ui_kit::text_row(ui, tr!("ui.cam_op_slope_from"), &mut form.slope_from, "0 deg");
            }
            _ => {
                ui_kit::text_row(ui, tr!("ui.cam_op_slope_to"), &mut form.slope_to, "90 deg");
            }
        });
    });
}

/// How Steep and Shallow's passes run over the shallow areas.
fn shallow_passes_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let names = [tr!("ui.cam_op_shallow_straight"), tr!("ui.cam_op_shallow_follow")];
    let mut at = usize::from(form.shallow_passes == ShallowPasses::FollowEdge);
    tip(ui, tr!("ui.cam_op_tip_shallow_passes"), |ui| {
        whole_choice_row(ui, tr!("ui.cam_op_shallow_passes"), "cam_op_shallow_passes", &mut at, &names)
    });
    form.shallow_passes = if at == 1 { ShallowPasses::FollowEdge } else { ShallowPasses::Straight };
}

/// The pick rows of a contour's loops whose side is a guess, for their walls don't tell it.
fn unread_loops(form: &OperationForm) -> Vec<usize> {
    if form.strategy != StrategyChoice::Contour || form.contour_open_chain {
        return Vec::new();
    }
    let unread = |r: &PickRow| r.refs.iter().filter_map(|i| form.geometry.get(*i)).any(|pick| form.unread_sides.contains(pick));
    form.shown.rows.iter().enumerate().filter(|(_, r)| unread(r)).map(|(i, _)| i).collect()
}

/// The sides a contour's loop can be on, as its line offers them, and what they mean. An open chain
/// is cut on its air side or on the edge; the metal side would put the tool in the part, so it
/// isn't offered.
fn side_names(open: bool) -> (Vec<&'static str>, &'static str) {
    if open {
        (vec![tr!("ui.cam_op_pick_air"), tr!("ui.cam_op_pick_on")], tr!("ui.cam_op_tip_side_open"))
    } else {
        (vec![tr!("ui.cam_op_pick_out"), tr!("ui.cam_op_pick_in"), tr!("ui.cam_op_pick_on")], tr!("ui.cam_op_tip_side"))
    }
}

/// A loop's length as its line says it: to a thousandth of an inch, or a hundredth of a millimetre.
fn short_length(doc: &Document, mm: f64) -> String {
    let step = if length_input::unit(doc) == "in" { 0.0254 } else { 0.01 };
    length_input::shown(doc, (mm / step).round() * step)
}

/// The rows only this type of operation has.
fn draw_strategy(app: &SolveApp, ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm) {
    match form.strategy {
        StrategyChoice::Chamfer => {
            tip(ui, tr!("ui.cam_op_tip_chamfer_width"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_chamfer_width"), &mut form.chamfer_width));
            if let Some(off) = chamfer_angle_off(&app.session.doc, form) {
                ui_kit::status_line(ui, &off, ui_kit::StatusTone::Warning);
            }
        }
        StrategyChoice::Drill => {
            let cycles = [
                tr!("ui.cam_op_cycle_drill"),
                tr!("ui.cam_op_cycle_peck"),
                tr!("ui.cam_op_cycle_chip_break"),
                tr!("ui.cam_op_cycle_tap"),
                tr!("ui.cam_op_cycle_bore"),
            ];
            let shown: Vec<usize> = (0..cycles.len()).filter(|i| !(form.hole_chamfer && CYCLES.get(*i) == Some(&"tap"))).collect();
            let labels: Vec<&str> = shown.iter().filter_map(|i| cycles.get(*i).map(|c| c.as_ref())).collect();
            let mut at = shown.iter().position(|i| *i == form.cycle).unwrap_or(0);
            tip(ui, tr!("ui.cam_op_tip_cycle"), |ui| layout::picture_choice(ui, tr!("ui.cam_op_cycle"), &labels, &[], &mut at));
            form.cycle = shown.get(at).copied().unwrap_or(0);
            layout::beside_picture(ui, form, &app.session.doc, |ui, form, hot| draw_drill_depths(&app.session.doc, ui, form, hot));
        }
        StrategyChoice::Engrave => draw_engrave(app, ui, form),
        StrategyChoice::ThreadMill => draw_thread(app, ui, form),
        StrategyChoice::Bore => {
            let on = [tr!("ui.cam_op_bore_holes"), tr!("ui.cam_op_bore_bosses")];
            let mut side = usize::from(!form.internal);
            tip(ui, tr!("ui.cam_op_tip_bore_on"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_bore_on"), "cam_op_bore_on", &mut side, &on));
            form.internal = side == 0;
            let directions = [tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional")];
            tip(ui, tr!("ui.cam_op_tip_bore_direction"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam_op_direction"), "cam_op_bore_direction", &mut form.bore_direction, &directions)
            });
        }
        StrategyChoice::Trace => {
            tip(ui, tr!("ui.cam_op_tip_axial_offset"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_axial_offset"), &mut form.axial_offset));
            tip(ui, tr!("ui.cam_op_tip_trace_chamfer"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_trace_chamfer"), &mut form.trace_chamfer));
            if form.trace_chamfer {
                tip(ui, tr!("ui.cam_op_tip_chamfer_width"), |ui| {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_chamfer_width"), &mut form.chamfer_width)
                });
            }
        }
        StrategyChoice::Probe | StrategyChoice::ProbeGeometry => draw_probe(app, ui, p, form),
        StrategyChoice::Parallel => {
            let picking = form.pick_into == PickInto::PassAngle;
            let mark = ui_kit::RowMark { icon: "select", tip: tr!("ui.cam_op_height_pick"), button: true };
            let (_, pressed) = tip(ui, tr!("ui.cam_op_tip_parallel_angle"), |ui| {
                ui_kit::marked_signed_row(ui, tr!("ui.cam_op_parallel_angle"), &mut form.parallel_angle, "", (!picking).then_some(mark))
            });
            if pressed {
                form.pick_into = PickInto::PassAngle;
            }
            if picking {
                ui_kit::status_line(ui, tr!("ui.cam_op_angle_picking"), ui_kit::StatusTone::Dim);
                if action(ui, "cam_op_pick_angle_cancel", tr!("ui.cam_op_height_pick_cancel"), tr!("ui.cam_op_tip_pick_cancel")) {
                    form.pick_into = PickInto::Geometry;
                }
            }
            slopes_row(ui, form);
        }
        StrategyChoice::SteepShallow => {
            tip(ui, tr!("ui.cam_op_tip_slope"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_slope"), &mut form.slope, tr!("ui.cam_op_slope_hint")));
            slopes_row(ui, form);
            shallow_passes_row(ui, form);
            tip(ui, tr!("ui.cam_op_tip_spiral"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_spiral"), &mut form.spiral));
        }
        _ => {}
    }
}

/// `mm` as a length to read: to .0001 in or .001 mm.
pub(crate) fn limit_text(doc: &Document, mm: f64) -> String {
    let step = if length_input::unit(doc) == "in" { 25.4e-4 } else { 1e-3 };
    length_input::shown(doc, (mm / step).round() * step)
}

/// A drill's depths, beside the picture.
fn draw_drill_depths(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>) {
    if matches!(CYCLES.get(form.cycle).copied(), Some("peck" | "chip_break")) {
        layout::watch(ui, hot, CutDim::Peck, |ui| {
            tip(ui, tr!("ui.cam_op_tip_peck"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_peck"), &mut form.peck))
        });
    }
    layout::watch(ui, hot, CutDim::FeedHeight, |ui| {
        tip(ui, tr!("ui.cam_op_tip_drill_feed_height"), |ui| {
            ui_kit::expr_row_positive(ui, tr!("ui.cam_op_drill_feed_height"), &mut form.drill_feed_height)
        })
    });
    // A hole chamfer's depth is the chamfer's own.
    if !form.hole_chamfer {
        let mut to = [tr!("ui.cam_op_drill_to_hole").to_string(), tr!("ui.cam_op_drill_to_stock").to_string()];
        if let (Some((least, most)), Some(to)) = (form.drill_deep.read, to.get_mut(form.drill_depth)) {
            let (least, depth) = (limit_text(doc, least), limit_text(doc, most));
            *to = if least == depth {
                tr!("ui.cam_op_drill_to_deep", to = to, depth = &depth)
            } else {
                tr!("ui.cam_op_drill_to_deepest", to = to, depth = &depth)
            }
            .to_string();
        }
        let to = to.each_ref().map(String::as_str);
        let mut depth = form.drill_depth;
        tip(ui, tr!("ui.cam_op_tip_drill_to"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_drill_to"), "cam_op_drill_to", &mut depth, &to));
        form.pick_drill_depth(depth);
        if CYCLES.get(form.cycle) != Some(&"tap") {
            tip(ui, tr!("ui.cam_op_tip_tip_through"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_tip_through"), &mut form.tip_through));
        }
        layout::watch(ui, hot, CutDim::Through, |ui| {
            tip(ui, tr!("ui.cam_op_tip_break_through"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_break_through"), &mut form.break_through))
        });
    }
    // Chamfer each hole's top edge (George, 2026-12-07): a pointed tool plunged to the
    // depth that makes the chamfer the size asked; a tap can't, so it is not offered.
    tip(ui, tr!("ui.cam_op_tip_hole_chamfer"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_hole_chamfer"), &mut form.hole_chamfer));
    if form.hole_chamfer {
        let by = [tr!("ui.cam_op_hole_chamfer_by_width"), tr!("ui.cam_op_hole_chamfer_by_diameter")];
        tip(ui, tr!("ui.cam_op_tip_hole_chamfer_by"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam_op_hole_chamfer_by"), "cam_op_hole_chamfer_by", &mut form.hole_chamfer_by, &by)
        });
        let label = if form.hole_chamfer_by == 1 { tr!("ui.cam_op_hole_chamfer_diameter") } else { tr!("ui.cam_op_hole_chamfer_width") };
        tip(ui, tr!("ui.cam_op_tip_hole_chamfer_size"), |ui| ui_kit::expr_row_positive(ui, label, &mut form.hole_chamfer_size));
        if CYCLES.get(form.cycle) == Some(&"tap") {
            form.cycle = 0;
        }
    }
}

/// Heights, passes and stock to leave, beside the picture.
fn draw_depths(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>) -> Press {
    let mut press = Press::None;
    for which in [HeightPick::Top, HeightPick::Bottom] {
        let (dim, label, help) = match which {
            HeightPick::Top => (CutDim::Top, tr!("ui.cam_op_top"), tr!("ui.cam_op_tip_top")),
            _ if form.strategy == StrategyChoice::Bore => (CutDim::Bottom, tr!("ui.cam_op_bottom"), tr!("ui.cam_op_tip_bore_bottom")),
            _ => (CutDim::Bottom, tr!("ui.cam_op_bottom"), tr!("ui.cam_op_tip_bottom")),
        };
        if let Some(p) = layout::watch(ui, hot, dim, |ui| height_row(doc, ui, form, which, label, help)) {
            press = p;
        }
        crate::manufacture_height_from::lost_line(ui, form, which.height());
    }
    match form.strategy {
        StrategyChoice::Parallel | StrategyChoice::Bore => {}
        // Blank or 0 cuts the contour in one pass at full depth (George, 2026-12-07).
        StrategyChoice::Contour => {
            let one_pass = one_pass_hint(doc, form);
            stepdown_row(doc, ui, form, hot, tr!("ui.cam_op_tip_stepdown_contour"), &one_pass);
        }
        StrategyChoice::SteepShallow => with_cusp(doc, p, ui, form, hot, Cusp::Walls),
        _ => {
            stepdown_row(doc, ui, form, hot, tr!("ui.cam_op_tip_stepdown"), "");
            if let Some(flutes) = form.held_under_flutes(doc) {
                let said = tr!("ui.cam_op_stepdown_over_foot", flutes = &length_input::shown(doc, flutes));
                ui_kit::status_line(ui, &said, ui_kit::StatusTone::Dim);
            } else if form.strategy == StrategyChoice::Adaptive3d {
                // A typed stepdown brings the line up or takes it away.
                note_room(ui);
            }
        }
    }
    match form.strategy {
        StrategyChoice::Slot => {}
        // A contour's go with its passes, under the picture.
        StrategyChoice::Contour => {}
        StrategyChoice::Adaptive | StrategyChoice::Adaptive3d => {
            stepover_row(doc, ui, form, hot, tr!("ui.cam_op_optimal_load"), tr!("ui.cam_op_tip_optimal_load"));
            // Step up stays in sight, beside the stepdown it refines (George, 2026-12-10:
            // "step up should be above the fold").
            if form.strategy == StrategyChoice::Adaptive3d {
                tip(ui, tr!("ui.cam_op_tip_step_up"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_step_up"), &mut form.step_up));
                if form.step_up {
                    tip(ui, tr!("ui.cam_op_tip_step_up"), |ui| {
                        ui_kit::expr_row_positive(ui, tr!("ui.cam_op_fine_stepdown"), &mut form.fine_stepdown)
                    });
                }
                tip(ui, tr!("ui.cam_op_tip_flats"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_flats"), &mut form.flats));
            }
        }
        StrategyChoice::Parallel | StrategyChoice::SteepShallow => with_cusp(doc, p, ui, form, hot, Cusp::Floors),
        _ => {
            stepover_row(doc, ui, form, hot, tr!("ui.cam_op_stepover"), tr!("ui.cam_op_tip_stepover"));
            if form.strategy == StrategyChoice::Bore && form.internal && form.bore_count.read.is_none_or(|c| c.applies) {
                bore_passes_row(ui, form);
            }
        }
    }
    tip(ui, tr!("ui.cam_op_tip_radial_stock"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_leave"), &[tr!("ui.cam_op_unit_wall"), tr!("ui.cam_op_unit_floor")], |ui, i| {
            let dim = if i == 0 { CutDim::WallStock } else { CutDim::FloorStock };
            layout::watch(ui, hot, dim, |ui| {
                if i == 0 {
                    tip(ui, tr!("ui.cam_op_tip_radial_stock"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_radial_stock"), &mut form.radial_stock))
                } else {
                    tip(ui, tr!("ui.cam_op_tip_axial_stock"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_axial_stock"), &mut form.axial_stock))
                }
            });
        })
    });
    press
}

/// The stepdown of a wall or the stepover of a floor, with the ridge it leaves beside it where the
/// tool has a round end.
fn with_cusp(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, which: Cusp) {
    let walls = matches!(which, Cusp::Walls);
    let (label, help) =
        if walls { (tr!("ui.cam_op_stepdown"), tr!("ui.cam_op_tip_stepdown")) } else { (tr!("ui.cam_op_stepover"), tr!("ui.cam_op_tip_stepover")) };
    let rho = round_end(doc, p, form);
    let spacing = |ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>| {
        if walls && stepdown_row(doc, ui, form, hot, help, "") {
            form.wall_cusp_typed = false;
        }
        if !walls && stepover_row(doc, ui, form, hot, label, help) {
            form.cusp_typed = false;
        }
    };
    if rho.is_none() {
        // A flat end leaves no ridge to ask for.
        if walls {
            form.wall_cusp_typed = false;
        } else {
            form.cusp_typed = false;
        }
        spacing(ui, form, hot);
        return;
    }
    tip(ui, help, |ui| {
        ui_kit::boxes_row(ui, label, &["", tr!("ui.cam_op_unit_cusp")], |ui, i| match (i, walls) {
            (0, _) => spacing(ui, form, hot),
            (_, true) => cusp_row(doc, ui, rho, &mut form.stepdown, &mut form.wall_cusp, &mut form.wall_cusp_typed, which),
            (_, false) => cusp_row(doc, ui, rho, &mut form.stepover, &mut form.cusp, &mut form.cusp_typed, which),
        })
    });
}

/// The stepdown row; whether it was typed in or moved.
fn stepdown_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, help: &str, hint: &str) -> bool {
    let before = form.stepdown.clone();
    layout::watch(ui, hot, CutDim::Stepdown, |ui| tip(ui, help, |ui| shop_row(doc, ui, form, ShopField::Stepdown, tr!("ui.cam_op_stepdown"), hint)));
    form.stepdown != before
}

/// The stepover (or optimal load) row; whether it was typed in or moved.
fn stepover_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, label: &str, help: &str) -> bool {
    let before = form.shop_text(ShopField::Stepover).clone();
    layout::watch(ui, hot, CutDim::Stepover, |ui| tip(ui, help, |ui| shop_row(doc, ui, form, ShopField::Stepover, label, "")));
    *form.shop_text(ShopField::Stepover) != before
}

/// A height, with a button to pick it on the model. While picking, what to click and a way back.
fn height_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, which: HeightPick, label: &str, help: &str) -> Option<Press> {
    let picking = form.pick_into == PickInto::Height(which);
    let mark = ui_kit::RowMark { icon: "select", tip: tr!("ui.cam_op_height_pick"), button: true };
    let pressed = crate::manufacture_height_from::row(doc, ui, form, which.height(), (label, help), (!picking).then_some(mark));
    if picking {
        let says = if form.height_click.reading() { tr!("ui.cam_op_probe_reading_fixture") } else { tr!("ui.cam_op_height_picking") };
        ui_kit::status_line(ui, says, ui_kit::StatusTone::Dim);
        let id = match which {
            HeightPick::Top => "cam_op_pick_top_cancel",
            HeightPick::Bottom => "cam_op_pick_bottom_cancel",
            HeightPick::Clearance => "cam_op_pick_clearance_cancel",
            HeightPick::Retract => "cam_op_pick_retract_cancel",
        };
        return action(ui, id, tr!("ui.cam_op_height_pick_cancel"), tr!("ui.cam_op_tip_pick_cancel")).then_some(Press::PickInto(PickInto::Geometry));
    }
    pressed.then_some(Press::PickInto(PickInto::Height(which)))
}

/// A contour's roughing and finishing passes (the shop's own habits survey), two
/// boxes to a line with their unit in the box.
fn draw_contour_passes(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Contour {
        return;
    }
    let (rough, finish) = (tr!("ui.cam_op_unit_rough"), tr!("ui.cam_op_unit_finish"));
    tip(ui, tr!("ui.cam_op_tip_rough_passes"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_section_passes"), &[rough, finish], |ui, i| {
            if i == 0 {
                tip(ui, tr!("ui.cam_op_tip_rough_passes"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_rough_passes"), &mut form.rough_passes, ""));
            } else {
                tip(ui, tr!("ui.cam_op_tip_finish_passes"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_finish_passes"), &mut form.finish_passes, ""));
            }
        })
    });
    let stepover = |ui: &mut egui::Ui, form: &mut OperationForm| {
        tip(ui, tr!("ui.cam_op_tip_stepover"), |ui| shop_row(doc, ui, form, ShopField::Stepover, tr!("ui.cam_op_stepover"), ""));
    };
    if form.finish_passes.trim().parse::<u32>().is_ok_and(|n| n > 0) {
        tip(ui, tr!("ui.cam_op_tip_stepover"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_stepover"), &[rough, finish], |ui, i| {
                if i == 0 {
                    stepover(ui, form);
                } else {
                    tip(ui, tr!("ui.cam_op_tip_finish_stepover"), |ui| {
                        ui_kit::expr_row_positive(ui, tr!("ui.cam_op_finish_stepover"), &mut form.finish_stepover)
                    });
                }
            })
        });
        if let (true, Some((count, _)), Some(flutes)) = (form.stepdown_left_alone(), form.contour_passes(doc), flutes_of(doc, &form.tool)) {
            let said = tr!("ui.cam_op_flute_passes", count = &count.to_string(), flutes = &length_input::shown(doc, flutes));
            ui_kit::status_line(ui, &said, ui_kit::StatusTone::Dim);
        }
    } else {
        stepover(ui, form);
    }
    crate::manufacture_contour_tabs::draw(ui, form);
}

/// Whether the tool orientation rows sit on the form: when the setup's machine has a rotary axis,
/// when no machine is named (nothing is assumed), or when the operation is already on a face.
/// On a 3-axis machine they sit in the More fold.
pub(crate) fn orientation_on_form(doc: &Document, form: &OperationForm) -> bool {
    use solidcraft_engine::doc::manufacture::model::AxisKind;
    if form.orientation != 0 || form.work_plane.is_some() {
        return true;
    }
    let m = &doc.manufacture;
    let Some(machine) = m.setup(&form.setup).and_then(|s| s.machine.as_deref()).and_then(|id| m.machines.iter().find(|x| x.id == id)) else {
        return true;
    };
    machine.head_axes.iter().chain(&machine.table_axes).any(|a| a.kind == AxisKind::Rotary)
}

/// The tool orientation rows: WCS or a picked face, and the face's X direction.
fn orientation_rows(ui: &mut egui::Ui, form: &mut OperationForm) -> Option<Press> {
    let mut press = None;
    let orientations = [tr!("ui.cam_op_orientation_wcs"), tr!("ui.cam_op_orientation_face")];
    let mut orientation = form.orientation.min(1);
    tip(ui, tr!("ui.cam_op_tip_orientation"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam_op_orientation"), "cam_op_orientation", &mut orientation, &orientations)
    });
    if orientation != form.orientation {
        press = Some(Press::Orientation(orientation));
    }
    if form.orientation == 1 {
        let face = match (&form.plane_face, &form.work_plane) {
            (Some(f), _) => parse_geometry_ref(f).1.to_string(),
            (None, Some(_)) => tr!("ui.cam_op_plane_saved").to_string(),
            (None, None) => tr!("ui.cam_op_plane_no_face").to_string(),
        };
        tip(ui, tr!("ui.cam_op_tip_plane_face"), |ui| ui_kit::value_row(ui, tr!("ui.cam_op_plane_face"), &face));
        if form.pick_into == PickInto::PlaneFace {
            ui_kit::status_line(ui, tr!("ui.cam_op_plane_picking_face"), ui_kit::StatusTone::Dim);
        } else if action(ui, "cam_op_plane_use_face", tr!("ui.cam_op_plane_use_face"), tr!("ui.cam_op_tip_plane_use_face")) {
            press = Some(Press::PickInto(PickInto::PlaneFace));
        }
        let x = if form.plane_x_edge.is_some() { tr!("ui.cam_op_plane_x_edge") } else { tr!("ui.cam_op_plane_x_wcs") };
        tip(ui, tr!("ui.cam_op_tip_plane_x"), |ui| ui_kit::value_row(ui, tr!("ui.cam_op_plane_x"), x));
        if form.pick_into == PickInto::PlaneEdge {
            ui_kit::status_line(ui, tr!("ui.cam_op_plane_picking_edge"), ui_kit::StatusTone::Dim);
        } else if action(ui, "cam_op_plane_use_edge", tr!("ui.cam_op_plane_use_edge"), tr!("ui.cam_op_tip_plane_edge")) {
            press = Some(Press::PickInto(PickInto::PlaneEdge));
        }
        if form.plane_x_edge.is_some() && action(ui, "cam_op_plane_wcs_x", tr!("ui.cam_op_plane_wcs_x"), tr!("ui.cam_op_tip_plane_wcs_x")) {
            press = Some(Press::Plane(PlaneChange::WcsX));
        }
        if form.work_plane.is_some() && action(ui, "cam_op_plane_flip", tr!("ui.cam_op_plane_flip"), tr!("ui.cam_op_tip_plane_flip")) {
            press = Some(Press::Plane(PlaneChange::Flip));
        }
        if let Some(info) = &form.plane_info {
            let tone = if form.plane_out_of_reach { ui_kit::StatusTone::Error } else { ui_kit::StatusTone::Dim };
            ui_kit::status_line(ui, info, tone);
        }
        if let Some(note) = &form.plane_note {
            ui_kit::status_line(ui, note, ui_kit::StatusTone::Warning);
        }
    }

    press
}

/// A blank bore pitch is a tenth of the tool's diameter (the contract's meaning, Verify Vera):
/// the box shows that pitch, not just the rule (George, 2026-12-17: nothing looks blank).
fn bore_pitch_hint(doc: &Document, p: &Manufacture, form: &OperationForm) -> String {
    match p.tool(&form.tool).filter(|t| t.diameter > 0.0) {
        Some(t) => tr!("ui.cam_op_bore_pitch_auto_is", value = &length_input::shown(doc, t.diameter * 0.1)).to_string(),
        None => tr!("ui.cam_op_bore_pitch_auto").to_string(),
    }
}

/// A blank contour stepdown cuts in one pass at full depth: the box shows that depth.
fn one_pass_hint(doc: &Document, form: &OperationForm) -> String {
    let at = |text: &str| length_input::eval(doc, text, ValueKind::Length).ok();
    match (at(&form.top), at(&form.bottom)) {
        (Some(top), Some(bottom)) if top > bottom => tr!("ui.cam_op_one_pass_is", value = &length_input::shown(doc, top - bottom)).to_string(),
        _ => tr!("ui.cam_op_one_pass").to_string(),
    }
}

/// A row the lean forms plan moved into the More fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rare {
    TipOffset,
    Dwell,
    RigidTap,
    BoreFinish,
    SpringPass,
}

/// The rows in the More fold whose value differs from the shop default, each with the shop's
/// value as shown. Compared in the shown unit at the shown precision, so a value that only went
/// through mm and back never counts. With no shop defaults read, nothing is off.
pub(crate) fn off_shop(doc: &Document, form: &OperationForm) -> Vec<(Rare, String)> {
    let Some(d) = &form.shop else { return Vec::new() };
    let mut off = Vec::new();
    let length = |text: &str, shop: f64| {
        let ours = length_input::eval(doc, text, ValueKind::Length).ok().map(|mm| length_input::shown(doc, mm));
        let shop = length_input::shown(doc, shop);
        (ours.as_deref() != Some(shop.as_str())).then_some(shop)
    };
    let yes_no = |on: bool| if on { tr!("ui.cam_op_shop_on").to_string() } else { tr!("ui.cam_op_shop_off").to_string() };
    match form.strategy {
        StrategyChoice::Chamfer => {
            if let Some(shop) = length(&form.tip_offset, d.chamfer_tip_offset) {
                off.push((Rare::TipOffset, shop));
            }
        }
        StrategyChoice::Drill => match CYCLES.get(form.cycle).copied() {
            Some("peck" | "chip_break") => {}
            Some("tap") => {
                if form.rigid != d.rigid_tap {
                    off.push((Rare::RigidTap, yes_no(d.rigid_tap)));
                }
            }
            _ => {
                let ours = form.dwell.trim().parse::<f64>().ok().map(trim_number);
                let shop = trim_number(d.drill_dwell);
                if ours.as_deref() != Some(shop.as_str()) {
                    off.push((Rare::Dwell, shop));
                }
            }
        },
        StrategyChoice::Bore => {
            if form.bore_finish.trim().parse::<u32>().ok() != Some(d.bore_finish_turns) {
                off.push((Rare::BoreFinish, d.bore_finish_turns.to_string()));
            }
            if form.spring_pass != d.spring_pass {
                off.push((Rare::SpringPass, yes_no(d.spring_pass)));
            }
        }
        _ => {}
    }
    off
}

/// The "not the shop default" note under `rare`'s row, when it is off. The row keeps its room
/// when it is not, so typing a value never moves the rows under it.
fn shop_note(ui: &mut egui::Ui, off: &[(Rare, String)], rare: Rare) {
    match off.iter().find(|(r, _)| *r == rare) {
        Some((_, shop)) => {
            ui_kit::status_line(ui, &tr!("ui.cam_op_not_shop_default", value = shop), ui_kit::StatusTone::Warning);
        }
        None => note_room(ui),
    }
}

/// The room of a one-line note there is nothing to say in now.
fn note_room(ui: &mut egui::Ui) {
    let font = egui::FontId::proportional(solidcraft_theme::Tokens::get().font_label);
    let tall = ui.fonts_mut(|fonts| fonts.row_height(&font));
    ui.allocate_exact_size(egui::vec2(0.0, tall), egui::Sense::hover());
}

/// The rarely changed rows of the strategy, in the More fold, each with a "not the shop default"
/// note when it differs.
fn rare_rows(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, off: &[(Rare, String)]) {
    match form.strategy {
        StrategyChoice::Chamfer => {
            tip(ui, tr!("ui.cam_op_tip_tip_offset"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tip_offset"), &mut form.tip_offset));
            shop_note(ui, off, Rare::TipOffset);
        }
        StrategyChoice::Drill => match CYCLES.get(form.cycle).copied() {
            Some("peck" | "chip_break") => {}
            Some("tap") => {
                tip(ui, tr!("ui.cam_op_tip_rigid"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_rigid"), &mut form.rigid));
                shop_note(ui, off, Rare::RigidTap);
            }
            // The dwell is with the speeds.
            _ => {}
        },
        StrategyChoice::Bore => {
            let pitch_hint = bore_pitch_hint(doc, p, form);
            tip(ui, tr!("ui.cam_op_tip_bore_pitch"), |ui| {
                ui_kit::hint_row_positive(ui, tr!("ui.cam_op_bore_pitch"), &mut form.bore_pitch, &pitch_hint)
            });
            tip(ui, tr!("ui.cam_op_tip_bore_finish"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_bore_finish"), &mut form.bore_finish, ""));
            shop_note(ui, off, Rare::BoreFinish);
            tip(ui, tr!("ui.cam_op_tip_spring_pass"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_spring_pass"), &mut form.spring_pass));
            shop_note(ui, off, Rare::SpringPass);
        }
        _ => {}
    }
}

/// Speed, feeds and coolant: filled from the tool, so they sit in the fold.
/// Which spacing a cusp row goes with.
#[derive(Clone, Copy)]
pub(crate) enum Cusp {
    /// The stepover, measured flat: the ridge left on flat and shallow faces.
    Floors,
    /// The steep part's stepdown: the ridge left on a wall.
    Walls,
}

/// The picked tool's round end grown by the radial stock to leave (mm), or `None` when it has
/// none (a flat end, a square corner) or no tool is picked.
fn round_end(doc: &Document, p: &Manufacture, form: &OperationForm) -> Option<f64> {
    let stock = length_input::eval(doc, &form.radial_stock, ValueKind::Length).unwrap_or(0.0);
    p.tool(&form.tool).and_then(|t| solidcraft_cam_library::cusp::round_end(t, stock))
}

/// A button on a row of its own, which says on hover what it does (George, 2026-12-05).
pub(crate) fn action(ui: &mut egui::Ui, key: &str, label: &str, help: &str) -> bool {
    tip(ui, help, |ui| ui_kit::action_row(ui, key, label))
}

/// The cusp height row under a 3D finishing spacing, linked both ways: typing the height sets
/// the spacing that leaves it, typing the spacing shows the height it leaves; the one typed last
/// (`typed`: the height) stays as typed and leads. A box row answers only Enter, so a change is
/// told by the text: until 2026-12-23 each key typed in the height was put back (George). A tool
/// with no round end leaves no cusp: the row says so and takes no typing.
pub(crate) fn cusp_row(doc: &Document, ui: &mut egui::Ui, rho: Option<f64>, spacing: &mut String, cusp: &mut String, typed: &mut bool, which: Cusp) {
    let (label, help) = match which {
        Cusp::Floors => (tr!("ui.cam_op_cusp"), tr!("ui.cam_op_tip_cusp")),
        Cusp::Walls => (tr!("ui.cam_op_cusp_walls"), tr!("ui.cam_op_tip_cusp_walls")),
    };
    let Some(rho) = rho else {
        *typed = false;
        tip(ui, help, |ui| ui_kit::value_row(ui, label, tr!("ui.cam_op_cusp_none")));
        return;
    };
    let read = |text: &str| length_input::eval(doc, text, ValueKind::Length).ok();
    let lead = |cusp: &str, spacing: &mut String| {
        if let Some(s) = read(cusp).and_then(|h| solidcraft_cam_library::cusp::spacing(rho, h)) {
            *spacing = length_input::shown(doc, s);
        }
    };
    let left_by = |spacing: &str| {
        let height = read(spacing).and_then(|s| solidcraft_cam_library::cusp::height(rho, s));
        height.map(|h| length_input::shown(doc, h)).unwrap_or_default()
    };
    if *typed {
        lead(cusp, spacing);
    } else {
        *cusp = left_by(spacing);
    }
    let before = cusp.clone();
    let typing = crate::manufacture_page::typed_in(ui, |ui| tip(ui, help, |ui| ui_kit::expr_row_positive(ui, label, cusp)));
    if *cusp != before {
        *typed = true;
        lead(cusp, spacing);
    } else if *typed && !typing && cusp.trim().is_empty() {
        // Emptied and left: it shows what the spacing leaves again.
        *typed = false;
        *cusp = left_by(spacing);
    }
}

/// A box the shop's table can fill, with its mark or its way back to the shop's value. Returns
/// whether Enter was accepted in it.
fn shop_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, field: ShopField, label: &str, hint: &str) -> bool {
    let shop = form.shop_value(doc, field);
    let holds = shop.as_ref().is_some_and(|(_, shown)| form.holds_shop(doc, field, shown));
    let shop = shop.as_ref().map(|(value, shown)| (value, shown.as_str(), holds));
    let (accepted, back) = crate::manufacture_shop_feeds::row(doc, ui, label, form.shop_text_mut(field), hint, shop);
    if back {
        form.use_shop(doc, field);
    }
    accepted
}

fn draw_feeds(app: &SolveApp, ui: &mut egui::Ui, form: &mut OperationForm) {
    let doc = &app.session.doc;
    let unit = length_input::unit(doc).to_string();
    if form.shop_feeds.reading() {
        ui_kit::status_line(ui, tr!("ui.cam_shop_feeds_reading"), ui_kit::StatusTone::Dim);
    }
    if form.shop_feeds.unreachable() {
        ui_kit::status_line(ui, tr!("ui.cam_shop_feeds_unreachable"), ui_kit::StatusTone::Warning);
    }
    form.follow_speed(doc);
    layout::link_speeds(doc, form);
    let inch = unit == "in";
    let rpm = |ui: &mut egui::Ui, form: &mut OperationForm| {
        tip(ui, tr!("ui.cam_op_tip_spindle"), |ui| shop_row(doc, ui, form, ShopField::Rpm, tr!("ui.cam_op_spindle"), ""));
    };
    // With no size of tool there is no surface speed to show or type.
    let surface = if inch { tr!("ui.cam_op_unit_sfm") } else { tr!("ui.cam_op_unit_m_min") };
    if layout::tool_size(doc, form).is_some() {
        tip(ui, tr!("ui.cam_op_tip_spindle"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_row_speed"), &[tr!("ui.cam_op_unit_rpm"), surface], |ui, i| {
                if i == 0 { rpm(ui, form) } else { layout::surface_row(doc, ui, form) }
            })
        });
    } else {
        form.links.unread[0] = None;
        tip(ui, tr!("ui.cam_op_tip_spindle"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_row_speed"), &[tr!("ui.cam_op_unit_rpm")], |ui, _| rpm(ui, form))
        });
    }
    form.follow_speed(doc);
    layout::link_speeds(doc, form);
    let minute = if inch { tr!("ui.cam_op_unit_ipm") } else { tr!("ui.cam_op_unit_mm_min") };
    let help = if form.feed_field() == ShopField::PlungeFeed { tr!("ui.cam_op_tip_drill_feed") } else { tr!("ui.cam_op_tip_cutting_feed") };
    let feed = |ui: &mut egui::Ui, form: &mut OperationForm| {
        tip(ui, help, |ui| shop_row(doc, ui, form, form.feed_field(), &tr!("ui.cam_op_cutting_feed_unit", unit = &unit), ""));
    };
    if let Some(chip) = layout::chip_unit(doc, form) {
        tip(ui, help, |ui| {
            ui_kit::boxes_row(
                ui,
                tr!("ui.cam_op_row_feed"),
                &[minute, chip],
                |ui, i| {
                    if i == 0 { feed(ui, form) } else { layout::chip_row(doc, ui, form) }
                },
            )
        });
    } else {
        form.links.unread[1] = None;
        tip(ui, help, |ui| ui_kit::boxes_row(ui, tr!("ui.cam_op_row_feed"), &[minute], |ui, _| feed(ui, form)));
    }
    layout::link_speeds(doc, form);
    if form.strategy == StrategyChoice::Adaptive {
        // Always a number: a typed one stays, else it follows the cutting feed (Verify Vera).
        form.follow_cutting_feed(doc);
        let help = match form.free_feed_typed {
            true => tr!("ui.cam_op_tip_free_feed_typed"),
            false => tr!("ui.cam_op_tip_free_feed"),
        };
        // Typed from the first key on, or the next frame puts the worked out feed back over it.
        // Emptied, it stays empty while the cursor is in it, then gives the worked out one.
        let before = form.free_feed.clone();
        let label = tr!("ui.cam_op_free_feed_unit", unit = &unit);
        let typing = crate::manufacture_page::typed_in(ui, |ui| tip(ui, help, |ui| ui_kit::expr_row(ui, &label, &mut form.free_feed)));
        form.free_feed_typed |= form.free_feed != before;
        if form.free_feed.trim().is_empty() && !typing {
            form.free_feed_typed = false;
        }
    }
    if let Some(why) = form.tap_feed_note(doc) {
        ui_kit::status_line(ui, &why, ui_kit::StatusTone::Warning);
    }
    if form.feed_field() == ShopField::CuttingFeed {
        tip(ui, tr!("ui.cam_op_tip_plunge_feed"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_row_plunge"), &[minute], |ui, _| {
                tip(ui, tr!("ui.cam_op_tip_plunge_feed"), |ui| {
                    shop_row(doc, ui, form, ShopField::PlungeFeed, &tr!("ui.cam_op_plunge_feed_unit", unit = &unit), "")
                });
            })
        });
    }
    coolant_row(ui, form);
    if dwells(form) {
        tip(ui, tr!("ui.cam_op_tip_dwell"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_dwell"), &mut form.dwell));
    }
    if dwells(form) {
        shop_note(ui, &off_shop(doc, form), Rare::Dwell);
    }
}

/// Whether the drilling waits at the bottom: a tap and the pecking cycles don't.
fn dwells(form: &OperationForm) -> bool {
    form.strategy == StrategyChoice::Drill && !matches!(CYCLES.get(form.cycle).copied(), Some("peck" | "chip_break" | "tap"))
}

fn coolant_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let coolants = [
        tr!("ui.cam_op_coolant_off"),
        tr!("ui.cam_op_coolant_flood"),
        tr!("ui.cam_op_coolant_mist"),
        tr!("ui.cam_op_coolant_through"),
        tr!("ui.cam_op_coolant_air"),
    ];
    tip(ui, tr!("ui.cam_op_tip_coolant"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_coolant"), "cam_op_coolant", &mut form.coolant, &coolants));
}

#[cfg(test)]
#[path = "manufacture_operation_form_tests.rs"]
mod tests;

/// The thread mill's rows: a hole's or a shaft's thread, picked from the catalogue's series and
/// sizes or typed (`1/2-13 UNC-2B`), else its pitch typed.
fn draw_thread(app: &SolveApp, ui: &mut egui::Ui, form: &mut OperationForm) {
    let doc = &app.session.doc;
    let sides = [tr!("ui.cam_op_thread_inside"), tr!("ui.cam_op_thread_outside")];
    let mut side = usize::from(!form.internal);
    tip(ui, tr!("ui.cam_op_tip_thread_on"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_thread_on"), "cam_op_thread_on", &mut side, &sides));
    if side != usize::from(!form.internal) {
        form.internal = side == 0;
        form.thread_series = 0;
    }
    let series = thread_series(form.internal);
    if !series.is_empty() {
        let names: Vec<&str> = series.iter().map(|(_, n)| n.as_str()).collect();
        form.thread_series = form.thread_series.min(series.len() - 1);
        tip(ui, tr!("ui.cam_op_tip_thread_series"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam_op_thread_series"), "cam_op_thread_series", &mut form.thread_series, &names)
        });
        if let Some((item, _)) = series.get(form.thread_series) {
            let sizes = thread_sizes(*item, form.internal);
            let mut labels: Vec<&str> = vec![tr!("ui.cam_op_thread_size_pick")];
            labels.extend(sizes.iter().map(String::as_str));
            let mut index = sizes.iter().position(|s| s == form.thread.trim()).map_or(0, |i| i + 1);
            let before = index;
            tip(ui, tr!("ui.cam_op_tip_thread_size"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam_op_thread_size"), "cam_op_thread_size", &mut index, &labels)
            });
            if index != before
                && let Some(size) = index.checked_sub(1).and_then(|i| sizes.get(i))
            {
                form.thread = size.clone();
            }
        }
    }
    tip(ui, tr!("ui.cam_op_tip_thread"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_thread"), &mut form.thread, tr!("ui.cam_op_thread_hint")));
    match named_thread(&form.thread) {
        Some(t) => {
            let pitch = length_input::shown(doc, t.pitch);
            tip(ui, tr!("ui.cam_op_tip_pitch"), |ui| ui_kit::value_row(ui, tr!("ui.cam_op_pitch"), &tr!("ui.cam_op_from_thread", value = &pitch)));
            if !on_side(&t, form.internal) {
                let why = if form.internal {
                    tr!("ui.cam_op_thread_not_hole", thread = form.thread.trim())
                } else {
                    tr!("ui.cam_op_thread_not_shaft", thread = form.thread.trim())
                };
                ui_kit::status_line(ui, &why, ui_kit::StatusTone::Warning);
            }
        }
        None => {
            if !form.thread.trim().is_empty() {
                ui_kit::status_line(ui, &tr!("ui.cam_op_thread_unread", thread = form.thread.trim()), ui_kit::StatusTone::Warning);
            }
            tip(ui, tr!("ui.cam_op_tip_pitch"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_pitch"), &mut form.pitch));
        }
    }
}

/// The work offset register as the control names it (`G55`, `G154 P3`).
fn offset_name(offset: WorkOffset) -> String {
    match offset {
        WorkOffset::Standard { number } => format!("G{number}"),
        WorkOffset::Extended { p } => format!("G154 P{p}"),
    }
}

/// The last operation before `form`'s own place in its setup that cuts walls to size (with
/// `tool`, or any): the tool whose size a Probe Geometry measures, and the stock it leaves on the
/// walls (mm). One that cuts a face the form has picked comes first; a drill, a chamfer or a face
/// is never one.
fn last_cut(p: &Manufacture, form: &OperationForm, tool: Option<&str>) -> Option<(String, f64)> {
    let ops = &p.setup(&form.setup)?.operations;
    let end = form.editing.as_ref().and_then(|id| ops.iter().position(|o| &o.id == id)).unwrap_or(ops.len());
    // A contour picks edges, named by the two faces they lie between.
    let cuts_pick = |picked: &[String]| {
        picked.iter().any(|cut| {
            let (body, name) = parse_geometry_ref(cut);
            form.geometry.iter().any(|g| {
                let (pick_body, face) = parse_geometry_ref(g);
                body == pick_body && name.split('~').next().unwrap_or(name).split('|').any(|n| n == face)
            })
        })
    };
    let mut cuts = ops
        .iter()
        .take(end)
        .rev()
        .filter(|o| !o.suppressed && tool.is_none_or(|t| o.tool == t))
        .filter_map(|o| o.kind.strategy()?.wall_cut().map(|(left, picked)| (o, left, cuts_pick(picked))));
    let last = cuts.next()?;
    let (o, left, _) = if last.2 { last } else { cuts.find(|c| c.2).unwrap_or(last) };
    Some((o.tool.clone(), left.max(0.0)))
}

/// Fills in what the form can tell when a probe corrects a tool: the tool that cut the walls it
/// measures, until one is chosen, and the stock that tool's cut leaves on them, again when the
/// tool changes. Checking a size only goes back to 0. A stock the person typed stays.
fn fill_correction(p: &Manufacture, form: &mut OperationForm, doc: &Document, corrects: bool) {
    if corrects && form.probe_tool_offered {
        // With no such cut yet: the first tool that could make one.
        let first = || p.tools.iter().find(|t| cuts_walls(t.kind)).map(|t| t.id.clone());
        form.probe_update_tool = last_cut(p, form, None).map(|(tool, _)| tool).or_else(first).unwrap_or_default();
    }
    let tool = corrects.then(|| form.probe_update_tool.clone());
    if form.probe_stock_filled.0 == tool {
        return;
    }
    let typed = form.probe_stock_left != form.probe_stock_filled.1;
    form.probe_stock_filled.0 = tool;
    if typed {
        return;
    }
    let left = form.probe_stock_filled.0.as_deref().and_then(|t| last_cut(p, form, Some(t))).map_or(0.0, |(_, left)| left);
    form.probe_stock_left = length_input::shown(doc, left);
    form.probe_stock_filled.1 = form.probe_stock_left.clone();
}

/// Whether a tool of this kind cuts walls to size with its side.
fn cuts_walls(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::FlatEndMill | ToolKind::BullNoseEndMill | ToolKind::BallEndMill | ToolKind::SlotMill | ToolKind::TaperedMill)
}

/// The stock `setup` began with, before an earlier setup cut it: which sides it has.
fn bar_of<'a>(p: &'a Manufacture, setup: &'a Setup) -> &'a Stock {
    let mut at = setup;
    for _ in 0..p.setups.len() {
        let Stock::FromSetup { setup, .. } = &at.stock else { break };
        let Some(before) = p.setup(setup) else { break };
        at = before;
    }
    &at.stock
}

/// What the probe measures: said where what is picked leaves one type, a list where it leaves more.
fn draw_probe_kinds(ui: &mut egui::Ui, form: &mut OperationForm, kinds: &[&str], bar: Option<&Stock>, help: &str) {
    let label = tr!("ui.cam_op_probe_kind");
    let together = form.top_and_center(bar);
    let picked = together.as_ref().is_some_and(|(_, now)| *now);
    // With the top and the sides picked, the list goes back to one of them.
    let offered = match &together {
        Some((TopAndCenter::Stock(_), true)) => {
            let round = matches!(bar, Some(Stock::Cylinder { .. } | Stock::Tube { .. }));
            whole_stock_kinds(round).iter().filter_map(|k| PROBE_KINDS.iter().position(|p| p == k)).collect()
        }
        Some((TopAndCenter::Part(_), true)) => vec![0],
        _ => form.kinds_offered(bar),
    };
    let top_first = if form.probe_on.on_part() { form.part_faces() } else { form.probe_on.faces() }.is_some_and(ProbeFaces::top_first);
    let name = |i: &usize| {
        let kind = kinds.get(*i).copied().unwrap_or_default();
        match PROBE_KINDS.get(*i) {
            _ if !top_first || picked => kind.to_string(),
            Some(ProbeKind::RectBoss | ProbeKind::Boss | ProbeKind::RectPocket | ProbeKind::Bore) => tr!("ui.cam_op_probe_top_center").to_string(),
            _ => tr!("ui.cam_op_probe_top_then", kind = kind).to_string(),
        }
    };
    let mut labels: Vec<String> = offered.iter().map(name).collect();
    if together.is_some() {
        labels.push(tr!("ui.cam_op_probe_top_center").to_string());
    }
    match &labels[..] {
        [] if form.probe_on.on_part() && form.geometry.is_empty() => {
            tip(ui, help, |ui| ui_kit::value_row(ui, label, tr!("ui.cam_op_probe_kind_by_pick")));
        }
        [] => {
            ui_kit::status_line(ui, tr!("ui.cam_op_probe_kind_none"), ui_kit::StatusTone::Error);
        }
        [only] => {
            form.probe_kind = offered.first().copied().unwrap_or(form.probe_kind);
            tip(ui, help, |ui| ui_kit::value_row(ui, label, only));
        }
        _ => {
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let was = if picked { offered.len() } else { offered.iter().position(|i| *i == form.probe_kind).unwrap_or(0) };
            let mut at = was;
            // The longest kind sets the width, so the list doesn't jump from one to the next.
            let room = ui_kit::ContentWidth::dropdown(ui, &labels) + solidcraft_theme::Tokens::get().space_24;
            tip(ui, help, |ui| ui_kit::with_control_room(ui, room, |ui| ui_kit::choice_row(ui, label, "cam_op_probe_kind", &mut at, &labels)));
            match (offered.get(at).copied(), together) {
                (None, Some((picks, false))) => form.pick_top_and_center(picks, None),
                (Some(kind), Some((picks, true))) => form.pick_top_and_center(picks, Some(kind)),
                (Some(kind), _) => form.probe_kind = kind,
                _ => {}
            }
            if at != was {
                ui.ctx().request_repaint();
            }
        }
    }
}

/// The probe's rows: what it measures, from the model or the stock box, the work offset it
/// updates (the setup's own, shown, not chosen), the overtravel and the feed.
fn draw_probe(app: &SolveApp, ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm) {
    let doc = &app.session.doc;
    let kinds = [
        tr!("ui.cam_op_probe_surface_z"),
        tr!("ui.cam_op_probe_corner_external"),
        tr!("ui.cam_op_probe_rect_boss"),
        tr!("ui.cam_op_probe_web_x"),
        tr!("ui.cam_op_probe_web_y"),
        tr!("ui.cam_op_probe_angle_x"),
        tr!("ui.cam_op_probe_surface_x"),
        tr!("ui.cam_op_probe_surface_y"),
        tr!("ui.cam_op_probe_bore"),
        tr!("ui.cam_op_probe_angle_y"),
        tr!("ui.cam_op_probe_boss"),
        tr!("ui.cam_op_probe_pocket_x"),
        tr!("ui.cam_op_probe_pocket_y"),
        tr!("ui.cam_op_probe_rect_pocket"),
        tr!("ui.cam_op_probe_corner_internal"),
    ];
    let sizes = form.strategy == StrategyChoice::ProbeGeometry;
    let help = if sizes { tr!("ui.cam_op_tip_probe_size_kind") } else { tr!("ui.cam_op_tip_probe_kind") };
    draw_probe_kinds(ui, form, &kinds, p.setup(&form.setup).map(|s| bar_of(p, s)), help);
    if matches!(PROBE_KINDS.get(form.probe_kind), Some(ProbeKind::AngleX | ProbeKind::AngleY)) {
        ui_kit::status_line(ui, tr!("ui.cam_op_probe_angle_not_posted"), ui_kit::StatusTone::Warning);
    }
    if sizes {
        draw_probe_size(ui, p, form, doc);
        draw_probe_depth(ui, p, form, doc);
    } else {
        let offset = p.setup(&form.setup).map(|s| offset_name(s.wcs.offset)).unwrap_or_default();
        tip(ui, tr!("ui.cam_op_tip_probe_offset"), |ui| ui_kit::value_row(ui, tr!("ui.cam_op_probe_offset"), &offset));
        draw_probe_depth(ui, p, form, doc);
        probe_travel_rows(doc, ui, form);
    }
}

/// How deep the probe goes beside a wall: worked out from the wall and the vise, or typed. A
/// face touched from above has none.
fn draw_probe_depth(ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm, doc: &Document) {
    if PROBE_KINDS.get(form.probe_kind) == Some(&ProbeKind::SurfaceZ) {
        return;
    }
    let ways = [tr!("ui.cam_op_probe_depth_auto"), tr!("ui.cam_op_probe_depth_typed")];
    let mut at = usize::from(form.probe_depth_typed);
    tip(ui, tr!("ui.cam_op_tip_probe_depth"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_probe_depth"), "cam_op_probe_depth", &mut at, &ways));
    form.probe_depth_typed = at == 1;
    if form.probe_depth_typed {
        // Never blank: it starts where Automatic put the tip, over the vise's jaws, else at what a
        // tall wall is given.
        if form.probe_depth.is_empty() {
            let ball = p.tools.iter().find(|t| t.id == form.tool).map_or(0.0, |t| t.diameter);
            form.probe_depth = form.probe_depth_made.map_or_else(|| typed_depth_start(doc, ball), |made| limit_text(doc, made));
        }
        tip(ui, tr!("ui.cam_op_tip_probe_depth_value"), |ui| {
            ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_depth_value"), &mut form.probe_depth)
        });
    }
}

/// Where a typed depth starts, for a ball `ball` across, mm: what a tall wall is given, in inches
/// up to the next hundredth, since `0.275591 in` reads as a measured size.
pub(crate) fn typed_depth_start(doc: &Document, ball: f64) -> String {
    let deep = ball + WALL_MARGIN;
    let step = 0.254;
    length_input::shown(doc, if length_input::unit(doc) == "in" { (deep / step - 1e-6).ceil() * step } else { deep })
}

/// How far past the surface the probe goes, and its feed.
fn probe_travel_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let unit = length_input::unit(doc).to_string();
    tip(ui, tr!("ui.cam_op_tip_overtravel"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_overtravel"), &mut form.overtravel));
    tip(ui, tr!("ui.cam_op_tip_probe_feed"), |ui| {
        ui_kit::expr_row_positive(ui, &tr!("ui.cam_op_probe_feed_unit", unit = &unit), &mut form.probe_feed)
    });
}

/// A probe's rarely changed rows, in the More fold.
fn draw_probe_more(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    if form.strategy == StrategyChoice::ProbeGeometry {
        if form.corrects_tool() {
            tip(ui, tr!("ui.cam_op_tip_probe_null_band"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_probe_null_band"), &mut form.probe_null_band));
        }
        probe_travel_rows(doc, ui, form);
    }
    tip(ui, tr!("ui.cam_op_tip_probe_clearance"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_clearance"), &mut form.probe_clearance));
    // Off unless chosen: the shop's probing lines print nothing (Post thread, 2026-12-20).
    let prints = [tr!("ui.cam_op_probe_print_off"), tr!("ui.cam_op_probe_print_next_feature"), tr!("ui.cam_op_probe_print_next_component")];
    let mut print = PROBE_PRINTS.iter().position(|p| *p == form.probe_print).unwrap_or(0);
    tip(ui, tr!("ui.cam_op_tip_probe_print"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_probe_print"), "cam_op_probe_print", &mut print, &prints));
    form.probe_print = PROBE_PRINTS.get(print).copied().unwrap_or_default();
}

/// Probe Geometry's own rows: check the size or correct the tool (George, 2026-12-22), and what
/// each needs.
fn draw_probe_size(ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm, doc: &Document) {
    if PROBE_KINDS.get(form.probe_kind).is_some_and(|k| k.corrects_tool()) {
        let after = [tr!("ui.cam_op_probe_after_check"), tr!("ui.cam_op_probe_after_correct")];
        let mut at = usize::from(form.probe_corrects);
        tip(ui, tr!("ui.cam_op_tip_probe_after"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_probe_after"), "cam_op_probe_after", &mut at, &after));
        form.probe_corrects = at == 1;
    }
    let corrects = form.corrects_tool();
    fill_correction(p, form, doc, corrects);
    if corrects {
        let cutters: Vec<&Tool> = p.tools.iter().filter(|t| t.kind != ToolKind::Probe).collect();
        if cutters.is_empty() {
            ui_kit::status_line(ui, tr!("ui.cam_op_no_tools"), ui_kit::StatusTone::Warning);
        } else {
            // None fits yet: "Pick a tool" first, so no tool is offered that didn't cut the wall.
            let was = cutters.iter().position(|t| t.id == form.probe_update_tool);
            let blank = usize::from(was.is_none());
            let names = cutters.iter().map(|t| format!("T{} {}", t.number, t.description));
            let names: Vec<String> = std::iter::repeat_n(tr!("ui.cam_op_hint_pick_tool").to_string(), blank).chain(names).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let mut at = was.unwrap_or(0);
            let help = format!("{}\n{}", tr!("ui.cam_op_tip_probe_update_tool"), tr!("ui.cam_op_probe_needs_comp"));
            tip(ui, &help, |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_probe_update_tool_pick"), "cam_op_probe_update_tool", &mut at, &names));
            if at != was.unwrap_or(0)
                && let Some(t) = at.checked_sub(blank).and_then(|at| cutters.get(at))
            {
                form.probe_update_tool = t.id.clone();
                form.probe_tool_offered = false;
                fill_correction(p, form, doc, corrects);
            }
        }
    }
    tip(ui, tr!("ui.cam_op_tip_probe_stock_left"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_probe_stock_left"), &mut form.probe_stock_left));
    if corrects {
        tip(ui, tr!("ui.cam_op_tip_probe_limit"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_limit"), &mut form.probe_limit));
    } else {
        tip(ui, tr!("ui.cam_op_tip_probe_size_tolerance"), |ui| {
            ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_size_tolerance"), &mut form.probe_size_tolerance)
        });
    }
}

/// A 3D operation's rarely changed rows: the tolerance, the finishing direction, where the tool
/// may go (the boundary) and the faces it treats its own way (surface groups), each group's faces
/// picked in the view like the operation's.
fn draw_3d_more(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Press {
    let mut press = Press::None;
    tip(ui, tr!("ui.cam_op_tip_tolerance"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tolerance"), &mut form.tolerance));
    if form.strategy != StrategyChoice::Adaptive3d {
        let directions = [tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional"), tr!("ui.cam_op_direction_both")];
        tip(ui, tr!("ui.cam_op_tip_cut_direction"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam_op_direction"), "cam_op_cut_direction", &mut form.cut_direction, &directions)
        });
    }
    let mut boundaries = vec![tr!("ui.cam_op_boundary_stock"), tr!("ui.cam_op_boundary_faces"), tr!("ui.cam_op_boundary_part")];
    if form.boundary_region.is_some() {
        boundaries.push(tr!("ui.cam_op_boundary_region"));
    }
    if let Some(picks) = &form.boundary_picks {
        boundaries.push(match picks {
            Boundary3d::Circle { .. } => tr!("ui.circle"),
            Boundary3d::Chain { .. } => tr!("ui.chain"),
            Boundary3d::Sketch { .. } => tr!("ui.sketch"),
            _ => tr!("Bounding box"),
        });
    }
    let before = form.boundary;
    tip(ui, tr!("ui.cam_op_tip_boundary"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam_op_boundary"), "cam_op_boundary", &mut form.boundary, &boundaries)
    });
    if form.boundary != before && form.pick_into == PickInto::Boundary {
        press = Press::PickInto(PickInto::Geometry);
    }
    // The stock's and the part's outline are held by the center: there is no line drawn to cut up to.
    if matches!(form.strategy, StrategyChoice::Parallel | StrategyChoice::SteepShallow) && matches!(form.boundary, 1 | 3) {
        let names = [tr!("ui.cam_op_limit_contact"), tr!("ui.cam_op_limit_center")];
        let mut at = usize::from(form.boundary_by == BoundaryBy::Center);
        tip(ui, tr!("ui.cam_op_tip_limit_by"), |ui| whole_choice_row(ui, tr!("ui.cam_op_limit_by"), "cam_op_limit_by", &mut at, &names));
        form.boundary_by = if at == 1 { BoundaryBy::Center } else { BoundaryBy::Contact };
    }
    if form.boundary == 1 {
        let count = form.boundary_faces.len().to_string();
        ui_kit::value_row(ui, "", &tr!("ui.cam_op_faces_picked", count = &count));
        if form.pick_into == PickInto::Boundary {
            ui_kit::status_line(ui, tr!("ui.cam_op_picking_boundary"), ui_kit::StatusTone::Dim);
            if action(ui, "cam_op_boundary_done", tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_pick_done")) {
                press = Press::PickInto(PickInto::Geometry);
            }
        } else if action(ui, "cam_op_boundary_pick", tr!("ui.cam_op_pick_faces"), tr!("ui.cam_op_tip_pick_faces")) {
            press = Press::PickInto(PickInto::Boundary);
        }
    }

    // Flow's and Blend's passes stop at the faces' own edges: nothing to ride over.
    if matches!(form.strategy, StrategyChoice::Adaptive3d | StrategyChoice::Parallel | StrategyChoice::SteepShallow) {
        tip(ui, tr!("ui.cam_op_tip_cover_undrilled"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_cover_undrilled"), &mut form.cover_undrilled));
        tip(ui, tr!("ui.cam_op_tip_cap_holes"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_cap_holes"), &mut form.cap_holes));
        if form.cap_holes {
            tip(ui, tr!("ui.cam_op_tip_cap_holes"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_cap_width"), &mut form.cap_width));
        }
    }

    let roles = [tr!("ui.cam_op_group_avoid"), tr!("ui.cam_op_group_cut"), tr!("ui.cam_op_group_ride")];
    let [walls, floors, zero] = form.group_starts(doc);
    for (i, g) in form.groups.iter_mut().enumerate() {
        let number = (i + 1).to_string();
        let title = tr!("ui.cam_op_group", group = &number, count = &g.faces.len().to_string());
        if ui_kit::row(ui, &title, |ui| ui_kit::bin_button(ui, tr!("ui.cam_op_group_remove"))).clicked() {
            press = Press::RemoveGroup(i);
        }
        let old = g.role;
        tip(ui, tr!("ui.cam_op_tip_group_role"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam_op_group_role"), &format!("cam_op_group_role_{i}"), &mut g.role, &roles)
        });
        if g.role != old {
            g.role_changed(old, [&walls, &floors], &zero);
        }
        match ROLES.get(g.role).copied() {
            Some("cut") => {
                tip(ui, tr!("ui.cam_op_tip_group_stock"), |ui| {
                    ui_kit::expr_row(ui, tr!("ui.cam_op_radial_stock"), &mut g.first);
                    ui_kit::expr_row(ui, tr!("ui.cam_op_axial_stock"), &mut g.second);
                });
            }
            Some("ride") => {
                tip(ui, tr!("ui.cam_op_tip_group_offset"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_group_offset"), &mut g.first));
            }
            _ => {
                tip(ui, tr!("ui.cam_op_tip_group_clearance"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_group_clearance"), &mut g.first));
            }
        }
        if form.pick_into == PickInto::Group(i) {
            ui_kit::status_line(ui, tr!("ui.cam_op_picking_group"), ui_kit::StatusTone::Dim);
            if action(ui, &format!("cam_op_group_done_{i}"), tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_pick_done")) {
                press = Press::PickInto(PickInto::Geometry);
            }
        } else if action(ui, &format!("cam_op_group_pick_{i}"), tr!("ui.cam_op_pick_faces"), tr!("ui.cam_op_tip_pick_faces")) {
            press = Press::PickInto(PickInto::Group(i));
        }
    }
    if tip(ui, tr!("ui.cam_op_tip_group_add"), |ui| ui_kit::action_row(ui, "cam_op_group_add", tr!("ui.cam_op_group_add"))) {
        press = Press::AddGroup;
    }
    press
}

/// The thread mill's rarely changed rows, in the More fold. Empty boxes are left to the thread or
/// the hole; a named thread gives its own hand and starts.
fn draw_thread_more(ui: &mut egui::Ui, form: &mut OperationForm) {
    let named = named_thread(&form.thread);
    // A box is blank only while what it follows is not known: its hint says what is missing.
    let holes = if form.geometry.is_empty() { tr!("ui.cam_op_hint_pick_holes") } else { tr!("ui.cam_op_hint_each_hole") };
    match &named {
        Some(t) => {
            let hand = if t.left_hand { tr!("ui.cam_op_hand_left") } else { tr!("ui.cam_op_hand_right") };
            tip(ui, tr!("ui.cam_op_tip_hand"), |ui| ui_kit::value_row(ui, tr!("ui.cam_op_hand"), &tr!("ui.cam_op_from_thread", value = hand)));
            let starts = t.starts.to_string();
            tip(ui, tr!("ui.cam_op_tip_starts"), |ui| ui_kit::value_row(ui, tr!("ui.cam_op_starts"), &tr!("ui.cam_op_from_thread", value = &starts)));
        }
        None => {
            let hands = [tr!("ui.cam_op_hand_right"), tr!("ui.cam_op_hand_left")];
            tip(ui, tr!("ui.cam_op_tip_hand"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_hand"), "cam_op_hand", &mut form.hand, &hands));
            tip(ui, tr!("ui.cam_op_tip_starts"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_starts"), &mut form.starts, ""));
        }
    }
    let directions = [tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional")];
    tip(ui, tr!("ui.cam_op_tip_direction"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam_op_direction"), "cam_op_direction", &mut form.direction, &directions)
    });
    tip(ui, tr!("ui.cam_op_tip_radial_passes"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_radial_passes"), &mut form.radial_passes, ""));
    tip(ui, tr!("ui.cam_op_tip_spring_pass"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_spring_pass"), &mut form.spring_pass));
    tip(ui, tr!("ui.cam_op_tip_teeth_per_step"), |ui| {
        ui_kit::text_row(ui, tr!("ui.cam_op_teeth_per_step"), &mut form.teeth_per_step, tr!("ui.cam_op_hint_pick_tool"))
    });
    tip(ui, tr!("ui.cam_op_tip_major"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_major"), &mut form.major, holes));
    tip(ui, tr!("ui.cam_op_tip_thread_depth"), |ui| {
        ui_kit::text_row(ui, tr!("ui.cam_op_thread_depth"), &mut form.thread_depth, tr!("ui.cam_op_hint_set_depth"))
    });
    tip(ui, tr!("ui.cam_op_tip_thread_top"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_thread_top"), &mut form.thread_top, holes));
    tip(ui, tr!("ui.cam_op_tip_thread_bottom"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_thread_bottom"), &mut form.thread_bottom, holes));
}

/// The characters in `text` the engraving cycle has no letter for, spaced, or `None`.
pub(crate) fn cannot_engrave(text: &str) -> Option<String> {
    let mut bad: Vec<char> = text.chars().filter(|c| !solidcraft_cam_engrave::allowed(*c)).collect();
    bad.sort_unstable();
    bad.dedup();
    (!bad.is_empty()).then(|| bad.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" "))
}

/// The design's part number: its Part number property, else the file's name, else the design's.
pub(crate) fn part_number(app: &SolveApp) -> Option<String> {
    let doc = &app.session.doc;
    let file = app.session.path.as_deref().and_then(|p| std::path::Path::new(p).file_stem()).and_then(|s| s.to_str());
    if let Some(n) = doc.metadata.part_number().map(str::trim).filter(|n| !n.is_empty()) {
        return Some(n.to_string());
    }
    let name = file.or(Some(doc.name.as_str()).filter(|n| !n.trim().is_empty()))?;
    Some(shop_part_number(name.trim()).to_string()).filter(|n| !n.is_empty())
}

/// The part number at the front of a model file named the way the shop's ERP files models,
/// `<part>_<n>_<more>._3D_Model_Rev_<rev>` (`1234-567_1_1234567._3D_Model_Rev_A`): George
/// wants the part number alone (2026-12-07). Any other name is kept whole.
pub(crate) fn shop_part_number(name: &str) -> &str {
    const MARKER: &str = "_3D_Model_Rev_";
    let Some(at) = name.find(MARKER) else { return name };
    let head = &name[..at];
    // The part number ends at the first `_<digits>_`.
    let bytes = head.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'_' || i == 0 {
            continue;
        }
        let digits = bytes[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && bytes.get(i + 1 + digits) == Some(&b'_') {
            return head[..i].trim();
        }
    }
    head.trim_end_matches('.').trim()
}

/// The engraving's rows: what to cut, where, and how big and deep.
fn draw_engrave(app: &SolveApp, ui: &mut egui::Ui, form: &mut OperationForm) {
    let what = [tr!("ui.cam_op_engrave_text"), tr!("ui.cam_op_engrave_serial")];
    let mut index = usize::from(form.serial);
    tip(ui, tr!("ui.cam_op_tip_engrave_what"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_engrave_what"), "cam_op_engrave_what", &mut index, &what));
    form.serial = index == 1;
    if form.serial {
        tip(ui, tr!("ui.cam_op_tip_digits"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_digits"), &mut form.digits, ""));
    } else {
        tip(ui, tr!("ui.cam_op_tip_engrave_text"), |ui| {
            ui_kit::text_row(ui, tr!("ui.cam_op_engrave_text"), &mut form.text, tr!("ui.cam_op_engrave_text_hint"))
        });
        // What the shop engraves most (George, 2026-12-07).
        let number = part_number(app);
        if let Some(number) = &number
            && form.text.trim() != number
            && tip(ui, tr!("ui.cam_op_tip_part_number"), |ui| ui_kit::action_row(ui, "cam_op_part_number", tr!("ui.cam_op_part_number")))
        {
            form.text = number.clone();
        }
        // Said as it is typed, not only at Save: the cycle has no letter for these.
        if let Some(bad) = cannot_engrave(&form.text) {
            ui_kit::status_line(ui, &tr!("ui.cam_op_engrave_bad_chars", chars = &bad), ui_kit::StatusTone::Error);
            if action(ui, "cam_op_engrave_drop_chars", tr!("ui.cam_op_engrave_drop_chars"), tr!("ui.cam_op_tip_drop_chars")) {
                form.text.retain(solidcraft_cam_engrave::allowed);
            }
        }
    }
    tip(ui, tr!("ui.cam_op_tip_start"), |ui| {
        ui_kit::expr_row(ui, tr!("ui.cam_op_start_x"), &mut form.start_x);
        ui_kit::expr_row(ui, tr!("ui.cam_op_start_y"), &mut form.start_y);
    });
    tip(ui, tr!("ui.cam_op_tip_face_height"), |ui| {
        if form.geometry.is_empty() {
            ui_kit::expr_row(ui, tr!("ui.cam_op_face_height"), &mut form.engrave_top);
        } else {
            ui_kit::value_row(ui, tr!("ui.cam_op_face_height"), &form.engrave_top);
        }
    });
    tip(ui, tr!("ui.cam_op_tip_letter_height"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_letter_height"), &mut form.letter_height));
    tip(ui, tr!("ui.cam_op_tip_depth"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_depth"), &mut form.depth));
    tip(ui, tr!("ui.cam_op_tip_angle"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_angle"), &mut form.angle));
    if let Some(warning) = form.engrave_warning(&app.session.doc) {
        ui_kit::status_line(ui, &warning, ui_kit::StatusTone::Warning);
    }
}
