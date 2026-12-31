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
use solidcraft_engine::doc::manufacture::model::operation::{finish_tolerance, rough_tolerance};
use solidcraft_engine::doc::manufacture::model::probe::{
    DEFAULT_CORRECTION_LIMIT, DEFAULT_OVERTRAVEL, DEFAULT_PROBE_CLEARANCE, DEFAULT_PROBE_FEED, DEFAULT_SIZE_TOLERANCE, WALL_MARGIN,
};
use solidcraft_engine::doc::manufacture::model::{
    AngleSettings, BetweenPasses, BlendCurves, BlendOrder, Boundary3d, BoundaryBy, Compensation, Coolant, CutDirection, DEFAULT_CHAMFER_CUSP,
    DEFAULT_DRILL_FEED_HEIGHT, DrillCycle, EdgeProfile, Engrave, EngraveContent, FaceDirection, FaceEnds, FixtureAvoid, FlowLines, HeavyBite,
    HeightFrom, HeightRef, HeightRefs, HoleChamfer, Leads, LoopSide, Operation, OperationKind, Passes, Probe, ProbeKind, ProbeUpdate, Setup,
    ShallowPasses, Side, Stock, Strategy, SurfaceGroup, SurfaceRole, Tabs, ThreadDirection, ThreadFeed, ThreadHand, Tool, ToolKind, TraceChamfer,
    WorkOffset, rough_leaves,
};
use solidcraft_engine::doc::thread_forms::{self as threads, ScrewThread};
use solidcraft_kernel::threads as kernel_threads;
use solidcraft_kernel::threads::{ThreadItem, ThreadSide};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use solidcraft_cam_engrave::snap::{Guide, Held, Spots};
use solidcraft_engine::cmd::manufacture_face_spots::{design_to_plane, face_spots};
use solidcraft_engine::cmd::manufacture_finish_after::{After, FinishAfter, begin_finish_after};
use solidcraft_engine::cmd::manufacture_plane::{FaceLevel, Plane, edge_is_level, edge_is_upright, face_level, is_flat_wall};
use solidcraft_engine::cmd::manufacture_tap_holes as tap_holes;

use crate::manufacture_chamfer_holes as chamfer_holes;
use crate::manufacture_tool_dual as dual;
use solidcraft_engine::cmd::manufacture_toolpath::{
    BorePasses, FLUTE_SLACK, PicksRead, ProbeFaces, begin_picks_fit, bore_passes, drill_depths, floor_over, flute_passes, probe_faces,
    toolpaths_made, walls_round_top,
};
use solidcraft_engine::doc::manufacture::MAX_BORE_PASSES;

use solidcraft_cam_library::shop_defaults::ShopDefaults;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_cut_figure::CutDim;
use crate::manufacture_height_view::Height;
use crate::manufacture_my_defaults::{self as my_defaults, Field as Own};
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
    Flow,
    Blend,
    SteepShallow,
    Contour3d,
}

impl StrategyChoice {
    /// Whether the type only roughs (George's RGH): another operation finishes after it.
    pub(crate) fn roughs(self) -> bool {
        matches!(self, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d)
    }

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
        StrategyChoice::Flow,
        StrategyChoice::Blend,
        StrategyChoice::SteepShallow,
        StrategyChoice::Contour3d,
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
            StrategyChoice::Flow => tr!("ui.cam_op_strategy_flow"),
            StrategyChoice::Blend => tr!("ui.cam_op_strategy_blend"),
            StrategyChoice::SteepShallow => tr!("ui.cam_op_strategy_steep_shallow"),
            StrategyChoice::Contour3d => tr!("ui.cam_op_strategy_contour3d"),
        }
    }

    /// Whether its light cuts may run faster than the cutting feed (`speed_up_light_cuts`).
    fn speeds_up_light_cuts(self) -> bool {
        matches!(self, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d)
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
            | StrategyChoice::Flow
            | StrategyChoice::Blend
            | StrategyChoice::SteepShallow
            | StrategyChoice::Contour3d
            | StrategyChoice::Probe
            | StrategyChoice::ProbeGeometry => Geometry::Surfaces,
        }
    }

    /// The cutter compensation choices the strategy offers: the ones that place G41/G42 on their
    /// walls (contour, pocket, chamfer, bore and thread), and Computer alone on every other.
    pub(crate) fn compensations(self) -> &'static [Compensation] {
        let n = match self {
            StrategyChoice::Contour | StrategyChoice::Pocket => 4,
            StrategyChoice::Chamfer | StrategyChoice::Bore | StrategyChoice::ThreadMill => 3,
            _ => 1,
        };
        COMPENSATIONS.get(..n).unwrap_or(&COMPENSATIONS)
    }

    /// Whether the strategy's last pass goes round a wall and closes on itself, so it can run on
    /// past where it started.
    pub(crate) fn closes_on_a_wall(self) -> bool {
        matches!(self, StrategyChoice::Contour | StrategyChoice::Pocket | StrategyChoice::Bore)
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

    /// The kinds of tool this strategy is usually run with, the best first; those in one group are
    /// as good. A new toolpath starts on the first there is one of.
    pub(crate) fn kinds(self) -> &'static [&'static [ToolKind]] {
        use ToolKind as K;
        const END: &[ToolKind] = &[K::FlatEndMill, K::BullNoseEndMill];
        match self {
            StrategyChoice::Probe | StrategyChoice::ProbeGeometry => &[&[K::Probe]],
            StrategyChoice::Face => &[&[K::FaceMill], END],
            StrategyChoice::Contour | StrategyChoice::Pocket | StrategyChoice::Adaptive | StrategyChoice::Adaptive3d | StrategyChoice::Bore => &[END],
            StrategyChoice::Slot => &[&[K::SlotMill], END],
            StrategyChoice::Chamfer => &[&[K::ChamferMill], &[K::CounterSink], &[K::SpotDrill]],
            StrategyChoice::Drill => {
                &[&[K::Drill], &[K::SpotDrill], &[K::CenterDrill], &[K::Tap], &[K::Reamer], &[K::CounterBore], &[K::CounterSink], &[K::BoringBar]]
            }
            StrategyChoice::ThreadMill => &[&[K::ThreadMill]],
            StrategyChoice::Trace => &[END, &[K::BallEndMill], &[K::ChamferMill], &[K::SpotDrill]],
            StrategyChoice::Engrave => &[&[K::SpotDrill], &[K::ChamferMill], &[K::BallEndMill]],
            StrategyChoice::Parallel | StrategyChoice::Flow | StrategyChoice::Blend | StrategyChoice::SteepShallow | StrategyChoice::Contour3d => {
                &[&[K::BallEndMill], &[K::BullNoseEndMill]]
            }
        }
    }

    /// Whether `tool` is one of [`StrategyChoice::kinds`]: those come first in the tool list; any
    /// tool can still be picked.
    pub(crate) fn suits(self, tool: &Tool) -> bool {
        self.kinds().iter().any(|kinds| kinds.contains(&tool.kind))
    }

    /// Whether a new toolpath may start on `tool` with nothing better in the job. Holes and chamfers
    /// start only on a tool made for them: a drill cycle under a face mill goes through the part.
    /// No other type starts on a tool that only goes down.
    pub(crate) fn starts_on(self, tool: &Tool) -> bool {
        use ToolKind as K;
        let holes = [K::Drill, K::SpotDrill, K::CenterDrill, K::Tap, K::Reamer, K::CounterBore, K::CounterSink, K::BoringBar, K::ThreadMill];
        self.suits(tool) || self.geometry() != Geometry::Holes && self != StrategyChoice::Chamfer && !holes.contains(&tool.kind)
    }

    /// Whether the strategy follows the part's 3D faces (tolerance, boundary, surface groups).
    pub(crate) fn is_3d(self) -> bool {
        matches!(
            self,
            StrategyChoice::Adaptive3d
                | StrategyChoice::Parallel
                | StrategyChoice::Flow
                | StrategyChoice::Blend
                | StrategyChoice::SteepShallow
                | StrategyChoice::Contour3d
        )
    }

    /// The tolerance a new operation starts at (mm): George's roughing or finishing one.
    pub(crate) fn tolerance(self) -> f64 {
        if self == StrategyChoice::Adaptive3d { rough_tolerance() } else { finish_tolerance() }
    }

    /// The boundary a new operation starts with ([`OperationForm::boundary`]): 3D Adaptive the whole
    /// stock, all the way round, the others the part's outline.
    fn first_boundary(self) -> usize {
        usize::from(self == StrategyChoice::Adaptive3d)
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
            StrategyChoice::Flow => "flow3d",
            StrategyChoice::Blend => "blend3d",
            StrategyChoice::SteepShallow => "steep_shallow3d",
            StrategyChoice::Contour3d => "contour3d",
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
            Strategy::Flow3d { .. } => StrategyChoice::Flow,
            Strategy::Blend3d { .. } => StrategyChoice::Blend,
            Strategy::SteepShallow3d { .. } => StrategyChoice::SteepShallow,
            Strategy::Contour3d { .. } => StrategyChoice::Contour3d,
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
    /// Edges at any slope, one after another (Blend's start and end curves).
    Curve,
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
    /// toolpath's own stock to leave, its type and its tool: a finishing type leaves none of the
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

/// Which of a face's own lines Flow follows, in the order the form lists them.
const FLOW_LINES: [FlowLines; 3] = [FlowLines::Longer, FlowLines::U, FlowLines::V];
/// Which of Blend's passes come first, in the order the form lists them.
const BLEND_ORDERS: [BlendOrder; 2] = [BlendOrder::OutsideIn, BlendOrder::InsideOut];
/// A bore's directions, in the list's order: it cuts one way round (Both is refused).
const BORE_DIRECTIONS: [CutDirection; 2] = [CutDirection::Climb, CutDirection::Conventional];

/// The drilling cycles, in the Cycle list's order.
const CYCLES: [&str; 5] = ["drill", "peck", "chip_break", "tap", "bore"];
/// The cutter compensation choices, in the list's order. A chamfer isn't offered the last (its
/// tool runs closer to the edge than its radius, so the control can't work the path out).
const COMPENSATIONS: [Compensation; 4] = [Compensation::Computer, Compensation::Wear, Compensation::InverseWear, Compensation::Control];
/// The coolant choices, in the Coolant list's order.
pub(crate) const COOLANTS: [Coolant; 6] = [Coolant::Off, Coolant::Flood, Coolant::Mist, Coolant::ThroughTool, Coolant::Air, Coolant::AirThroughTool];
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
pub(crate) const BORE_PITCH_SHARE: f64 = 0.1;

/// How many tool diameters wide an opening a new 3D Adaptive rides over, once told to: a tool twice
/// as small as the hole is hardly helped by it, and one bigger has to come straight down in it.
const CAP_TOOLS: f64 = 2.0;
/// The same for a finish (mm, 1 in).
const FINISH_CAP: f64 = 25.4;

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
    /// Its lines were drawn once: those opened for the form before it are closed again.
    lines_drawn: bool,
    /// The operation types are shown to pick from, in place of the boxes.
    pub(crate) choosing: Choosing,
    pub(crate) find_type: String,
    /// The view last scrolled to its top.
    pub(crate) at_top: Option<(StrategyChoice, Choosing)>,
    /// Surface speed and chip load, worked out from the speed and feed.
    pub(crate) links: SpeedLinks,
    /// The shop's library tools, offered in the tool list under the job's.
    pub(crate) library: crate::manufacture_tool_shelf::Shelf,
    /// The tool list's find box.
    pub(crate) tool_row: crate::manufacture_tool_choice::ToolRow,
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
    /// The machine's rotary angles in the tool axis's boxes, as typed, and as the plane has them.
    pub(crate) plane_angles: [String; 2],
    pub(crate) plane_angles_set: [String; 2],
    /// The angles (degrees) the plane was made from, not a face.
    pub(crate) plane_by_angles: Option<[f64; 2]>,
    /// Where the next click in the view goes.
    pub pick_into: PickInto,
    /// Edge clicks take the edge alone, as Alt-click does: for PCs whose window manager keeps Alt.
    pub single_edges: bool,
    /// The smallest and largest hole diameter Pick holes in range takes, as typed.
    pub hole_from: String,
    pub hole_to: String,
    /// The widest hole of the part the type takes (mm), read once for each type but Drill: the
    /// size range starts at every hole the tool goes in.
    widest_hole: Option<((StrategyChoice, bool), [f64; 2])>,
    /// The threads the part's holes are tapped with, for a 2D chamfer's list.
    pub(crate) tap_sizes: crate::manufacture_chamfer_holes::TapSizes,
    /// The design, the way it is looked at and the picks [`read_side`] last read.
    side_read: Option<SideKey>,
    /// Whether the picks don't say if they are holes or bosses: the form asks then.
    pub(crate) side_asked: bool,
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
    /// The size of the drawing pointed at or typed in, a frame ago.
    hot: Option<CutDim>,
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
    /// A new drilling's holes picked for its tool (George, 2026-12-07): the tool and the way it
    /// looks they were picked for, and whether the list is still that pick (a hand pick stops the
    /// next tool replacing it).
    pub(crate) auto_holes_for: Option<(String, String)>,
    pub(crate) auto_holes: bool,
    /// That pick found no hole: another way of looking may.
    auto_holes_none: bool,
    /// How many holes that was and for what tool, for the hover while they are still the form's own
    /// pick. Kept apart from `note`, which is shown on the form.
    pub(crate) auto_holes_said: String,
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
    /// Whether it is still to start on the best tool in its machine ([`crate::manufacture_start_tool`]).
    pub(crate) tool_to_start: bool,
    /// It has been put on the job's best tool while the shop's folder was looked for.
    pub(crate) tool_early: bool,
    /// The person picked the tool, or changed it.
    pub(crate) tool_by_hand: bool,
    /// The size of the holes a drill was last looked for, mm.
    pub(crate) drilled_size: Option<f64>,
    /// The machine's tool that was put in the job for it to start on.
    pub(crate) tool_lent: Option<Tool>,
    /// The boxes of the tool's stick-out and flute length.
    pub(crate) tool_sizes: crate::manufacture_stick_out::ToolSizes,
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
    /// The lowest point of the picks, mm.
    picked_lowest: Option<f64>,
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
    /// How far a closed 2D contour pass runs past where it started.
    pub overlap: String,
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
    /// The chamfer was ticked for the tool picked, not by hand: another tool takes it off again.
    chamfer_by_tool: bool,
    /// The tool is a spot or center drill; and the chamfer's size as the form last filled it itself.
    spots: bool,
    pub(crate) chamfer_size_filled: String,
    /// The same for the Bore cycle.
    bores_by_tool: bool,
    pub hole_chamfer_by: usize,
    pub hole_chamfer_size: String,
    /// Drilling: the R plane above each hole's top; `None` in the saved operation shows the
    /// built-in one and is saved as it was while the box still says so.
    pub drill_feed_height: String,
    pub(crate) drill_feed_height_unset: bool,
    /// Drilling: how deep a hole goes (0 the hole's own depth, 1 the stock's bottom, 2 the picked
    /// [`Self::drill_bottom_face`]), then the point and this much past it.
    pub drill_depth: usize,
    /// The flat face a drilling goes down to, set as long as `drill_depth` is 2.
    pub drill_bottom_face: Option<String>,
    pub tip_through: bool,
    /// Drilling: how far (mm) the drill can go on under every picked hole before it meets the
    /// part; none where a hole can't be read, or while they are being read ([`refresh_under`]).
    pub(crate) open_under: PartRead<Vec<f64>>,
    /// Which of the holes picked by itself the part is over ([`drop_covered`]).
    pub(crate) under_metal: PartRead<Vec<bool>>,
    /// Where the walls that hang from a contour's picked edges or faces end (`walls_foot`), mm.
    pub(crate) walls_foot: Option<f64>,
    /// The highest floor a wall of a contour's picked edges stands on (`highest_foot`), mm.
    pub(crate) higher_floor: Option<f64>,
    /// What both were read for.
    walls_read: Option<ReadKey>,
    pub break_through: String,
    /// The holes open below go past their end by themselves, each of them only: a new drilling, or
    /// one saved so.
    pub(crate) by_hole: bool,
    /// [`Self::tip_through`] goes by the holes till a person ticks it.
    pub(crate) tip_by_hole: bool,
    /// How far the tool stays off the setup's fixtures beside them (George, 2026-12-24: "where can i
    /// overide the clearance to be smaller").
    pub fixture_clearance: String,
    /// The same over them.
    pub(crate) fixture_floor: String,
    /// What the box stood for when the form opened: the operation's own distances, its setup's or
    /// the built-in ones. The operation gets its own only once the box says something else.
    pub(crate) fixture_avoid: FixtureAvoid,
    /// Whether the setup has its own clearance: it then stands over the person's own default.
    pub(crate) setup_clearance: bool,
    /// A contour's holding tabs.
    pub contour_tabs: crate::manufacture_contour_tabs::TabRows,
    /// Face: ends the operation was saved with, for the tool of diameter `face_ends_tool`. `None`,
    /// as every new one: worked out from the cutter.
    pub(crate) face_ends: Option<FaceEnds>,
    face_ends_tool: f64,
    /// A contour's picked start (design coordinates, mm), carried until the form has its pick button.
    pub contour_entry: Option<[f64; 3]>,
    pub chamfer_width: String,
    /// The Width (mm) of a 2D chamfer saved before Width meant the extra past a modelled chamfer
    /// (2026-12-22): saved with the same length, however typed, it keeps that meaning (cut as
    /// before, red until checked); a new Width, or a modelled chamfer picked, gives the new one.
    pub(crate) chamfer_width_saved_old: Option<f64>,
    /// The leads a 2D chamfer being edited was saved with (`Some(None)`: none, straight down beside
    /// the edge), kept until its lead radius changes; `None` for a new one.
    pub(crate) chamfer_leads: Option<Option<Leads>>,
    pub tip_offset: String,
    /// 2D chamfer: chamfer or round, and the stepped cut's cusp (mm), carried as read until the
    /// form shows them (Fern).
    pub chamfer_profile: EdgeProfile,
    pub chamfer_cusp: f64,
    /// Bore: the helix's drop a turn (blank = 10% of the tool's diameter), the turns at full
    /// size, and Climb or Conventional ([`BORE_DIRECTIONS`]).
    pub bore_pitch: String,
    /// How far past the end of a through hole a Bore goes; follows the tool until typed.
    pub bore_through: String,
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
    /// What the toolpaths before and after this one do to its walls and floors
    /// ([`refresh_finish_after`]).
    pub(crate) finish_after: PartRead<FinishAfter>,
    /// The levels of the fixture faces its heights are measured from.
    pub(crate) fixture_faces: PartRead<Vec<(HeightFrom, f64)>>,
    /// The ones before it ticked to leave stock for it, once it is saved.
    pub(crate) leave_on: Vec<String>,
    pub bore_direction: usize,
    /// Trace: how far below the curves the tip runs, and a chamfer along them (its width in
    /// `chamfer_width`; the tip offset stays 0, the strategy takes no other).
    pub axial_offset: String,
    pub trace_chamfer: bool,
    /// Contour and chamfer: cut only the picked edges as open chains (Theo's `open_chain`, Verify Vera's
    /// ruling 2026-12-20): ticked by itself while the picks don't close into loops, until it is
    /// ticked or unticked by hand or read from a saved operation ([`OperationForm::open_chain_set`]).
    pub contour_open_chain: bool,
    /// Contour: roughing passes run their whole length instead of only where stock stands.
    pub contour_full_passes: bool,
    /// Whether the contour goes round an outline in place of picked edges.
    pub(crate) contour_outline: crate::manufacture_contour_outline::Outline,
    /// 2D contour: the last finishing pass once more. Its own box: the shop's starting value is for bores.
    pub contour_spring_pass: bool,
    /// Adaptive: how the tool goes back to the next pass.
    pub between_passes: BetweenPasses,
    /// Trace: the sketch lines and texts it follows beside the picked edges.
    pub trace_sketch: Vec<solidcraft_engine::doc::manufacture::model::SketchCurves>,
    /// How deep a Face's last pass is (0: as deep as the others).
    pub face_finish_depth: String,
    pub(crate) sketch_rows: crate::manufacture_trace_sketch::Rows,
    /// The height (mm) of the lowest sketch picked.
    pub(crate) sketch_level: Option<f64>,
    /// Which way a Face's passes run.
    pub face_direction: FaceDirection,
    /// Face: the faces or edges it stays inside of, kept as they were saved.
    pub face_outline: Vec<String>,
    /// Whether the Open chain box was set by hand or came with a saved operation, so the picks no
    /// longer tick it.
    pub open_chain_set: bool,
    /// The closed-chain side (outside, inside, on) the person had before the box was ticked, put
    /// back when it is unticked (Verify Vera on #586).
    pub closed_side: Option<(usize, BTreeMap<String, usize>)>,
    /// The sides of a contour's picks that are not on [`Self::side`], by pick: every pick of a loop
    /// is on one side.
    pub(crate) sides: BTreeMap<String, usize>,
    /// The picks whose side is settled: a loop picked after them gets its own from its walls.
    pub(crate) sided: BTreeSet<String>,
    /// Those of them whose wall doesn't tell its air side, while nobody has looked at it.
    pub(crate) unread_sides: BTreeSet<String>,
    /// Whether a person chose the contour's side, or it was saved: until then it is the air side
    /// of the loops picked.
    pub(crate) side_set: bool,
    /// Rest machining on a pocket: kept as the operation has it (no control for it yet).
    pub rest: bool,
    /// 3D Adaptive's own rest machining: on in a new one (George, 2026-12-06), and as saved in one
    /// being edited, which the form has no box for.
    pub rough_rest: bool,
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
    /// (index into [`HEAVY_BITES`]).
    pub optimal_load: String,
    pub heavy_bite: usize,
    /// 2D and 3D Adaptive: light cuts run faster than the cutting feed.
    pub speed_up_light_cuts: bool,
    /// Adaptive: the open passes cut climb and conventional in turn.
    pub both_ways: bool,
    /// What the person at the machine is told ahead of this toolpath.
    pub note_to_operator: String,
    /// An Adaptive's feed when not cutting, in the design's unit per minute.
    pub free_feed: String,
    /// Whether `free_feed` was typed (or is the shop's default); else it follows the cutting feed.
    pub free_feed_typed: bool,
    /// 2D adaptive: clear round the picked top from outside the stock, once `from_outside_set`
    /// (ticked or unticked by hand, or read from a saved operation); until then the picks and the
    /// bottom say ([`OperationForm::clears_outside`]).
    pub from_outside: bool,
    pub from_outside_set: bool,
    /// The picks, where all are flat faces, as last measured.
    picked_flats: Option<PickedFlats>,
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
    /// Flow: which of the picked faces' own lines the passes follow (index into [`FLOW_LINES`]).
    pub flow_along: usize,
    /// Flow and Blend: how far the passes carry on past the picked faces, in line with them.
    pub blend_extension: String,
    /// Blend between two picked curves: which comes first (index into [`BLEND_ORDERS`]).
    pub blend_order: usize,
    /// Blend: what the passes run between: 0 two edges it finds on the picked faces, 1 the two picked
    /// curves.
    pub blend_from: usize,
    /// Blend finding its own edges: the other two of them.
    pub blend_turned: bool,
    /// Blend: the start curve's edges and the end curve's.
    pub blend_curves: [Vec<String>; 2],
    /// Parallel, Steep and Shallow, 3D Adaptive: ride over openings in the part's top no wider than
    /// `cap_width`.
    pub cap_holes: bool,
    pub cap_width: String,
    /// 3D Adaptive, Steep and Shallow and 3D Contour: stop at the part's own lower edge at each place, or
    /// `past_part` past it, in place of the bottom height everywhere.
    pub stop_at_part: bool,
    pub past_part: String,
    /// Parallel, Steep and Shallow, 3D Adaptive: pass over holes the stock still fills.
    pub cover_undrilled: bool,
    /// 3D Adaptive: step up between levels by at most `fine_stepdown`, and a level at each flat.
    pub step_up: bool,
    pub fine_stepdown: String,
    pub flats: bool,
    /// 3D Adaptive: the radius left where a wall meets a flat floor and the part is drawn sharp. The
    /// tool's own corner radius until typed.
    pub corner_to_leave: String,
    /// 2D and 3D Adaptive: the trial switch, cut by the new passes. Off on every new toolpath.
    pub new_passes: bool,
    /// Steep and Shallow: spiral down the steep walls.
    pub spiral: bool,
    pub parallel_angle: String,
    pub slope: String,
    /// Steep and Shallow's Blend band along the shallow areas' edges, as a percentage of the
    /// tool's diameter (George, 2026-12-06: 15% by default, editable; 0 is parallel only).
    pub blend_band: String,
    /// Where the tool's centre may go: 0 the part's outline grown by a tool width (a new finish's
    /// choice), 1 the whole stock (a new 3D Adaptive's), 2 the silhouette of
    /// `boundary_faces`, 3 all the way around, 4 a drawn region read back (kept as saved), and from 5
    /// the ones of `manufacture_boundary_form`.
    pub boundary: usize,
    pub boundary_faces: Vec<String>,
    pub boundary_region: Option<Vec<Vec<[f64; 2]>>>,
    /// What a drawn boundary holds: the tool's center, or where it touches the part.
    pub boundary_by: BoundaryBy,
    /// The slopes a 3D finish cuts, from flat: a 3D contour starts at its steep angle instead.
    pub slope_from: String,
    pub slope_to: String,
    /// Steep and Shallow: how the passes over the shallow areas run.
    pub shallow_passes: ShallowPasses,
    /// The box, circle, chain or sketch the tool stays in, when `boundary` is one of those.
    pub(crate) limit: crate::manufacture_boundary_form::Limit,
    pub groups: Vec<GroupForm>,
    /// Probing: the type (index into [`PROBE_KINDS`]), the overtravel and clearance (lengths),
    /// the feed (per minute, as the other feeds), and whether the stock box is measured.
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
    /// Math saved while the design was in another unit, and what its box shows: the number.
    pub(crate) math_in_other_units: Vec<(solidcraft_engine::doc::manufacture::model::FieldFormula, String)>,
    /// The toolpath as the form holds it is the saved one: what a check found of that one is of this one.
    pub(crate) unchanged: bool,
    /// While the text's box is dragged in the view: where in the box it was grabbed (WCS X and
    /// Y from the start).
    pub drag_grab: Option<[f64; 2]>,
    /// What the dragged box can line up with on the picked face, read once as the drag starts.
    pub drag_spots: Option<Spots>,
    /// What the box lines up with now, along the text and up the letters, while it is dragged.
    pub drag_guides: [Option<Guide>; 2],
    /// The spot the text is kept on while it is typed, sized or turned: the middle of a picked
    /// face, or where a drag snapped.
    pub text_held: Option<HeldText>,
    /// The face the text was last put on, so a click on the box over it does not move it back.
    pub text_face: Option<String>,
    /// The warning Save gave last; a second Save with the same values keeps them.
    pub ask_again: Option<String>,
    /// The red line this form's own Save put up: it goes when what it asks for is there.
    pub(crate) refused: Option<String>,
    /// What Save was pressed on while the heights over the vise were being read.
    save_waits: Option<PressedOn>,
    /// Whether the heights were filled from the geometry once (a new form does it on its first
    /// draw).
    pub measured: bool,
    /// The tool's round end (mm) the bottom was measured for, where the bottom hangs on it
    /// ([`tip_radius`]).
    pub(crate) measured_for: Option<f64>,
    /// Why the last Use Selection or OK did not go through.
    pub note: Option<String>,
    /// The `note` that only says what was done, with nothing to look at: it is no warning.
    pub(crate) plain_note: Option<String>,
    /// Whether every hole of the picked sizes is taken.
    pub(crate) all_of_size: crate::manufacture_same_size::AllOfSize,
    /// The name the form last filled in by itself, and the tool and type it was made for: while
    /// the name box still holds it, a new tool or type names the operation again; once typed
    /// over, the name is the person's and stays.
    pub auto_name: String,
    pub named_for: Option<(String, StrategyChoice, Option<&'static str>, Option<String>)>,
    /// The print's dims the picks are on, for the name, and the picks and design they were read for.
    pub(crate) dims: (Option<(u64, Vec<String>)>, Option<String>),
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
    /// The person's own defaults, and which boxes hold one (`manufacture_my_defaults`).
    pub(crate) mine: crate::manufacture_my_defaults::Mine,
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

/// The heights the form filled in by itself, as text; `None` for one it never filled (an edited
/// operation's saved heights are the person's).
#[derive(Clone, Debug, Default)]
pub struct Filled {
    pub top: Option<String>,
    pub bottom: Option<String>,
    pub clearance: Option<String>,
    pub retract: Option<String>,
    pub engrave_top: Option<String>,
    /// The boxes [`OperationForm::drive_defaults`] keeps filled, as it last filled them.
    pub stepdown: Option<String>,
    pub bore_pitch: Option<String>,
    pub bore_through: Option<String>,
    pub break_through: Option<String>,
    pub hole_from: Option<String>,
    pub hole_to: Option<String>,
    /// Wall and floor stock, of a new operation only.
    pub radial_stock: Option<String>,
    pub axial_stock: Option<String>,
    /// A thread mill's: shown in the boxes, saved as automatic while they still hold them.
    pub pitch: Option<String>,
    pub major: Option<String>,
    pub thread_depth: Option<String>,
    pub thread_top: Option<String>,
    pub thread_bottom: Option<String>,
    pub teeth_per_step: Option<String>,
    /// A new contour's, from the stock beside its edges.
    pub rough_passes: Option<String>,
    /// A new trace's depth below its line.
    pub axial_offset: Option<String>,
    /// The Offset of a box, circle, chain or sketch boundary.
    pub limit_offset: Option<String>,
    pub corner_to_leave: Option<String>,
    /// The lead's radius, as the tool gave it.
    pub lead_radius: Option<String>,
    /// 3D Adaptive's widest opening to ride over: [`CAP_TOOLS`] times the tool.
    pub cap_width: Option<String>,
}

/// The boxes that follow a source as they stood before the rows were drawn
/// ([`OperationForm::keep_typed`]).
struct Followers {
    of: (String, StrategyChoice),
    held: [Option<String>; 28],
}

/// How far over a hole's top a bore starts when nobody typed it (mm, .050 in).
const BORE_ABOVE: f64 = 1.27;

/// What the picked flat faces say of where a pocket or 2D adaptive starts, mm in the form's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PickedFlats {
    lowest: f64,
    part_top: Option<f64>,
    /// The raw stock's top, when it has one of its own.
    stock_top: Option<f64>,
}

impl PickedFlats {
    /// `None` where a pick is no flat face square to the tool: an edge at the part's top is the
    /// mouth of a pocket, not the part's top.
    fn of(measure: &Value) -> Option<PickedFlats> {
        let z = |v: &Value, key: &str| v.get(key).and_then(Value::as_f64);
        let items = measure.get("items").and_then(Value::as_array).filter(|i| !i.is_empty())?;
        let flat = |i: &Value| {
            let (low, high) = (z(i, "z_min")?, z(i, "z_max")?);
            (i.get("kind").and_then(Value::as_str) == Some("plane") && high - low <= SAME_LEVEL).then_some(low)
        };
        let levels = items.iter().map(flat).collect::<Option<Vec<f64>>>()?;
        let lowest = levels.into_iter().reduce(f64::min)?;
        Some(PickedFlats { lowest, part_top: z(measure, "part_top"), stock_top: z(measure, "stock_top") })
    }
}

/// Faces this close (mm) are at one height: what a floor may stand over the bottom and still be cut.
const SAME_LEVEL: f64 = 0.01;

/// The bottoms of a form's picks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PickedBottoms {
    /// What the Bottom box shows for them: the depth, or that each hole goes to its own.
    shown: String,
    deepest: String,
}

/// How deep a new trace cuts a sketch's lines or text, mm (.010 in): a mark, not a slot.
const MARKING_DEPTH: f64 = 0.254;

/// Put `value` in `field` when the person has not typed over what the form put there last.
fn refill(field: &mut String, last: &mut Option<String>, value: String) {
    if last.as_deref() == Some(field.as_str()) {
        *field = value.clone();
        *last = Some(value);
    }
}

/// Put `value` in `field` when the field is blank or still holds what the form put there last
/// (George, 2026-12-17: "Nothing should default to be blank"); a typed value stays. While someone
/// is `typing`, a blank field is left blank: it may be the one being typed in.
pub(crate) fn drive(field: &mut String, last: &mut Option<String>, value: String, typing: bool) {
    if (field.trim().is_empty() && !typing) || last.as_deref() == Some(field.as_str()) {
        field.clone_from(&value);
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

/// `text` read with `tool`'s sizes as words (`flute length`, `diameter`, ...); without a tool word
/// it reads as any other typed value. A name the design gave one of its own parameters is that
/// parameter. The engine works saved math out with the same reader.
pub(crate) fn eval_with_tool(doc: &Document, tool: Option<&Tool>, text: &str, kind: ValueKind) -> solidcraft_engine::doc::Result<f64> {
    crate::manufacture_math::eval(doc, text, kind, true, &|text| read_with_tool(doc, tool, text, kind))
}

/// [`eval_with_tool`] of `text` just as it is typed.
fn read_with_tool(doc: &Document, tool: Option<&Tool>, text: &str, kind: ValueKind) -> solidcraft_engine::doc::Result<f64> {
    match tool.filter(|_| solidcraft_cam_library::tool_words::names_tool(text)) {
        Some(tool) => solidcraft_engine::cmd::manufacture_formulas::eval_typed(doc, Some(tool), length_input::unit(doc), text, kind),
        None => doc.eval(&length_input::expression(doc, text, kind), kind),
    }
}

/// Math typed with a unit on a number that a size is multiplied by, as it is read and saved: without it.
pub(crate) fn mended(doc: &Document, tool: Option<&Tool>, text: &str, kind: ValueKind) -> Option<String> {
    crate::manufacture_math::mended(doc, text, kind, &|text| read_with_tool(doc, tool, text, kind))
}

/// The sizes `tool` has, as the list under a box being typed in offers them. One whose name the
/// design already uses is offered in the spelling that is always the tool's.
pub(crate) fn tool_suggestions(doc: &Document, tool: &Tool) -> Vec<crate::params_dialog::ToolSuggestion> {
    use solidcraft_cam_library::tool_words::{Size, of};
    let short = |v: f64| {
        let text = format!("{v:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let unit = length_input::unit(doc);
    let scale = solidcraft_engine::doc::expr::unit_info(unit).map_or(1.0, |(_, scale)| scale);
    of(tool)
        .into_iter()
        .map(|(word, size)| crate::params_dialog::ToolSuggestion {
            word,
            shown: crate::params_dialog::Suggestion {
                text: if doc.has_parameter(word.name) { word.long } else { word.name }.to_string(),
                kind: "tool".to_string(),
                detail: match size {
                    Size::Length(mm) => format!("{} {unit}", short(mm / scale)),
                    Size::Angle(rad) => format!("{}°", short(rad.to_degrees())),
                    Size::Number(v) => short(v),
                },
            },
        })
        .collect()
}

/// How deep a pass starts (mm) until the shop's table or the tool says: half the tool's diameter,
/// and a face mill's shallow pass.
fn start_depth(tool: &Tool) -> f64 {
    tool.diameter * if tool.kind == ToolKind::FaceMill { solidcraft_cam_library::shop_feeds::FACE_MILL_DEPTH } else { 0.5 }
}

impl OperationForm {
    /// A new operation in `setup`: the strategy's defaults, the first tool, heights from the stock.
    pub(crate) fn new(doc: &Document, program: &Value, setup: &str, strategy: StrategyChoice) -> OperationForm {
        let p = program_of(program);
        let len = |mm: f64| length_input::shown(doc, mm);
        let (bottom, top) = p.setup(setup).and_then(stock_z).unwrap_or((0.0, 0.0));
        let mut form = OperationForm {
            shop: None,
            more_opened: false,
            lines_drawn: false,
            choosing: Choosing::No,
            find_type: String::new(),
            at_top: None,
            links: SpeedLinks::default(),
            library: Default::default(),
            tool_row: Default::default(),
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
            plane_angles: ["0", "0"].map(String::from),
            plane_angles_set: ["0", "0"].map(String::from),
            plane_by_angles: None,
            pick_into: PickInto::Geometry,
            single_edges: false,
            hole_from: String::new(),
            hole_to: String::new(),
            widest_hole: None,
            tap_sizes: Default::default(),
            side_read: None,
            side_asked: false,
            colour: None,
            colour_only: false,
            colour_cache: ColourCache::default(),
            shown: Shown::default(),
            hover_row: None,
            hot: None,
            hover_pick: (String::new(), Vec::new()),
            hover_out: false,
            hover_on: None,
            area: None,
            hole_boxes: None,
            auto_holes_for: None,
            auto_holes: false,
            auto_holes_none: false,
            auto_holes_said: String::new(),
            modelled_chamfer_angle: None,
            focus: None,
            diameters: Vec::new(),
            walls: Vec::new(),
            strategy,
            name: String::new(),
            tool: String::new(),
            tool_to_start: true,
            tool_early: false,
            tool_by_hand: false,
            drilled_size: None,
            tool_lent: None,
            tool_sizes: Default::default(),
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
            picked_lowest: None,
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
            overlap: len(solidcraft_engine::doc::manufacture::model::CONTOUR_OVERLAP),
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
            bore_through: String::new(),
            bore_finish: "1".into(),
            bore_passes: tr!("ui.cam_op_bore_passes_all").to_string(),
            bore_count: WorkedOut::default(),
            drill_deep: WorkedOut::default(),
            tool_fit: PartRead::default(),
            finish_after: PartRead::default(),
            fixture_faces: PartRead::default(),
            leave_on: Vec::new(),
            bore_direction: 0,
            axial_offset: len(0.0),
            trace_chamfer: false,
            hole_chamfer: false,
            chamfer_by_tool: false,
            spots: false,
            chamfer_size_filled: len(small_chamfer(doc)),
            bores_by_tool: false,
            hole_chamfer_by: 0,
            hole_chamfer_size: len(small_chamfer(doc)),
            drill_feed_height: len(ShopDefaults::default().drill_feed_above),
            drill_feed_height_unset: false,
            drill_depth: 0,
            drill_bottom_face: None,
            tip_through: false,
            open_under: PartRead::default(),
            under_metal: PartRead::default(),
            walls_foot: None,
            higher_floor: None,
            walls_read: None,
            break_through: len(0.0),
            by_hole: true,
            tip_by_hole: true,
            fixture_clearance: len(FixtureAvoid::DEFAULT.radial),
            fixture_floor: len(FixtureAvoid::DEFAULT.axial),
            fixture_avoid: FixtureAvoid::DEFAULT,
            setup_clearance: p.setup(setup).is_some_and(|s| s.fixture_avoid.is_some()),
            contour_tabs: crate::manufacture_contour_tabs::TabRows::new(doc),
            contour_entry: None,
            face_ends: None,
            face_ends_tool: 0.0,
            contour_open_chain: false,
            contour_full_passes: false,
            contour_outline: Default::default(),
            contour_spring_pass: false,
            between_passes: BetweenPasses::StayDown,
            trace_sketch: Vec::new(),
            face_finish_depth: len(0.0),
            sketch_rows: Default::default(),
            sketch_level: None,
            face_direction: FaceDirection::Automatic,
            face_outline: Vec::new(),
            open_chain_set: false,
            closed_side: None,
            sides: BTreeMap::new(),
            sided: BTreeSet::new(),
            unread_sides: BTreeSet::new(),
            side_set: false,
            chamfer_width: len(small_chamfer(doc)),
            chamfer_width_saved_old: None,
            chamfer_leads: None,
            tip_offset: len(0.5),
            chamfer_profile: EdgeProfile::Chamfer,
            chamfer_cusp: DEFAULT_CHAMFER_CUSP,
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
            speed_up_light_cuts: true,
            both_ways: false,
            note_to_operator: String::new(),
            free_feed: String::new(),
            free_feed_typed: false,
            from_outside: false,
            from_outside_set: false,
            picked_flats: None,
            rest: false,
            rough_rest: true,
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
            // 3D finishing cuts both ways on a new operation (George, 2026-12-09: "when we do
            // 3d stuff we use both ways"); one way stays a choice.
            cut_direction: 2,
            flow_along: 0,
            blend_extension: len(0.0),
            blend_order: 0,
            blend_from: 0,
            blend_turned: false,
            blend_curves: Default::default(),
            cap_holes: false,
            cap_width: len(FINISH_CAP),
            stop_at_part: false,
            past_part: len(0.0),
            cover_undrilled: true,
            // A new 3D Adaptive steps up and finds flats (George, 2026-12-10: "Our 3d adaptive
            // lacks the step up", "I also want it to detect where flats are").
            step_up: true,
            fine_stepdown: len(0.508),
            flats: true,
            corner_to_leave: String::new(),
            new_passes: false,
            spiral: false,
            parallel_angle: "45 deg".into(),
            slope: STEEP_SLOPE.into(),
            blend_band: BLEND_BAND.into(),
            boundary: strategy.first_boundary(),
            boundary_faces: Vec::new(),
            boundary_region: None,
            boundary_by: BoundaryBy::Contact,
            slope_from: "0 deg".into(),
            slope_to: "90 deg".into(),
            shallow_passes: ShallowPasses::Straight,
            limit: Default::default(),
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
            math_in_other_units: Vec::new(),
            unchanged: false,
            drag_grab: None,
            drag_spots: None,
            drag_guides: [None, None],
            text_held: None,
            text_face: None,
            ask_again: None,
            refused: None,
            save_waits: None,
            measured: false,
            measured_for: None,
            note: None,
            plain_note: None,
            all_of_size: Default::default(),
            auto_name: String::new(),
            named_for: None,
            dims: (None, None),
            filled: Filled::default(),
            shop_feeds: Default::default(),
            clear: Default::default(),
            heights_from: Default::default(),
            shop_filled: Default::default(),
            cutting_feed_unseen: false,
            shop_as_saved: false,
            mine: Default::default(),
            speed_base: None,
            exact: Default::default(),
        };
        form.put_speed(doc, SpeedBox::ProbeFeed, DEFAULT_PROBE_FEED);
        form.filled = Filled {
            cap_width: (strategy == StrategyChoice::Adaptive3d).then(|| form.cap_width.clone()),
            axial_offset: Some(form.axial_offset.clone()),
            top: Some(form.top.clone()),
            bottom: Some(form.bottom.clone()),
            clearance: Some(form.clearance.clone()),
            retract: Some(form.retract.clone()),
            engrave_top: Some(form.engrave_top.clone()),
            break_through: Some(form.break_through.clone()),
            // The form's own zeros, so a roughing type's amount takes their place.
            radial_stock: Some(form.radial_stock.clone()),
            axial_stock: Some(form.axial_stock.clone()),
            pitch: Some(form.pitch.clone()),
            rough_passes: Some(form.rough_passes.clone()),
            ..Filled::default()
        };
        let (suited, others) = tools_for(&p, setup, strategy);
        if let Some(tool) = starting_tool(strategy, &suited, &others) {
            form.take_tool(doc, tool);
        }
        form.stands_off(doc, FixtureAvoid::of(p.setup(setup).and_then(|s| s.fixture_avoid), None));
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
        self.bore_finish = d.bore_finish_turns.to_string();
        self.spring_pass = d.spring_pass;
        self.slope = deg(d.steep_angle);
        if self.strategy.is_3d() {
            self.tolerance = len(if self.strategy == StrategyChoice::Adaptive3d { d.rough_tolerance } else { d.finish_tolerance });
        }
        self.radial_passes = d.thread_radial_passes.to_string();
        self.probe_clearance = len(d.probe_clearance);
        self.letter_height = len(d.engrave_height);
        self.depth = len(d.engrave_depth);
        self.engrave_clearance = len(d.engrave_clearance);
        if self.strategy == StrategyChoice::Engrave {
            self.put_speed(doc, SpeedBox::CuttingFeed, d.engrave_feed);
            self.put_speed(doc, SpeedBox::PlungeFeed, d.engrave_plunge);
        }
        self.free_feed_typed = d.free_feed > 0.0;
        if self.free_feed_typed {
            self.put_speed(doc, SpeedBox::FreeFeed, d.free_feed);
        }
        self.shop = Some(d);
        self
    }

    /// The shop's defaults, to say which rows in the More fold differ from them. A saved
    /// operation reads its own values only; this seeds nothing.
    pub(crate) fn with_shop(mut self, shop: Option<ShopDefaults>) -> OperationForm {
        self.shop = shop;
        self
    }

    /// How far above the top the clearance and retract start, mm: the person's own, else the
    /// shop's, else the built-in heights.
    pub(crate) fn above(&self, doc: &Document) -> (f64, f64) {
        self.mine.above(above_for(doc, self.shop.as_ref()))
    }

    /// What the clearance (else the retract) is measured up from: what stands highest there once
    /// the engine said, `None` until then (the toolpath's top).
    pub(crate) fn stands_highest(&self, clearance: bool) -> Option<&solidcraft_engine::schema::manufacture_toolpath::Highest> {
        let c = self.clear.answer().filter(|_| self.strategy.has_passes())?;
        if clearance { c.clearance.as_ref() } else { c.retract.as_ref() }
    }

    /// A new lead's radius as a share of the tool's diameter: the shop's, else a quarter.
    fn lead_share(&self) -> f64 {
        self.shop.as_ref().map_or(0.25, |d| d.lead_radius_of_diameter)
    }

    /// A facing's own ends, sized for the form's tool. None on every new one: the strategy works
    /// them out from the cutter, never typed (George, 2026-12-23: "set by the diameter of the
    /// cutter", "not manually").
    fn own_face_ends(&self, doc: &Document) -> Option<FaceEnds> {
        let ends = self.face_ends?;
        Some(doc.manufacture.tool(&self.tool).map_or(ends, |t| ends.for_another_tool(self.face_ends_tool, t.diameter)))
    }

    /// What a facing's row says: how far the cutter's edge runs past the stock, and the arc.
    fn face_ends_text(&self, doc: &Document) -> Option<String> {
        let d = doc.manufacture.tool(&self.tool)?.diameter;
        let ends = self.own_face_ends(doc).unwrap_or_else(|| FaceEnds::for_tool(d));
        let shown = |mm: f64| length_input::shown(doc, mm);
        let (run, arc) = (ends.extension - 0.5 * d, shown(ends.arc_radius));
        // Saved with less than half the cutter: its edge never gets past the stock.
        Some(if run < 0.0 {
            tr!("ui.cam_op_face_ends_short", run = &shown(-run), arc = &arc).to_string()
        } else {
            tr!("ui.cam_op_face_ends_value", run = &shown(run), arc = &arc).to_string()
        })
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
        form.spots = p.tool(&o.tool).is_some_and(|t| spots(t.kind));

        form.speed_up_light_cuts = o.speed_up_light_cuts;
        form.both_ways = o.both_ways;
        form.note_to_operator = o.note.clone();
        form.stands_off(doc, FixtureAvoid::of(setup.fixture_avoid, o.fixture_avoid));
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
            }
            None => {
                form.kept_kind = Some(o.kind.clone());
                form.work_plane = None;
                form.orientation = 0;
            }
        }
        if form.kept_kind.is_none() {
            crate::manufacture_formula_boxes::show(doc, &mut form, o);
            crate::manufacture_auto::show(&mut form, o);
            form.all_of_size = crate::manufacture_same_size::AllOfSize::saved(o, &form.geometry);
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
            Strategy::Face { passes, ends, finish_depth, direction, outline, boundary } => {
                self.face_outline.clone_from(outline);
                self.boundary = boundary.as_ref().and_then(|b| crate::manufacture_boundary_form::read_saved(doc, self, b)).unwrap_or(0);
                self.face_ends = *ends;
                self.face_finish_depth = len(*finish_depth);
                self.face_direction = *direction;
                self.face_ends_tool = doc.manufacture.tool(&self.tool).map_or(0.0, |t| t.diameter);
                self.read_passes(doc, passes);
            }
            Strategy::Contour2d {
                edges,
                passes,
                side,
                stepovers,
                finish_passes,
                finish_stepover,
                tabs,
                entry,
                open_chain,
                sides,
                spring_pass,
                full_passes,
                silhouette,
            } => {
                crate::manufacture_contour_outline::read(self, silhouette.as_ref());
                self.contour_full_passes = *full_passes;
                self.contour_spring_pass = *spring_pass;
                self.filled.rough_passes = None;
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
                let past = doc.manufacture.tool(&self.tool).and_then(|t| flute_passes(deep, t)).is_some_and(|(n, _)| n > 1);
                if passes.stepdown <= 0.0 || (passes.stepdown >= deep - 1e-6 && !past) {
                    self.stepdown.clear();
                }
            }
            Strategy::Pocket2d { faces, passes, rest } => {
                self.rest = *rest;
                self.geometry = faces.clone();
                self.read_passes(doc, passes);
            }
            Strategy::Adaptive2d { faces, passes, optimal_load, from_outside, heavy_bite, rest, new_passes, corner_to_leave } => {
                self.corner_to_leave = corner_to_leave.map_or_else(String::new, len);
                self.filled.corner_to_leave = None;
                self.geometry = faces.clone();
                self.rest = *rest;
                self.read_passes(doc, passes);
                self.optimal_load = len(*optimal_load);
                self.from_outside = *from_outside;
                self.from_outside_set = true;
                self.heavy_bite = HEAVY_BITES.iter().position(|h| h == heavy_bite).unwrap_or(0);
                self.new_passes = *new_passes;
            }
            Strategy::Bore { holes, internal, passes, pitch, radial_passes, finishing_passes, spring_pass, direction, break_through } => {
                self.geometry = holes.clone();
                self.internal = *internal;
                self.read_passes(doc, passes);
                self.bore_through = break_through.map(len).unwrap_or_default();
                self.bore_pitch = pitch.map(len).unwrap_or_default();
                self.bore_passes = radial_passes.map_or_else(|| tr!("ui.cam_op_bore_passes_all").to_string(), |n| n.to_string());
                self.bore_finish = finishing_passes.to_string();
                self.spring_pass = *spring_pass;
                self.bore_direction = BORE_DIRECTIONS.iter().position(|d| d == direction).unwrap_or(0);
            }
            Strategy::Trace { curves, sketch_curves, passes, axial_offset, chamfer } => {
                self.trace_sketch = sketch_curves.clone();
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
                self.lead_radius = len(leads.map_or(0.0, |l| l.radius));
                self.geometry = edges.clone();
                self.contour_open_chain = *open_chain;
                self.open_chain_set = true;
                self.chamfer_width = len(*width);
                self.chamfer_width_saved_old = (!*past_model).then_some(*width);
                self.tip_offset = len(*tip_offset);
                self.chamfer_profile = *profile;
                self.chamfer_cusp = *cusp;
            }
            Strategy::Drill { holes, cycle, chamfer, tip_through, break_through, through_only, to_stock_bottom, bottom_face, feed_height, top } => {
                self.geometry = holes.clone();
                match top {
                    Some(t) => {
                        (self.top, self.filled.top) = (len(t.z), None);
                        self.heights_from = crate::manufacture_height_from::HeightsFrom::of_drill(doc, t);
                    }
                    None => self.filled.top = Some(self.top.clone()),
                }
                self.drill_feed_height = len(feed_height.unwrap_or(DEFAULT_DRILL_FEED_HEIGHT));
                self.drill_feed_height_unset = feed_height.is_none();
                self.drill_depth = if bottom_face.is_some() { DRILL_TO_FACE } else { usize::from(*to_stock_bottom) };
                self.drill_bottom_face.clone_from(bottom_face);
                self.tip_through = *tip_through;
                self.break_through = len(*break_through);
                // Its point goes by the holes on, but where a person took it off holes gone past.
                (self.by_hole, self.tip_by_hole) = (*through_only, *through_only && (*tip_through || *break_through == 0.0));
                self.filled.break_through = Some(self.break_through.clone())
                    .filter(|_| *through_only && [0.0, solidcraft_engine::doc::manufacture::model::DRILL_BREAK_THROUGH].iter().any(|own| (break_through - own).abs() < 1e-3));
                self.hole_chamfer = chamfer.is_some();
                if chamfer.is_some() {
                    // A saved size stays whatever tool is picked next.
                    self.chamfer_size_filled.clear();
                }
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
                fine_stepdown,
                flats,
                rest,
                new_passes,
                between_passes,
                corner_to_leave,
                past_part,
                cap_openings,
                cover_undrilled,
            } => {
                self.read_cap(doc, *cap_openings);
                self.filled.cap_width = cap_openings.is_none().then(|| self.cap_width.clone());
                self.cover_undrilled = *cover_undrilled;
                self.stop_at_part = past_part.is_some();
                self.past_part = len(past_part.unwrap_or(0.0));
                self.corner_to_leave = corner_to_leave.map_or_else(String::new, len);
                self.filled.corner_to_leave = None;
                self.between_passes = *between_passes;
                self.rough_rest = *rest;
                self.optimal_load = len(*optimal_load);
                self.step_up = fine_stepdown.is_some();
                if let Some(f) = fine_stepdown {
                    self.fine_stepdown = len(*f);
                }
                self.flats = *flats;
                self.new_passes = *new_passes;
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
                cap_openings,
                cover_undrilled,
                boundary_by,
                slope_from,
                slope_to,
            } => {
                self.boundary_by = *boundary_by;
                self.read_slopes(Some(*slope_from), *slope_to);
                self.parallel_angle = format!("{} deg", trim_number(angle.to_degrees()));
                self.read_cap(doc, *cap_openings);
                self.cover_undrilled = *cover_undrilled;
                self.read_3d(doc, faces, passes, *tolerance, boundary, surfaces, Some(*direction));
            }
            Strategy::Flow3d { faces, passes, along, cusp, extension, tolerance, surfaces, direction } => {
                self.blend_extension = len(*extension);
                self.flow_along = FLOW_LINES.iter().position(|l| l == along).unwrap_or(0);
                self.cusp_typed = cusp.is_some();
                if let Some(h) = cusp {
                    self.cusp = len(*h);
                }
                self.read_3d(doc, faces, passes, *tolerance, &Boundary3d::Part, surfaces, Some(*direction));
            }
            Strategy::Blend3d { faces, passes, extension, curves, order, turned, cusp, tolerance, surfaces, direction } => {
                self.blend_turned = *turned;
                self.blend_from = usize::from(curves.is_some());
                self.blend_curves = curves.as_ref().map(|c| [c.start.clone(), c.end.clone()]).unwrap_or_default();
                self.blend_extension = len(*extension);
                self.blend_order = BLEND_ORDERS.iter().position(|o| o == order).unwrap_or(0);
                self.cusp_typed = cusp.is_some();
                if let Some(h) = cusp {
                    self.cusp = len(*h);
                }
                self.read_3d(doc, faces, passes, *tolerance, &Boundary3d::Part, surfaces, Some(*direction));
            }
            Strategy::SteepShallow3d {
                faces,
                passes,
                slope,
                tolerance,
                boundary,
                surfaces,
                direction,
                cap_openings,
                cover_undrilled,
                spiral,
                edge_band,
                boundary_by,
                slope_from,
                slope_to,
                shallow_passes,
                past_part,
                ..
            } => {
                self.stop_at_part = past_part.is_some();
                self.past_part = len(past_part.unwrap_or(0.0));
                self.boundary_by = *boundary_by;
                self.read_slopes(Some(*slope_from), *slope_to);
                self.shallow_passes = *shallow_passes;
                self.slope = format!("{} deg", trim_number(slope.to_degrees()));
                self.blend_band = trim_number(edge_band * 100.0);
                self.spiral = *spiral;
                self.read_cap(doc, *cap_openings);
                self.cover_undrilled = *cover_undrilled;
                self.read_3d(doc, faces, passes, *tolerance, boundary, surfaces, Some(*direction));
            }
            Strategy::Contour3d {
                faces, passes, tolerance, boundary, surfaces, direction, slope, spiral, boundary_by, slope_to, past_part, ..
            } => {
                self.stop_at_part = past_part.is_some();
                self.past_part = len(past_part.unwrap_or(0.0));
                self.boundary_by = *boundary_by;
                self.read_slopes(None, *slope_to);
                self.slope = format!("{} deg", trim_number(slope.to_degrees()));
                self.spiral = *spiral;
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
            Boundary3d::Part => (0, Vec::new(), None),
            Boundary3d::Stock => (1, Vec::new(), None),
            Boundary3d::Faces { faces } => (2, faces.clone(), None),
            Boundary3d::Around => (3, Vec::new(), None),
            Boundary3d::Region { loops } => (4, Vec::new(), Some(loops.clone())),
            made => (crate::manufacture_boundary_form::read_saved(doc, self, made).unwrap_or(0), Vec::new(), None),
        };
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
        // Heights nobody typed go on following what stands highest.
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
        self.overlap = len(p.overlap);
    }

    /// The preset `tool` starts with in this form's setup: never one for another material beside
    /// one that fits.
    fn starting_preset<'t>(&self, doc: &Document, tool: &'t Tool) -> Option<&'t solidcraft_engine::doc::manufacture::model::Preset> {
        let at = solidcraft_engine::cmd::manufacture_feeds::starting_preset(tool, doc.manufacture.setup(&self.setup))?;
        tool.presets.get(at)
    }

    /// Choose `tool`: its id, and its starting preset's speeds and feeds; the stepover and stepdown
    /// follow its diameter (the preset's when it gives them).
    pub(crate) fn take_tool(&mut self, doc: &Document, tool: &Tool) {
        let len = |mm: f64| length_input::shown(doc, mm);
        self.tool = tool.id.clone();
        let preset = self.starting_preset(doc, tool);
        if let Some(p) = preset {
            self.put_speed(doc, SpeedBox::Rpm, p.spindle_rpm);
            self.put_speed(doc, SpeedBox::CuttingFeed, p.cutting_feed);
            self.put_speed(doc, SpeedBox::PlungeFeed, p.plunge_feed);
        }
        self.coolant = COOLANTS.iter().position(|c| *c == tool.coolant).unwrap_or(self.coolant);
        self.cycle_by_tool(doc, tool);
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
            let across = preset.and_then(|p| p.stepover).unwrap_or(d * share);
            // A Face leaves no strip standing under the tool's corner radius.
            let across = if self.strategy == StrategyChoice::Face {
                solidcraft_engine::cmd::manufacture_toolpath::face_stepover(tool, across)
            } else {
                across
            };
            self.stepover = len(across);
            self.stepdown = match (self.strategy, preset.and_then(|p| p.stepdown)) {
                (_, Some(s)) => len(self.within_tool(tool, s)),
                (StrategyChoice::Contour, None) => String::new(),
                (_, None) => len(self.within_tool(tool, start_depth(tool))),
            };
            // A chamfer saved to go straight down goes on doing so with another tool.
            if self.chamfer_leads != Some(None) {
                self.lead_radius = len(d * self.lead_share());
                self.filled.lead_radius = Some(self.lead_radius.clone());
            }
            self.optimal_load = len(preset.and_then(|p| p.stepover).unwrap_or(d * ADAPTIVE_LOAD));
        }
        // The tool's own values, until the shop's table answers for it.
        self.shop_filled = ShopField::ALL.map(|f| Some(self.shop_text(f).clone()));
        self.shop_feeds = Default::default();
        self.shop_as_saved = false;
        self.speed_base = None;
    }

    /// The form's tool was `was` and is `now`: a box still at what the tool gave it follows, one the
    /// person or the toolpath gave another value stays.
    pub(crate) fn follow_tool(&mut self, doc: &Document, was: &Tool, now: &Tool) {
        let given = |tool: &Tool| {
            let mut form = self.clone();
            form.take_tool(doc, tool);
            form
        };
        let (was, given) = (given(was), given(now));
        let speeds = [SpeedBox::Rpm, SpeedBox::CuttingFeed, SpeedBox::PlungeFeed];
        let preset = self.starting_preset(doc, now).map(|p| [p.spindle_rpm, p.cutting_feed, p.plunge_feed]);
        let held = [
            (&self.spindle_rpm, &was.spindle_rpm, &given.spindle_rpm),
            (&self.cutting_feed, &was.cutting_feed, &given.cutting_feed),
            (&self.plunge_feed, &was.plunge_feed, &given.plunge_feed),
        ]
        .map(|(mine, was, now)| mine == was && was != now);
        for (follows, (at, value)) in held.into_iter().zip(speeds.into_iter().zip(preset.into_iter().flatten())) {
            if follows {
                self.put_speed(doc, at, value);
            }
        }
        let ours = crate::manufacture_auto::names(self);
        for (mine, was, now) in [
            (&mut self.stepover, was.stepover, given.stepover),
            (&mut self.stepdown, was.stepdown, given.stepdown),
            (&mut self.lead_radius, was.lead_radius, given.lead_radius),
            (&mut self.optimal_load, was.optimal_load, given.optimal_load),
        ] {
            if *mine == was {
                *mine = now;
            }
        }
        crate::manufacture_auto::still_follow(self, &ours);
        if self.coolant == was.coolant {
            self.coolant = given.coolant;
        }
    }

    /// After a new toolpath's type is picked: its first type (`first`) starts on a tool as if its
    /// form had opened on it. Changed later, the tool stays unless the new type can't start on it.
    pub(crate) fn tool_for_type(&mut self, doc: &Document, program: &Value, first: bool) {
        let p = program_of(program);
        let stays = |t: &Tool| !first && self.strategy.starts_on(t);
        let tool = p.tool(&self.tool);
        if self.editing.is_some() || tool.is_some_and(stays) {
            return;
        }
        (self.tool_to_start, self.tool_early) = (true, false);
        if tool.is_none() {
            return;
        }
        let (suited, others) = tools_for(&p, &self.setup, self.strategy);
        match starting_tool(self.strategy, &suited, &others) {
            Some(tool) if tool.id == self.tool => {}
            Some(tool) => self.take_tool(doc, tool),
            // What the form filled in from the tool goes with it.
            None => {
                self.tool.clear();
                for text in [&mut self.spindle_rpm, &mut self.cutting_feed, &mut self.plunge_feed] {
                    text.clear();
                }
                for (text, last) in [(&mut self.hole_from, &mut self.filled.hole_from), (&mut self.hole_to, &mut self.filled.hole_to)] {
                    if last.as_ref() == Some(&*text) {
                        text.clear();
                        *last = Some(String::new());
                    }
                }
            }
        }
    }

    /// The cycle of the tool just picked: a tap taps, since under any other cycle it is pulled out of
    /// its thread without turning back, and chamfers no hole. Any other tool after a tap drills; a
    /// cycle picked for it stays. A reamer or a boring bar feeds back out: the drill cycle pulls it
    /// through the finished hole at rapid. A tool that only starts or chamfers holes gets its depth
    /// from its point, by the chamfer it leaves: the hole's bottom is no depth for it.
    fn cycle_by_tool(&mut self, doc: &Document, tool: &Tool) {
        if self.strategy != StrategyChoice::Drill {
            return;
        }
        let now = CYCLES.get(self.cycle).copied().unwrap_or("drill");
        let its = match tool.kind {
            ToolKind::Tap => "tap",
            ToolKind::Reamer | ToolKind::BoringBar => "bore",
            _ if now == "tap" || self.bores_by_tool && now == "bore" => "drill",
            _ => now,
        };
        self.bores_by_tool = its == "bore" && (self.bores_by_tool || now != "bore");
        self.set_cycle(its);
        if starts_holes(tool.kind) {
            self.chamfer_by_tool |= !self.hole_chamfer;
            self.hole_chamfer = true;
        } else if std::mem::take(&mut self.chamfer_by_tool) || tool.kind == ToolKind::Tap {
            self.hole_chamfer = false;
        }
        // A size nobody typed: a spot only breaks the edge of the hole drilled after it.
        self.spots = spots(tool.kind);
        if self.hole_chamfer_by == 0 && self.hole_chamfer_size == self.chamfer_size_filled {
            let size = if self.spots { spot_edge(doc) } else { small_chamfer(doc) };
            self.hole_chamfer_size = length_input::shown(doc, size);
            self.chamfer_size_filled.clone_from(&self.hole_chamfer_size);
        }
    }

    /// Whether the hole chamfer's width is the edge a spot drill breaks: its own row and default.
    pub(crate) fn breaks_edge(&self) -> bool {
        self.spots && self.hole_chamfer && self.hole_chamfer_by == 0
    }

    /// Put a tap that was saved on another cycle on its own.
    fn tap_it(&mut self) {
        self.set_cycle("tap");
        (self.hole_chamfer, self.chamfer_by_tool) = (false, false);
    }

    fn set_cycle(&mut self, cycle: &str) {
        self.cycle = CYCLES.iter().position(|c| *c == cycle).unwrap_or(0);
    }

    /// What a drilling does with a tool that is not for it, said under its cycle: picked by mistake,
    /// a mill plunges down every hole, and a spot drill goes to its bottom. A toolpath saved with a
    /// tap on another cycle keeps it until somebody says otherwise, so it is said here too.
    pub(crate) fn not_a_drill(&self, doc: &Document) -> Option<NotADrill> {
        if self.strategy != StrategyChoice::Drill || self.kept_kind.is_some() {
            return None;
        }
        let tool = doc.manufacture.tool(&self.tool)?;
        match tool.kind {
            ToolKind::Tap => (self.hole_chamfer || CYCLES.get(self.cycle) != Some(&"tap")).then_some(NotADrill::Tap),
            ToolKind::ThreadMill => Some(NotADrill::ThreadMill),
            _ if self.hole_chamfer => tool.tip_angle.is_none().then_some(NotADrill::NoPoint),
            kind if starts_holes(kind) => {
                // A minus here stops it short of the bottom: a depth somebody gave it.
                let short = self.eval(doc, &self.break_through, ValueKind::Length).is_ok_and(|mm| mm < 0.0);
                (!short).then_some(NotADrill::StartsHoles)
            }
            ToolKind::FlatEndMill | ToolKind::BullNoseEndMill => Some(NotADrill::EndMill),
            ToolKind::BallEndMill
            | ToolKind::FaceMill
            | ToolKind::SlotMill
            | ToolKind::LollipopMill
            | ToolKind::TaperedMill
            | ToolKind::DovetailMill => Some(NotADrill::Mill),
            _ => None,
        }
    }

    /// Show the feed when not cutting that the cutting feed works out to, unless one was typed.
    fn follow_cutting_feed(&mut self, doc: &Document) {
        if !self.free_feed_typed
            && let Ok(cutting) = self.read_speed(doc, SpeedBox::CuttingFeed)
            && cutting.is_finite()
        {
            self.put_speed(doc, SpeedBox::FreeFeed, solidcraft_engine::cmd::manufacture_toolpath::link_feed(cutting));
        }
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
            _ => self.eval(doc, text, kind),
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
        self.eval(doc, &self.spindle_rpm, ValueKind::Unitless).ok().filter(|v| v.is_finite() && *v > 0.0)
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
            ShopField::Rpm => self.eval(doc, text, ValueKind::Unitless).ok(),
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
        let preset = doc.manufacture.tool(&self.tool).and_then(|t| self.starting_preset(doc, t));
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

    /// A new operation's name, the shop's way (George, 2026-12-06): the tool's code and what the
    /// operation does, `EM .5 Face`, then `EM .5 Face 1`, `2`... when the setup already has one.
    /// Made again when the tool or type changes, as long as the name box still holds the name made
    /// last (or nothing); a name typed in is never replaced. An operation being edited follows the
    /// same rule when its saved name is one the form made (George, 2026-12-08).
    pub(crate) fn name_by_default(&mut self, doc: &Document, program: &Value) {
        let stage = stage_word(self.strategy, self.leaves_stock(doc));
        let key = (self.tool.clone(), self.strategy, stage, self.dims.1.clone());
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
        let name = default_name(doc, p.tool(&self.tool), self.strategy, self.dims.1.as_deref(), stage, &taken);
        self.name = name.clone();
        self.auto_name = name;
    }

    /// Read which of the print's dims the picks are on, for the name; again when either changes.
    pub(crate) fn read_dims(&mut self, session: &solidcraft_engine::Session) {
        if self.dims.0.as_ref().is_some_and(|(at, picks)| *at == session.revision && *picks == self.geometry) {
            return;
        }
        self.dims.0 = Some((session.revision, self.geometry.clone()));
        let job = &session.doc.manufacture;
        let up = job.setup(&self.setup).map_or([0.0, 0.0, 1.0], |s| s.wcs.z_axis);
        self.dims.1 = session.world_state().ok().and_then(|st| crate::manufacture_dim_names::numbers(job, &st, up, &self.geometry));
    }

    /// Fill the boxes that would otherwise open blank from what drives them, every frame (George,
    /// 2026-12-17): a contour's stepdown is the full depth (one pass) unless the tool gives one, a
    /// bore's pitch 10% of the tool, and the hole size range the tool's diameter. A box the
    /// person typed in stays; one still holding the driven value follows its source.
    pub(crate) fn drive_defaults(&mut self, doc: &Document) {
        self.follow_values(doc, false);
    }

    /// Whether a Bore goes past the end of its through holes: a boss has no far side, and a bottom
    /// somebody set is where it stops.
    pub(crate) fn bores_past_the_end(&self) -> bool {
        self.internal && self.filled.bottom.as_ref() == Some(&self.bottom)
    }

    /// Every box that follows a source, with what it holds and what the form last put in it.
    fn boxes_that_follow(&mut self) -> [(&String, &mut Option<String>); 28] {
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
            (&self.bore_through, &mut f.bore_through),
            (&self.hole_from, &mut f.hole_from),
            (&self.hole_to, &mut f.hole_to),
            (&self.radial_stock, &mut f.radial_stock),
            (&self.axial_stock, &mut f.axial_stock),
            (&self.pitch, &mut f.pitch),
            (&self.major, &mut f.major),
            (&self.thread_depth, &mut f.thread_depth),
            (&self.thread_top, &mut f.thread_top),
            (&self.thread_bottom, &mut f.thread_bottom),
            (&self.teeth_per_step, &mut f.teeth_per_step),
            (&self.rough_passes, &mut f.rough_passes),
            (&self.axial_offset, &mut f.axial_offset),
            (&self.limit.offset, &mut f.limit_offset),
            (&self.corner_to_leave, &mut f.corner_to_leave),
            (&self.cap_width, &mut f.cap_width),
            (&self.lead_radius, &mut f.lead_radius),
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
        // A roughing operation leaves stock for the one that finishes; changed to another type, its
        // own amount goes with it. A typed amount stays, 0 too, and so does a saved one that was.
        let leaves = if self.strategy.roughs() { diameter.map_or(0.0, rough_leaves) } else { 0.0 };
        drive(&mut self.radial_stock, &mut self.filled.radial_stock, shown(leaves), typing);
        drive(&mut self.axial_stock, &mut self.filled.axial_stock, shown(leaves), typing);
        crate::manufacture_boundary_form::follow_offset(doc, self, typing);
        self.take_clear(doc, typing);
        if let Some(top) = self.top_by_stock(doc) {
            drive(&mut self.top, &mut self.filled.top, shown(top), typing);
        } else if matches!(self.strategy, StrategyChoice::Pocket | StrategyChoice::Adaptive | StrategyChoice::Bore)
            && let Some(t) = &self.measured_top
        {
            // The picks no longer say where the stock stands.
            drive(&mut self.top, &mut self.filled.top, t.clone(), typing);
        }
        if self.strategy == StrategyChoice::Contour {
            let top = self.eval(doc, &self.top, ValueKind::Length);
            let bottom = self.eval(doc, &self.bottom, ValueKind::Length);
            if let (Ok(t), Ok(b)) = (top, bottom) {
                let each = self.contour_passes(doc).map_or((t - b).max(0.0), |(_, each)| each);
                drive(&mut self.stepdown, &mut self.filled.stepdown, shown(each), typing);
            }
            if let Some(count) = self.passes_for_the_stock(doc) {
                drive(&mut self.rough_passes, &mut self.filled.rough_passes, count.to_string(), typing);
            }
        }
        if self.strategy == StrategyChoice::ThreadMill {
            self.follow_thread(doc, typing);
        }
        if self.strategy == StrategyChoice::Trace && !self.mine.holds(Own::BelowLine) {
            // A chamfer's own width says how deep the tip goes.
            let marks = !self.trace_sketch.is_empty() && !self.trace_chamfer;
            drive(&mut self.axial_offset, &mut self.filled.axial_offset, shown(if marks { MARKING_DEPTH } else { 0.0 }), typing);
        }
        // Cleared and left, a height goes back to what the picks, the part and the stock give.
        if let Some(level) = self.trace_level(doc) {
            drive(&mut self.bottom, &mut self.filled.bottom, shown(level), typing);
        } else if let Some(b) = &self.bottoms {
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
        if matches!(self.strategy, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d) {
            let own = doc.manufacture.tool(&self.tool).map_or(0.0, Tool::round_end);
            drive(&mut self.corner_to_leave, &mut self.filled.corner_to_leave, shown(own), typing);
        }
        let Some(d) = diameter else { return };
        if self.strategy == StrategyChoice::Adaptive3d {
            drive(&mut self.cap_width, &mut self.filled.cap_width, shown(d * CAP_TOOLS), typing);
        }
        if self.strategy == StrategyChoice::Bore {
            drive(&mut self.bore_pitch, &mut self.filled.bore_pitch, shown(d * BORE_PITCH_SHARE), typing);
            if let Some(tool) = doc.manufacture.tool(&self.tool) {
                drive(&mut self.bore_through, &mut self.filled.bore_through, shown(tool.bore_break_through()), typing);
            }
        }
        if self.by_hole
            && !self.mine.holds(Own::BreakThrough)
            && let Some(past) = self.goes_past(doc)
        {
            drive(&mut self.break_through, &mut self.filled.break_through, shown(past), typing);
        }
        if self.strategy.geometry() == Geometry::Holes {
            // A tap's holes are its tap drill's size.
            let taps = doc.manufacture.tool(&self.tool).filter(|t| t.kind == ToolKind::Tap && self.strategy == StrategyChoice::Drill);
            let (least, most) = taps.and_then(tap_holes::tap_drill_range).map_or((d, None), |(least, most)| (least, Some(most)));
            drive(&mut self.hole_from, &mut self.filled.hole_from, limit_text(doc, least, most.is_some()), typing);
            // A drill's holes are its own size; what is bored or thread milled is wider than the
            // tool, by any amount.
            let widest = self.widest_hole.filter(|(of, _)| *of == (self.strategy, self.internal)).map_or(d, |(_, [_, most])| most.max(d));
            drive(&mut self.hole_to, &mut self.filled.hole_to, limit_text(doc, most.unwrap_or(widest), most.is_some()), typing);
        }
        if self.strategy == StrategyChoice::Chamfer
            && let Some([least, most]) = self.widest_hole.filter(|(of, _)| of.0 == self.strategy).and_then(|(_, all)| chamfer_holes::range(doc, all))
        {
            // From the part's smallest hole to its widest: the tool's own size says nothing of them.
            drive(&mut self.hole_from, &mut self.filled.hole_from, least, typing);
            drive(&mut self.hole_to, &mut self.filled.hole_to, most, typing);
        }
        self.follow_groups(doc);
    }

    /// The height (mm) a trace's sketch picks lie at, or a picked edge's under them. A sketch over
    /// the top marks the top.
    fn trace_level(&self, doc: &Document) -> Option<f64> {
        let level = self.sketch_level.filter(|_| self.strategy == StrategyChoice::Trace)?;
        let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let edge = self.bottoms.as_ref().filter(|_| !self.geometry.is_empty()).and_then(|b| at(&b.deepest));
        let low = edge.map_or(level, |e| e.min(level));
        Some(at(&self.top).map_or(low, |top| low.min(top)))
    }

    /// The even passes a contour left alone goes down in where its tool's flutes are shorter than
    /// the cut: how many, and how deep each (mm). `None` where one pass does it.
    pub(crate) fn contour_passes(&self, doc: &Document) -> Option<(usize, f64)> {
        let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let deep = at(&self.top)? - at(&self.bottom)? - at(&self.axial_stock).unwrap_or(0.0);
        flute_passes(deep, doc.manufacture.tool(&self.tool)?).filter(|(n, _)| *n > 1)
    }

    /// How many roughing passes take off the stock beside a contour's edges: 1 where that can't be
    /// told. `None` while the picks are read, or a box it goes by is half typed: the count stays.
    fn passes_for_the_stock(&self, doc: &Document) -> Option<u32> {
        if self.geometry.is_empty() {
            return Some(1);
        }
        let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let read = self.tool_fit.read.as_ref()?;
        let finishes = self.finish_passes.trim().parse::<u32>().ok()?;
        let each = if finishes > 0 { at(&self.finish_stepover)? } else { 0.0 };
        let left = at(&self.radial_stock)? + f64::from(finishes) * each;
        let radius = doc.manufacture.tool(&self.tool)?.diameter / 2.0;
        let stepover = at(&self.stepover)?;
        Some(
            read.stock_beside
                .and_then(|beside| solidcraft_engine::cmd::manufacture_toolpath::rough_passes(beside, left, stepover, radius))
                .unwrap_or(1),
        )
    }

    /// The line under a contour's own stepdown where the cut takes several passes: how deep each
    /// goes, and that they leave no rib where none is past the flutes less the corner. A corner over
    /// half the flutes (a ball) can leave one at these depths too, so there it isn't said.
    pub(crate) fn contour_passes_said(&self, doc: &Document) -> Option<String> {
        let (count, deep) = self.contour_passes(doc).filter(|_| self.stepdown_left_alone())?;
        let tool = doc.manufacture.tool(&self.tool)?;
        let (count, depth) = (count.to_string(), length_input::shown(doc, deep));
        Some(if tool.stepdown_cutting_foot().is_some_and(|most| deep <= most + FLUTE_SLACK) {
            tr!("ui.cam_op_flute_passes_corner", count = &count, depth = &depth).to_string()
        } else {
            tr!("ui.cam_op_flute_passes", count = &count, depth = &depth, flutes = &length_input::shown(doc, tool.flute_length)).to_string()
        })
    }

    /// How the note is written: as a warning, unless it only says what was done.
    pub(crate) fn note_tone(&self) -> ui_kit::StatusTone {
        if self.note.is_some() && self.note == self.plain_note { ui_kit::StatusTone::Dim } else { ui_kit::StatusTone::Warning }
    }

    /// What to check when a contour's top and bottom are the same height: it is made, but cuts no depth.
    pub(crate) fn no_depth(&self, doc: &Document) -> Option<&'static str> {
        let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let flat = self.strategy == StrategyChoice::Contour && !self.nothing_picked() && (at(&self.top)? - at(&self.bottom)?).abs() < 1e-6;
        flat.then(|| tr!("ui.cam_op_no_depth"))
    }

    /// What a contour's bottom does to a higher floor beside one of the picked edges: a chain along
    /// the foot of a wall goes down to its lowest edge, and where the floor steps up it cuts into it.
    pub(crate) fn cuts_into_floor(&self, doc: &Document) -> Option<String> {
        let floor = self.higher_floor.filter(|_| self.strategy == StrategyChoice::Contour)?;
        let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let deep = floor - at(&self.bottom)? - at(&self.axial_stock).unwrap_or(0.0);
        (deep > 1e-3).then(|| tr!("ui.cam_op_cuts_higher_floor", depth = &length_input::shown(doc, deep)).to_string())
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
        let ours = self.shop_filled.get(at)?.as_ref() == Some(&self.stepdown) || self.mine.holds(Own::Stepdown);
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
        self.trace_sketch.clear();
        self.picked_flats = None;
        self.walls.clear();
        self.diameters.clear();
        self.note = None;
    }

    /// Whether the operation leaves stock to take off later: a radial or axial stock to leave
    /// above zero (a box that doesn't read counts as none).
    fn leaves_stock(&self, doc: &Document) -> bool {
        [&self.radial_stock, &self.axial_stock].iter().any(|t| self.eval(doc, t, ValueKind::Length).is_ok_and(|v| v > 1e-9))
    }

    /// Change the operation's type in place, keeping what still applies: the tool and its
    /// speeds, every height and pass typed, and the picked geometry when the new type takes the
    /// same kind (2D Contour, Slot and 2D Chamfer all take edges). Engraving has its own feeds,
    /// so going to or from it takes `tool`'s (or the engraving defaults) again.
    pub(crate) fn switch_strategy(&mut self, doc: &Document, tool: Option<&Tool>, choice: StrategyChoice) {
        if choice == self.strategy {
            return;
        }
        crate::manufacture_contour_outline::off(self);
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
        // An adaptive's cut both ways and an open contour's are two boxes: neither says the other.
        if Own::BothWays.applies(was) != Own::BothWays.applies(choice) {
            self.both_ways = false;
        }
        if let Some(tool) = tool {
            self.cycle_by_tool(doc, tool);
        }
        self.shop_as_saved = false;
        self.note = None;
        // Into a new contour: the tool's stepdown, else one pass; out of one, the other types'
        // default back (George, 2026-12-07). The ramp box is left as the programmer set it.
        if self.editing.is_none() && (choice == StrategyChoice::Contour) != (was == StrategyChoice::Contour) {
            let preset = tool.and_then(|t| self.starting_preset(doc, t)).and_then(|p| p.stepdown);
            self.stepdown = match (choice, preset, tool) {
                (_, Some(s), Some(t)) => length_input::shown(doc, self.within_tool(t, s)),
                (StrategyChoice::Contour, None, _) => String::new(),
                (_, None, Some(t)) if t.diameter > 0.0 => length_input::shown(doc, self.within_tool(t, start_depth(t))),
                _ => self.stepdown.clone(),
            };
            ours[3] = true;
        } else if ours[3]
            && (choice == StrategyChoice::Adaptive3d) != (was == StrategyChoice::Adaptive3d)
            && choice != StrategyChoice::Contour
            && let Some(t) = tool.filter(|t| t.diameter > 0.0)
        {
            // The tool's own depth, which the table's never replaces, or the starting one where neither
            // has one, held for the new type.
            let own = self.starting_preset(doc, t).and_then(|p| p.stepdown).unwrap_or_else(|| start_depth(t));
            self.stepdown = length_input::shown(doc, self.within_tool(t, own));
        }
        self.pick_into = PickInto::Geometry;
        // A boundary nobody changed is the new type's own.
        // So is one that a Face hasn't, or that only a Face has: its whole stock and its picked faces.
        let of_face = [was, choice].contains(&StrategyChoice::Face) && !crate::manufacture_boundary_form::drawn_by_picks(self.boundary);
        if of_face || self.boundary == was.first_boundary() {
            self.boundary = choice.first_boundary();
        }
        if choice == StrategyChoice::Adaptive3d && self.cap_width == length_input::shown(doc, FINISH_CAP) {
            self.filled.cap_width = Some(self.cap_width.clone());
        } else if was == StrategyChoice::Adaptive3d && self.filled.cap_width.take().as_deref() == Some(self.cap_width.as_str()) {
            self.cap_width = length_input::shown(doc, FINISH_CAP);
        }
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
            // A size is measured on the part's own walls, never on the stock or a fixture.
            self.probe_on = Default::default();
            if !PROBE_KINDS.get(self.probe_kind).is_some_and(|k| k.measures_size()) {
                self.probe_kind = SIZE_KIND;
            }
        }
        if (choice == StrategyChoice::Engrave) != (was == StrategyChoice::Engrave) {
            match (choice, tool.and_then(|t| self.starting_preset(doc, t))) {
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
            match tool.and_then(|t| self.starting_preset(doc, t)) {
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

    /// The height of the picks when the lowest of them is the top of the part: what is cut is the
    /// stock over and round them. Both answers bound the part from above, so either will do.
    fn picks_part_top(&self) -> Option<f64> {
        let flats = self.picked_flats.filter(|_| !self.geometry.is_empty())?;
        let tops = [flats.part_top, self.clear.answer().and_then(|c| c.part_top)];
        tops.iter().flatten().any(|t| (t - flats.lowest).abs() <= SAME_LEVEL).then_some(flats.lowest)
    }

    /// Where a pocket or 2D adaptive on the part's top starts: the top of the stock as it stands
    /// at the operation where that is known, else the raw stock's.
    fn stock_over_picks(&self) -> Option<f64> {
        if !matches!(self.strategy, StrategyChoice::Pocket | StrategyChoice::Adaptive) {
            return None;
        }
        let picked = self.picks_part_top()?;
        let stock = self.clear.answer().and_then(|c| c.stock_top).or(self.picked_flats.and_then(|f| f.stock_top))?;
        Some(stock.max(picked))
    }

    /// Where a pocket or 2D adaptive starts whose picks lie under the part's top, once a toolpath before
    /// it took the stock down there: at that stock, not at the top of a boss beside it. Only where one
    /// pass of the tool's flutes reaches as high as it would have started, so nothing left on a wall is
    /// met by the shank.
    fn stock_in_picks(&self, doc: &Document) -> Option<f64> {
        if !self.starts_in_picks() {
            return None;
        }
        let answer = self.clear.answer()?;
        let (inside, part) = (answer.picked_top?, answer.part_top?);
        let flutes = doc.manufacture.tool(&self.tool)?.flute_length;
        let lowest = self.picked_lowest?;
        (inside > lowest + SAME_LEVEL && inside < part - SAME_LEVEL && part - lowest <= flutes).then_some(inside)
    }

    /// Where a bore starts: [`BORE_ABOVE`] over the highest of the picked holes or bosses, or over the
    /// stock still standing there, so it neither turns down through air nor dives into metal.
    fn bore_top(&self) -> Option<f64> {
        let bores = self.strategy == StrategyChoice::Bore && !self.geometry.is_empty();
        bores.then(|| self.clear.answer()?.picked_top).flatten().map(|top| top + BORE_ABOVE)
    }

    /// Where a drill starts until somebody sets it: the highest of the picked holes, or the stock still
    /// standing over them. The holes' own tops until that is read.
    fn drill_top_filled(&self) -> Option<f64> {
        if self.strategy != StrategyChoice::Drill || self.geometry.is_empty() {
            return None;
        }
        let holes = || self.walls.iter().map(|[top, ..]| *top).reduce(f64::max);
        self.clear.answer().and_then(|c| c.picked_top).or_else(holes)
    }

    /// The start somebody set for a drill's holes; `None` while the form fills it in: each hole then
    /// starts from its own top, or over the stock there.
    fn drill_top(&self, doc: &Document) -> Result<Option<solidcraft_engine::doc::manufacture::model::DrillTop>, String> {
        let chosen = self.heights_from.chosen(Height::Top);
        if !chosen && (Height::Top.is_filled(self) || self.top.trim().is_empty()) {
            return Ok(None);
        }
        let z = self.eval(doc, &self.top, ValueKind::Length);
        let z = z.map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_top"), reason = &e.to_string()).to_string())?;
        let refs = crate::manufacture_height_from::refs(doc, self, [z; 4], [false; 4]).filter(|_| chosen);
        Ok(Some(solidcraft_engine::doc::manufacture::model::DrillTop { z, from: refs.map(|r| Box::new(r.top)) }))
    }

    /// Whether [`Self::stock_in_picks`] may say where it starts, once it is read.
    fn starts_in_picks(&self) -> bool {
        matches!(self.strategy, StrategyChoice::Pocket | StrategyChoice::Adaptive | StrategyChoice::Bore) && !self.geometry.is_empty()
    }

    /// Where a face or a 3D toolpath starts on stock with no size of its own (a body, or what
    /// another setup left): the top of that stock as it stands at the toolpath, so no first pass
    /// goes in under stock nobody was told of.
    fn unsized_stock_top(&self, doc: &Document) -> Option<f64> {
        self.on_unsized_stock(doc).then(|| self.clear.answer().and_then(|c| c.stock_top)).flatten()
    }

    /// Whether the Top box waits for [`Self::unsized_stock_top`].
    fn on_unsized_stock(&self, doc: &Document) -> bool {
        (self.strategy == StrategyChoice::Face || self.strategy.is_3d()) && doc.manufacture.setup(&self.setup).and_then(stock_z).is_none()
    }

    /// The Top box where the stock decides it.
    fn top_by_stock(&self, doc: &Document) -> Option<f64> {
        self.stock_over_picks().or_else(|| self.bore_top()).or_else(|| self.drill_top_filled()).or_else(|| self.stock_in_picks(doc)).or_else(|| self.unsized_stock_top(doc))
    }

    /// Whether the drill's point goes out through the bottom of every picked hole without meeting
    /// the part, so the full diameter can go all the way down: a through hole, one that opens into
    /// a countersink below included (a drill stopped where the countersink starts leaves the hole
    /// closed). Where each hole goes past its own end, one of them is enough. Never for a hole chamfer,
    /// whose depth is the chamfer's, or a tap.
    pub(crate) fn point_clears(&self, doc: &Document) -> bool {
        self.open_past_point(doc).is_some_and(|(open, of)| open == of && of > 0 || self.by_hole && self.drill_depth != DRILL_TO_FACE && open > 0)
    }

    /// How far past the end of the holes a drill goes when nobody typed it, mm: the shop's .050 in
    /// where any of them goes through, else 0. `None` while the holes are being read.
    pub(crate) fn goes_past(&self, doc: &Document) -> Option<f64> {
        let drills = doc.manufacture.tool(&self.tool).is_some_and(|t| t.kind == ToolKind::Drill)
            && self.strategy == StrategyChoice::Drill
            && !self.hole_chamfer
            && self.drill_depth != DRILL_TO_FACE
            && CYCLES.get(self.cycle) != Some(&"tap");
        if drills && self.holes_unread() {
            return None;
        }
        Some(if drills && self.point_clears(doc) { solidcraft_engine::doc::manufacture::model::DRILL_BREAK_THROUGH } else { 0.0 })
    }

    /// Whether what is under the holes of a saved drilling is still to be read: it stays as saved.
    pub(crate) fn holes_unread(&self) -> bool {
        self.open_under.job.is_some() || self.editing.is_some() && self.open_under.read.is_none()
    }

    /// Whether only the holes open below are gone past, as [`Strategy::Drill`]'s `through_only`:
    /// not where a depth past the bottom was asked for on blind ones.
    fn through_only(&self, doc: &Document) -> bool {
        let asked = self.tip_through || self.filled.break_through.as_deref() != Some(self.break_through.as_str());
        let any = self.open_past_point(doc).is_some_and(|(open, _)| open > 0);
        let drills = !self.hole_chamfer && self.drill_depth != DRILL_TO_FACE && CYCLES.get(self.cycle) != Some(&"tap");
        self.by_hole && drills && (any || self.holes_unread() || !asked)
    }

    /// How many of the picked holes the drill's point can go out through the bottom of, and of how
    /// many. `None` where there is no such going through, or the holes aren't read yet.
    fn open_past_point(&self, doc: &Document) -> Option<(usize, usize)> {
        if self.strategy != StrategyChoice::Drill || self.hole_chamfer || CYCLES.get(self.cycle) == Some(&"tap") {
            return None;
        }
        let t = doc.manufacture.tool(&self.tool)?;
        let usual = (t.kind == ToolKind::Drill).then(|| solidcraft_engine::doc::manufacture::model::DRILL_USUAL_POINT.to_radians());
        let half = t.tip_angle.or(usual).filter(|a| *a > 1e-3 && *a <= std::f64::consts::PI)? / 2.0;
        let point = t.diameter / 2.0 / cad_geom::det::DetMath::det_tan(half);
        let under = self.open_under.read.as_ref().filter(|_| point > 1e-6)?;
        Some((under.iter().filter(|open| **open >= point).count(), under.len()))
    }

    /// Whether a 2D adaptive clears round the picks from outside the stock: as ticked or saved,
    /// else when the picks are the part's top and the cut goes below it. Stock given as a body or
    /// carried from another setup has no outline to come in from, so it is never ticked by itself.
    pub(crate) fn clears_outside(&self, doc: &Document) -> bool {
        if self.from_outside_set {
            return self.from_outside;
        }
        // One changed in Design still has the outline of its box.
        let sized = || doc.manufacture.setup(&self.setup).is_some_and(|s| stock_z(s).is_some() || s.stock_typed.is_some());
        let below = |top: f64| {
            let at = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
            at(&self.bottom).zip(at(&self.axial_stock)).is_some_and(|(b, left)| floor_over(top, b + left.max(0.0)))
        };
        self.strategy == StrategyChoice::Adaptive && self.picks_part_top().is_some_and(below) && sized()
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
    /// geometry: the top of the part (the stock's for Face, and for a pocket or 2D adaptive on the
    /// part's top, which would have nothing to cut), the floor or lowest edge for the
    /// bottom. A height the person typed is kept.
    pub(crate) fn take_heights(&mut self, doc: &Document, measure: &Value) {
        let len = |mm: f64| length_input::shown(doc, mm);
        let z = |key: &str| measure.get(key).and_then(Value::as_f64);
        self.picked_flats = PickedFlats::of(measure);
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
            StrategyChoice::Face => (z("stock_top").or(self.unsized_stock_top(doc)).or(z("part_top")), z("part_top")),
            // 3D: from the stock's top down to the lowest picked face, else the part's bottom
            // (never left at 0 for stock given as a body; George, 2026-12-07), else the stock's.
            _ if self.bottom_under_picks() && lowest.is_some() => {
                // As low as the tip has to go to touch all of them, but not out of the stock.
                let tips = items.iter().filter_map(|i| i.get("tip_low").and_then(Value::as_f64)).chain(lowest).reduce(f64::min);
                let under = z("stock_bottom").into_iter().chain(z("part_bottom")).chain(lowest).reduce(f64::min);
                (z("stock_top").or(self.unsized_stock_top(doc)).or(z("part_top")), tips.zip(under).map(|(tip, under)| tip.max(under)))
            }
            s if s.is_3d() => (z("stock_top").or(self.unsized_stock_top(doc)).or(z("part_top")), lowest.or(z("part_bottom")).or(z("stock_bottom"))),
            // Round the whole part it goes down to the part's bottom.
            StrategyChoice::Contour if crate::manufacture_contour_outline::on(self) && lowest.is_none() => {
                (self.stock_over_picks().or(z("part_top")), z("part_bottom"))
            }
            // Otherwise to the lowest point of what is picked. Picked by the edges its walls hang from
            // on the part's top, as a click from straight above does, or by the flat face there, a
            // contour goes down to their foot; at the picks themselves it would cut nothing.
            StrategyChoice::Contour if lowest.zip(z("part_top")).is_some_and(|(low, top)| low >= top - 1e-6) => {
                (self.stock_over_picks().or(z("part_top")), self.walls_foot.or(lowest))
            }
            _ => (self.stock_over_picks().or(z("part_top")), lowest),
        };
        self.measured_top = top.map(len);
        self.picked_lowest = lowest;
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

    /// Whether the picks or Tip through the bottom still wait for the holes to be read
    /// ([`drop_covered`], [`refresh_under`]).
    fn looking_under(&self) -> bool {
        let tip = self.open_under.job.is_some() && self.by_hole;
        self.strategy == StrategyChoice::Drill && (tip || self.auto_holes && self.under_metal.job.is_some())
    }

    /// Whether the bottom is as low as the tool's tip goes to finish the whole of the picked faces.
    fn bottom_under_picks(&self) -> bool {
        matches!(self.strategy, StrategyChoice::Flow | StrategyChoice::Blend)
    }

    /// How much longer to wait for the heights being read before the form's toolpath is made;
    /// `None` when all are typed.
    pub(crate) fn wait_for_heights(&self, doc: &Document) -> Option<std::time::Duration> {
        if self.looking_under() {
            return Some(std::time::Duration::from_millis(200));
        }
        let filled = |text: &str, by_form: &Option<String>| by_form.as_deref() == Some(text);
        let ours = self.rapids_filled_in()
            || ((self.stock_over_picks().is_some() || self.starts_in_picks() || self.on_unsized_stock(doc)) && filled(&self.top, &self.filled.top));
        self.clear.wait().filter(|_| (ours || self.heights_from.waits()) && self.strategy.has_passes())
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
        // as it still clears what stands there: over it nothing would be cut (2026-12-26).
        let own = self.filled.clearance.as_deref() != Some(self.clearance.as_str()) || self.heights_from.chosen(Height::Clearance);
        let own = own.then(|| self.eval(doc, &self.clearance, ValueKind::Length).ok()).flatten();
        let retract = own.filter(|c| *c > height(over.1, 0.0)).map_or(retract, |c| c.min(retract));
        drive(&mut self.clearance, &mut self.filled.clearance, length_input::shown(doc, clearance), typing);
        drive(&mut self.retract, &mut self.filled.retract, length_input::shown(doc, retract), typing);
        true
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

    /// Whether the probe measures the stock with nothing to pick (`ProbeKind::found_on_stock`).
    pub(crate) fn stock_alone(&self) -> bool {
        self.probe_on.whole_stock() && PROBE_KINDS.get(self.probe_kind).is_some_and(|k| k.found_on_stock())
    }

    /// Whether what to cut is still to be picked: there is nothing to make a toolpath of.
    pub(crate) fn nothing_picked(&self) -> bool {
        self.kept_kind.is_none()
            && !matches!(self.strategy.geometry(), Geometry::None | Geometry::Surface | Geometry::Surfaces)
            && self.geometry.is_empty()
            && !matches!(crate::manufacture_contour_outline::saved(self), Ok(Some(_)))
            && !(self.strategy == StrategyChoice::Trace && !self.trace_sketch.is_empty())
    }

    /// Whether `refused`, what this form's Save said, still holds. A warning that the same Save
    /// again goes past stays up until then.
    fn still_refused(&self, doc: &Document, refused: &str) -> bool {
        self.ask_again.as_deref() == Some(refused) || self.save_command(doc).is_err_and(|why| why == refused)
    }

    pub(crate) fn kind(&self, doc: &Document) -> Result<Value, String> {
        if let Some(kept) = &self.kept_kind {
            return serde_json::to_value(kept).map_err(|e| e.to_string());
        }
        let len = |text: &str, label: String| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = &label, reason = &e.to_string()))
        };
        // The tool's own is not written, so it follows a change of tool.
        let corner_to_leave = || match self.corner_to_leave.trim().is_empty() || self.filled.corner_to_leave.as_ref() == Some(&self.corner_to_leave) {
            true => Ok(None),
            false => len(&self.corner_to_leave, tr!("ui.cam_op_corner_to_leave").to_string()).map(Some),
        };
        if self.strategy.is_probe()
            && !self.stock_alone()
            && let Some(need) = self.probe_on.needs(self.geometry.is_empty())
        {
            return Err(need.to_string());
        }
        crate::manufacture_contour_outline::saved(self)?;
        if self.nothing_picked() {
            return Err(match self.strategy.geometry() {
                Geometry::Edges if self.strategy == StrategyChoice::Trace => tr!("ui.cam_op_need_trace").to_string(),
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
            // Flow's and Blend's goes with the tool until then.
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
                overlap: if self.strategy.closes_on_a_wall() {
                    len(&self.overlap, tr!("ui.cam_op_overlap").to_string())?
                } else {
                    base.overlap
                },
                ..base
            })
        };
        let geometry = self.geometry.clone();
        let strategy = match self.strategy {
            StrategyChoice::Face => Strategy::Face {
                passes: passes()?,
                ends: self.own_face_ends(doc),
                finish_depth: {
                    let label = tr!("ui.cam_op_finish_depth").to_string();
                    let deep = len(&self.face_finish_depth, label.clone())?;
                    if deep < 0.0 {
                        return Err(tr!("ui.cam_op_bad_value", field = &label, reason = self.face_finish_depth.trim()));
                    }
                    deep
                },
                direction: self.face_direction,
                outline: if crate::manufacture_boundary_form::made(self) { Vec::new() } else { self.face_outline.clone() },
                boundary: crate::manufacture_boundary_form::made(self)
                    .then(|| crate::manufacture_boundary_form::boundary(doc, self))
                    .transpose()?,
            },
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
                    spring_pass: self.contour_spring_pass,
                    full_passes: self.contour_full_passes,
                    silhouette: crate::manufacture_contour_outline::saved(self)?,
                }
            }
            StrategyChoice::Pocket => Strategy::Pocket2d { faces: geometry, passes: passes()?, rest: self.rest },
            StrategyChoice::Adaptive => Strategy::Adaptive2d {
                faces: geometry,
                passes: passes()?,
                optimal_load: len(&self.optimal_load, tr!("ui.cam_op_optimal_load").to_string())?,
                from_outside: self.clears_outside(doc),
                heavy_bite: HEAVY_BITES.get(self.heavy_bite).copied().unwrap_or_default(),
                rest: self.rest,
                new_passes: self.new_passes,
                corner_to_leave: corner_to_leave()?,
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
                // The driven one is saved as none, so it keeps following the tool.
                let driven = self.filled.bore_through.as_deref() == Some(self.bore_through.as_str());
                let break_through = if driven || !self.bores_past_the_end() || self.bore_through.trim().is_empty() {
                    None
                } else {
                    Some(len(&self.bore_through, tr!("ui.cam_op_break_through").to_string())?)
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
                    break_through,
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
                    sketch_curves: self.trace_sketch.clone(),
                    passes: passes()?,
                    axial_offset: self
                        .eval(doc, &self.axial_offset, ValueKind::Length)
                        .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_axial_offset"), reason = &e.to_string()))?,
                    chamfer,
                }
            }
            StrategyChoice::Probe | StrategyChoice::ProbeGeometry => Strategy::Probe(self.probe(doc, geometry)?),
            StrategyChoice::Adaptive3d => {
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
                    rest: self.rough_rest,
                    fine_stepdown,
                    flats: self.flats,
                    new_passes: self.new_passes,
                    between_passes: self.between_passes,
                    corner_to_leave: corner_to_leave()?,
                    past_part: self.past_part(doc)?,
                    cap_openings: self.cap(doc)?,
                    cover_undrilled: self.cover_undrilled,
                }
            }
            StrategyChoice::Parallel => {
                let angle = self
                    .eval(doc, &self.parallel_angle, ValueKind::Angle)
                    .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_parallel_angle"), reason = &e.to_string()))?;
                let (tolerance, boundary, surfaces) = self.surfaces(doc)?;
                let direction = CUT_DIRECTIONS.get(self.cut_direction).copied().unwrap_or_default();
                let cap_openings = self.cap(doc)?;
                let (slope_from, slope_to) = self.slopes(doc, None)?;
                Strategy::Parallel3d {
                    faces: geometry,
                    passes: passes()?,
                    angle,
                    tolerance,
                    boundary,
                    boundary_by: self.boundary_by,
                    slope_from,
                    slope_to,
                    surfaces,
                    direction,
                    cap_openings,
                    cover_undrilled: self.cover_undrilled,
                }
            }
            StrategyChoice::Flow => {
                if geometry.is_empty() {
                    return Err(tr!("ui.cam_op_need_flow_faces").to_string());
                }
                let (tolerance, surfaces) = self.tolerance_and_groups(doc)?;
                let direction = CUT_DIRECTIONS.get(self.cut_direction).copied().unwrap_or_default();
                let along = FLOW_LINES.get(self.flow_along).copied().unwrap_or_default();
                // A scallop height that was typed is kept: on a curved face it spaces the passes
                // closer (or wider) than the same height on a flat.
                let cusp =
                    if self.cusp_typed && !self.cusp.trim().is_empty() { Some(len(&self.cusp, tr!("ui.cam_op_cusp").to_string())?) } else { None };
                let extension = len(&self.blend_extension, tr!("ui.cam_op_blend_extension").to_string())?;
                Strategy::Flow3d { faces: geometry, passes: passes()?, along, cusp, extension, tolerance, surfaces, direction }
            }
            StrategyChoice::Blend => {
                if geometry.is_empty() {
                    return Err(tr!("ui.cam_op_need_blend_faces").to_string());
                }
                let (tolerance, surfaces) = self.tolerance_and_groups(doc)?;
                let direction = CUT_DIRECTIONS.get(self.cut_direction).copied().unwrap_or_default();
                let order = BLEND_ORDERS.get(if self.blend_from == 1 { self.blend_order } else { 0 }).copied().unwrap_or_default();
                let extension = len(&self.blend_extension, tr!("ui.cam_op_blend_extension").to_string())?;
                let cusp =
                    if self.cusp_typed && !self.cusp.trim().is_empty() { Some(len(&self.cusp, tr!("ui.cam_op_cusp").to_string())?) } else { None };
                let [start, end] = &self.blend_curves;
                let curves = match self.blend_from {
                    0 => None,
                    _ if start.is_empty() => return Err(tr!("ui.cam_op_need_blend_start").to_string()),
                    _ if end.is_empty() => return Err(tr!("ui.cam_op_need_blend_end").to_string()),
                    _ => Some(BlendCurves { start: start.clone(), end: end.clone() }),
                };
                Strategy::Blend3d {
                    faces: geometry,
                    passes: passes()?,
                    extension,
                    turned: self.blend_turned && curves.is_none(),
                    curves,
                    order,
                    cusp,
                    tolerance,
                    surfaces,
                    direction,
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
                let (slope_from, slope_to) = self.slopes(doc, None)?;
                Strategy::SteepShallow3d {
                    faces: geometry,
                    passes: passes()?,
                    slope,
                    tolerance,
                    boundary,
                    boundary_by: self.boundary_by,
                    slope_from,
                    slope_to,
                    shallow_passes: self.shallow_passes,
                    surfaces,
                    direction,
                    cusp: None,
                    overlap: None,
                    shallow_angle: None,
                    edge_band: self.blend_band()?,
                    cap_openings: self.cap(doc)?,
                    cover_undrilled: self.cover_undrilled,
                    spiral: self.spiral,
                    past_part: self.past_part(doc)?,
                }
            }
            StrategyChoice::Contour3d => {
                if self.slope.trim().is_empty() {
                    return Err(tr!("ui.cam_op_need_slope").to_string());
                }
                let slope = self
                    .eval(doc, &self.slope, ValueKind::Angle)
                    .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_slope"), reason = &e.to_string()))?;
                let (tolerance, boundary, surfaces) = self.surfaces(doc)?;
                let direction = CUT_DIRECTIONS.get(self.cut_direction).copied().unwrap_or_default();
                let (_, slope_to) = self.slopes(doc, Some(slope))?;
                Strategy::Contour3d {
                    faces: geometry,
                    passes: passes()?,
                    tolerance,
                    boundary,
                    boundary_by: self.boundary_by,
                    slope_to,
                    surfaces,
                    direction,
                    slope,
                    cusp: None,
                    spiral: self.spiral,
                    past_part: self.past_part(doc)?,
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
                    leads: {
                        let radius = len(&self.lead_radius, tr!("ui.cam_op_lead_radius").to_string())?;
                        match self.chamfer_leads {
                            // Saved, and its radius not changed: as it was.
                            Some(saved) if (saved.map_or(0.0, |l| l.radius) - radius).abs() <= SAME_WIDTH_MM => saved,
                            // No radius: straight down on the edge, as one saved with no leads shows.
                            _ if radius <= SAME_WIDTH_MM => None,
                            // By the tool's size (George, 2026-12-07), with the radius in the box.
                            _ => doc.manufacture.tool(&self.tool).map(|t| Leads { radius, ..Leads::for_tool(t.diameter) }),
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
                    through_only: self.through_only(doc),
                    to_stock_bottom: self.drill_depth == 1,
                    bottom_face: self.drill_bottom_face.clone().filter(|_| self.drill_depth == DRILL_TO_FACE),
                    feed_height: (!as_saved).then_some(above),
                    top: self.drill_top(doc)?,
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

    /// A 3D operation's tolerance, boundary and surface groups as the form describes them. A
    /// boundary of faces with none picked, or a group with no faces, is refused with what to do.
    /// The ride-over-openings box and width as saved.
    fn read_cap(&mut self, doc: &Document, cap: Option<f64>) {
        self.cap_holes = cap.is_some();
        if let Some(w) = cap {
            self.cap_width = length_input::shown(doc, w);
        }
    }

    /// How far past the part's own lower edge to go, when the box is ticked.
    fn past_part(&self, doc: &Document) -> Result<Option<f64>, String> {
        if !self.stop_at_part {
            return Ok(None);
        }
        let past = self
            .eval(doc, &self.past_part, ValueKind::Length)
            .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_past_part"), reason = &e.to_string()))?;
        if !(past.is_finite() && past >= 0.0) {
            return Err(tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_past_part"), reason = &trim_number(past)).to_string());
        }
        Ok(Some(past))
    }

    /// The widest opening to ride over, when the box is ticked.
    fn cap(&self, doc: &Document) -> Result<Option<f64>, String> {
        if !self.cap_holes {
            return Ok(None);
        }
        let w = self
            .eval(doc, &self.cap_width, ValueKind::Length)
            .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_cap_width"), reason = &e.to_string()))?;
        if !(w.is_finite() && w > 0.0) {
            return Err(tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_cap_width"), reason = &trim_number(w)).to_string());
        }
        Ok(Some(w))
    }

    fn surfaces(&self, doc: &Document) -> Result<(f64, Boundary3d, Vec<SurfaceGroup>), String> {
        let (tolerance, surfaces) = self.tolerance_and_groups(doc)?;
        let boundary = match (self.boundary, &self.boundary_region) {
            (2, _) if self.boundary_faces.is_empty() => return Err(tr!("ui.cam_op_need_boundary_faces").to_string()),
            (2, _) => Boundary3d::Faces { faces: self.boundary_faces.clone() },
            (3, _) => Boundary3d::Around,
            (4, Some(loops)) => Boundary3d::Region { loops: loops.clone() },
            (1, _) => Boundary3d::Stock,
            (0, _) => Boundary3d::Part,
            _ => crate::manufacture_boundary_form::boundary(doc, self)?,
        };
        Ok((tolerance, boundary, surfaces))
    }

    /// What every 3D toolpath takes from the form. Flow and Blend have no Boundary row, so what one
    /// was left at under another type is never asked for here.
    fn tolerance_and_groups(&self, doc: &Document) -> Result<(f64, Vec<SurfaceGroup>), String> {
        let len = |text: &str, label: &str| -> Result<f64, String> {
            self.eval(doc, text, ValueKind::Length).map_err(|e| tr!("ui.cam_op_bad_value", field = label, reason = &e.to_string()))
        };
        let tolerance = len(&self.tolerance, tr!("ui.cam_op_tolerance"))?;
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
        Ok((tolerance, surfaces))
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

    /// The size of the text's box (its length and the letter height, mm) and its angle, also
    /// before any text is typed; `None` while a value does not read.
    pub(crate) fn text_size(&self, doc: &Document) -> Option<([f64; 2], f64)> {
        let height = self.eval(doc, &self.letter_height, ValueKind::Length).ok().filter(|h| h.is_finite() && *h > 0.0)?;
        let angle = self.eval(doc, &self.angle, ValueKind::Angle).ok().filter(|a| a.is_finite())?;
        let content = if self.serial {
            EngraveContent::SerialNumber { digits: self.digits.trim().parse().ok()? }
        } else {
            EngraveContent::Text { text: self.text.trim().to_string() }
        };
        let length = solidcraft_cam_engrave::text_length(&solidcraft_cam_engrave::shown_text(&content), height);
        Some(([length, height], angle))
    }

    /// Put the text's start where `held` has it for a box of `size`, and keep it there.
    pub(crate) fn hold_text(&mut self, doc: &Document, held: Held, size: [f64; 2], angle: f64) {
        let start = held.start(size, angle);
        if start.iter().any(|c| !c.is_finite()) {
            return;
        }
        self.start_x = length_input::shown(doc, start[0]);
        self.start_y = length_input::shown(doc, start[1]);
        self.text_held = Some(HeldText { held, start });
    }

    /// Keep held text on its spot as it is typed, sized or turned. A start typed by the person
    /// lets go of it; a start that does not read yet waits.
    pub(crate) fn keep_text_held(&mut self, doc: &Document) {
        let Some(kept) = self.text_held.clone() else { return };
        let read = |text: &str| self.eval(doc, text, ValueKind::Length).ok();
        let (Some(x), Some(y)) = (read(&self.start_x), read(&self.start_y)) else { return };
        if (x - kept.start[0]).abs() > START_TOL || (y - kept.start[1]).abs() > START_TOL {
            self.text_held = None;
            return;
        }
        let Some((size, angle)) = self.text_size(doc) else { return };
        let start = kept.held.start(size, angle);
        if (0..2).any(|i| (start[i] - kept.start[i]).abs() > 1e-9) {
            self.hold_text(doc, kept.held, size, angle);
        }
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
            self.plane_by_angles = None;
            self.plane_angles = ["0", "0"].map(String::from);
            self.plane_angles_set = self.plane_angles.clone();
        }
        let after = self.plane().copied();
        if before == after {
            return;
        }
        // A spot of the old plane is nowhere in the new one.
        self.text_held = None;
        if !self.geometry.is_empty() {
            self.geometry.clear();
            self.note = Some(tr!("ui.cam_op_plane_picks_cleared").to_string());
        }
        // A sketch is traced only square to it: the picks of the old plane don't fit the new one.
        if self.strategy == StrategyChoice::Trace && !self.trace_sketch.is_empty() {
            self.trace_sketch.clear();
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
            // They follow what stands highest along the new plane.
            self.filled.clearance = Some(self.clearance.clone());
            self.filled.retract = Some(self.retract.clone());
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
        for key in
            ["tool", "spindle_rpm", "cutting_feed", "plunge_feed", "coolant", "compensation", "speed_up_light_cuts", "both_ways", "kind", "name"]
        {
            if let Some(x) = p.get(key) {
                o.insert(key.into(), x.clone());
            }
        }
        // 0 asks the command to work it out, which a saved operation says by having none.
        match p.get("free_feed") {
            Some(x) if x.as_f64() != Some(0.0) => o.insert("free_feed".into(), x.clone()),
            Some(_) => o.remove("free_feed"),
            None => None,
        };
        if let Some(set) = p.pointer("/fixture_avoid/set") {
            o.insert("fixture_avoid".into(), set.clone());
        }
        serde_json::from_value::<Operation>(v).ok().map(|op| (self.setup.clone(), op))
    }

    /// The clearance to fixtures box as it opens.
    fn stands_off(&mut self, doc: &Document, avoid: FixtureAvoid) {
        self.fixture_clearance = length_input::shown(doc, avoid.radial);
        self.fixture_floor = length_input::shown(doc, avoid.axial);
        self.fixture_avoid = avoid;
    }

    /// Whether the form has the clearance to fixtures: a probe is meant to touch them, and an
    /// imported toolpath is as it came.
    pub(crate) fn keeps_off_fixtures(&self) -> bool {
        !self.strategy.is_probe() && self.kept_kind.is_none()
    }

    /// The clearance to fixtures typed, beside them and over them. A box left as it opened keeps its
    /// exact number; `None` while both do.
    fn own_clearance(&self, doc: &Document) -> Result<Option<FixtureAvoid>, String> {
        let read = |field: &str, text: &String, was: f64| {
            let bad = |reason: &str| tr!("ui.cam_op_bad_value", field = field, reason = reason).to_string();
            let off = self.eval(doc, text, ValueKind::Length).map_err(|e| bad(&e.to_string()))?;
            let own = if (off - was).abs() > SHOWN_TO { off } else { was };
            if (FixtureAvoid { radial: own, axial: own }).is_valid() { Ok(own) } else { Err(bad(text.trim())) }
        };
        let was = self.fixture_avoid;
        let own = FixtureAvoid {
            radial: read(tr!("ui.cam_op_fixture_wall"), &self.fixture_clearance, was.radial)?,
            axial: read(tr!("ui.cam_op_fixture_floor"), &self.fixture_floor, was.axial)?,
        };
        Ok((own != was).then_some(own))
    }

    /// The light cuts tick box's words: with the fastest feed they reach while it is ticked and
    /// the cutting feed reads.
    fn light_cuts_text(&self, doc: &Document) -> String {
        let up = solidcraft_engine::cmd::manufacture_toolpath::LIGHT_CUTS_UP_TO;
        match self.read_speed(doc, SpeedBox::CuttingFeed) {
            Ok(feed) if self.speed_up_light_cuts && feed.is_finite() && feed > 0.0 => {
                let unit = length_input::unit(doc);
                let shown = feed * up / if unit == "in" { 25.4 } else { 1.0 };
                let shown = trim_number((shown * 10.0).round() / 10.0);
                tr!("ui.cam_op_light_cuts_to", times = &trim_number(up), feed = &shown, unit = unit).to_string()
            }
            _ => tr!("ui.cam_op_light_cuts").to_string(),
        }
    }

    /// What Save runs: [`OperationForm::command`], naming the boxes that still hold what the
    /// shop's table gave, so the operation remembers where they came from and follows a later
    /// change of its tool or material. The numbers shown are sent with them.
    pub(crate) fn save_command(&self, doc: &Document) -> Result<(&'static str, Value), String> {
        let (id, mut p) = self.command(doc)?;
        if self.looking_under() {
            return Err(tr!("ui.cam_op_under_wait").to_string());
        }
        if !self.leave_on.is_empty() {
            // What this one finishes may just have changed: never leave stock nothing takes off.
            let Some(read) = &self.finish_after.read else { return Err(tr!("ui.cam_op_leave_on_wait").to_string()) };
            let ticked = read.before.iter().filter(|c| self.leave_on.contains(&c.operation));
            let leave: Vec<Value> = ticked
                .map(|c| {
                    let on = |cut: bool| cut.then_some(c.leaves);
                    json!({"operation": c.operation, "walls": on(c.wall), "floors": on(c.floor)})
                })
                .collect();
            if let Some(p) = p.as_object_mut() {
                p.insert("leave_on".into(), json!(leave));
            }
        }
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

    /// Why the surface speed or chip load being typed can't be read: the speed and feed would be
    /// saved without it.
    fn unread_link(&self) -> Result<(), String> {
        match self.links.unread.iter().flatten().next() {
            Some((label, text)) => Err(tr!("ui.cam_op_bad_value", field = *label, reason = text.trim()).to_string()),
            None => Ok(()),
        }
    }

    /// Whether the pointer is on something of `row` on the part.
    fn pointed_at(&self, row: &PickRow) -> bool {
        let Some(HoverOn { on: (body, index, edge), .. }) = &self.hover_on else { return false };
        row.sels.iter().any(|s| match s {
            Sel::Edge { body: b, index: i, .. } => *edge && b == body && i == index,
            Sel::Face { body: b, index: i, .. } => !*edge && b == body && i == index,
            _ => false,
        })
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

    /// Whether the probe corrects the tool that cut what it measures.
    fn corrects_tool(&self) -> bool {
        self.probe_corrects && PROBE_KINDS.get(self.probe_kind).is_some_and(|k| k.corrects_tool())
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

    /// The command and parameters for the form's values: `cam.operation.create` for a new
    /// operation, else `cam.operation.update`.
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
        let mut p = json!({
            "tool": self.tool,
            "spindle_rpm": rpm,
            "cutting_feed": cutting,
            "plunge_feed": plunge,
            "coolant": coolant,
            "kind": kind,
        });
        if self.strategy.speeds_up_light_cuts()
            && let Some(o) = p.as_object_mut()
        {
            o.insert("speed_up_light_cuts".into(), json!(self.speed_up_light_cuts));
            o.insert("both_ways".into(), json!(self.both_ways));
            // 0: worked out from the cutting feed, so it follows it.
            let typed = self.free_feed_typed && !self.free_feed.trim().is_empty();
            let free = if typed { feed(SpeedBox::FreeFeed, tr!("ui.cam_op_free_feed").to_string())? } else { 0.0 };
            o.insert("free_feed".into(), json!(free));
        }
        // Its box shows on an open chain alone.
        if self.strategy == StrategyChoice::Contour
            && let Some(o) = p.as_object_mut()
        {
            o.insert("both_ways".into(), json!(self.both_ways && self.contour_open_chain));
        }
        if self.keeps_off_fixtures()
            && let Some(set) = self.own_clearance(doc)?
            && let Some(o) = p.as_object_mut()
        {
            o.insert("fixture_avoid".into(), json!({"set": set}));
        }
        // An imported toolpath keeps the compensation it came with.
        if self.kept_kind.is_none()
            && let Some(o) = p.as_object_mut()
        {
            o.insert("compensation".into(), serde_json::to_value(self.compensation()).map_err(|e| e.to_string())?);
        }
        // An empty one takes a saved toolpath's note off; a new toolpath has none to take off.
        if let Some(o) = p.as_object_mut()
            && (self.editing.is_some() || !self.note_to_operator.trim().is_empty())
        {
            o.insert("note".into(), json!(self.note_to_operator.trim()));
        }
        // Math typed for a number is kept beside it; a plain number takes it off.
        if self.kept_kind.is_none()
            && let Some(o) = p.as_object_mut()
        {
            o.insert("formulas".into(), json!(crate::manufacture_formula_boxes::typed(doc, &mut self.clone())));
            o.insert("auto".into(), json!(crate::manufacture_auto::names(self)));
        }
        let same_size = self.all_of_size.to_save(self);
        if (!same_size.sizes.is_empty() || self.editing.is_some())
            && self.kept_kind.is_none()
            && let Some(o) = p.as_object_mut()
        {
            o.insert("same_size".into(), json!(same_size));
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
                    if self.as_saved.as_ref().is_some_and(|s| s.op["pasted"].is_object()) {
                        o.insert("looked_at".into(), json!(true));
                    }
                }
                Ok(("cam.operation.update", p))
            }
            None => {
                if let Some(o) = p.as_object_mut() {
                    o.insert("setup".into(), json!(self.setup));
                }
                // Saved only when on, and a new one that says nothing starts with it on: no is said.
                if self.strategy == StrategyChoice::Adaptive3d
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
        overlap: 0.0,
    }
}

/// A number as a person would type it: no trailing zeros, no float noise.
/// A new Steep and Shallow's Blend band, % of the tool's diameter (George, 2026-12-06).
const BLEND_BAND: &str = "15";

impl OperationForm {
    /// The range of slopes to finish (radians from flat), from `from` where the form has that in
    /// another box.
    fn slopes(&self, doc: &Document, from: Option<f64>) -> Result<(f64, f64), String> {
        use std::f64::consts::FRAC_PI_2;
        let angle = |text: &str| {
            self.eval(doc, text, ValueKind::Angle)
                .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam_op_slopes"), reason = &e.to_string()).to_string())
        };
        let from = match from {
            Some(from) => from,
            None => angle(&self.slope_from)?,
        };
        let to = angle(&self.slope_to)?;
        // Upright to the last digit, which a file leaves out.
        let to = if (to - FRAC_PI_2).abs() < 1e-9 { FRAC_PI_2 } else { to };
        if from >= 0.0 && from < to && to <= FRAC_PI_2 { Ok((from, to)) } else { Err(tr!("ui.cam_op_bad_slopes").to_string()) }
    }

    fn read_slopes(&mut self, from: Option<f64>, to: f64) {
        let shown = |angle: f64| format!("{} deg", trim_number(angle.to_degrees()));
        if let Some(from) = from {
            self.slope_from = shown(from);
        }
        self.slope_to = shown(to);
    }

    /// The Blend band typed (a percentage of the tool's diameter, a `%` after it allowed) as a
    /// share of the diameter: blank is 0 (parallel only); up to [`MAX_EDGE_BAND`] as a share.
    fn blend_band(&self) -> Result<f64, String> {
        let text = self.blend_band.trim().trim_end_matches('%').trim();
        if text.is_empty() {
            return Ok(0.0);
        }
        let max = solidcraft_engine::doc::manufacture::model::MAX_EDGE_BAND * 100.0;
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() && (0.0..=max).contains(&v) => Ok(v / 100.0),
            _ => Err(tr!("ui.cam_op_bad_blend_band", max = &trim_number(max)).to_string()),
        }
    }
}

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
    /// Edges that climb count as well as level ones (2D Contour: it is cut as seen from above).
    pub climbs: bool,
    /// Of those, upright ones by themselves too: picked edge by edge, or as an open chain.
    pub uprights: bool,
}

/// Whether the form's edges may climb: a contour's own, not those of its other lists.
fn climbs(form: &OperationForm) -> bool {
    form.strategy == StrategyChoice::Contour && form.pick_into == PickInto::Geometry
}

/// Whether all a contour has picked are upright edges: a point as the tool sees it, with nothing to
/// go along yet.
fn only_uprights(app: &SolveApp, form: &OperationForm) -> bool {
    if !climbs(form) || form.geometry.is_empty() {
        return false;
    }
    let Ok(st) = app.session.world_state() else { return false };
    let upright = |body: &str, index: usize| edge_is_upright(&st, &app.session, &form.setup, form.plane(), body, index);
    edge_sels(&st, form.geometry.iter()).iter().all(|s| matches!(s, Sel::Edge { body, index, .. } if upright(body, *index)))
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
    // Upright edges go with the edges they join; a loop has none of its own.
    let rising = at.climbs
        && want == Geometry::Edges
        && (at.uprights
            || selection
                .iter()
                .any(|i| matches!(i, Sel::Edge { body, index, .. } if !edge_is_upright(st, at.session, at.setup, at.plane, body, *index))));
    for item in selection {
        let named = match (item, want) {
            (Sel::Edge { body, index, .. }, Geometry::Edges) => {
                let fits = edge_is_level(st, at.session, at.setup, at.plane, body, *index) || rising;
                if !fits && out.why.is_none() {
                    out.why = Some(tr!("ui.cam_op_why_edge_not_level").to_string());
                }
                st.body(body).filter(|_| fits).and_then(|b| naming::edge_names(b).get(*index).cloned()).map(|n| format_geometry_ref(body, &n))
            }
            (Sel::Edge { body, index, .. }, Geometry::Curve) => {
                st.body(body).and_then(|b| naming::edge_names(b).get(*index).cloned()).map(|n| format_geometry_ref(body, &n))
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
                    if want != Geometry::Holes {
                        out.why = Some(floor_why(at, body, *index));
                    } else if solidcraft_engine::cmd::manufacture_true_shape::face_surface(&b.body, *index).is_none() {
                        out.why = Some(tr!("ui.cam_op_why_hole_not_round").to_string());
                    } else {
                        out.why = wall_why(at, body, *index);
                    }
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
        Some(t) => tr!("ui.cam_op_why_tilted", angle = &tilt_words(t)).to_string(),
    }
}

/// Why a clicked round wall is no hole for this tool: how many degrees it is turned from the tool
/// axis. `None` for a face of another kind.
fn wall_why(at: &Level, body: &str, face: usize) -> Option<String> {
    let t = solidcraft_engine::cmd::manufacture_plane::wall_tilt(at.state, at.session, at.setup, at.plane, body, face)?;
    Some(tr!("ui.cam_op_why_wall_tilted", angle = &tilt_words(t)).to_string())
}

/// An angle from the tool axis in degrees, to read. One a hair off still says so, rather than "0°".
fn tilt_words(t: f64) -> String {
    let deg = (t.to_degrees() * 100.0).round() / 100.0;
    if deg == 0.0 { "under 0.01".to_string() } else { trim_number(deg) }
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
        StrategyChoice::Flow => tr!("ui.cam_op_name_flow"),
        StrategyChoice::Blend => tr!("ui.cam_op_name_blend"),
        StrategyChoice::SteepShallow => tr!("ui.cam_op_name_steep_shallow"),
        StrategyChoice::Contour3d => tr!("ui.cam_op_name_contour3d"),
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
        | StrategyChoice::Flow
        | StrategyChoice::Blend
        | StrategyChoice::SteepShallow
        | StrategyChoice::Bore => Some(if leaves_stock { "SF" } else { "FN" }),
        _ => None,
    }
}

/// Every stage word a made name may end in.
const STAGE_WORDS: [&str; 3] = ["RGH", "SF", "FN"];

/// The shop's short code for `tool`, made from the tool itself: its kind's letters and its size,
/// with the corner radius on a bull nose (`EM .5 R.03`, `BM .0625`, `BH 1`, `DR .201`). The tool's
/// description is left out: a size typed there by hand would name it twice (George, 2026-12-08).
fn tool_code(doc: &Document, tool: &Tool) -> String {
    let made = dual::of(doc, tool);
    code_with(doc, tool, &made, &dual::across(doc, &made, tool.diameter))
}

/// [`tool_code`] with the size across written `across`, its corner radius as a tool made so has it.
fn code_with(doc: &Document, tool: &Tool, made: &dual::Made, across: &str) -> String {
    let mut code = format!("{} {across}", code_letters(tool.kind));
    let radius = tool.corner_radius;
    if radius > 0.0 && !matches!(tool.kind, ToolKind::BallEndMill) && radius < tool.diameter / 2.0 {
        code.push_str(&format!(" R{}", dual::own(doc, made, radius).trim_end_matches("mm")));
    }
    code
}

/// The letters a tool code starts with.
fn code_letters(kind: ToolKind) -> &'static str {
    match kind {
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
    }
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
    let base = crate::manufacture_dim_names::without(base);
    let Some(code) = base.strip_suffix(word).map(str::trim_end) else { return false };
    if code.is_empty() {
        return tool.is_none();
    }
    let Some(t) = tool else { return false };
    let mut codes = vec![tool_code(doc, t)];
    if let Some((lead, _)) = t.description.split_once('(') {
        codes.push(lead.trim().to_string());
    }
    // A size the library keeps in inches was named so until its own unit was read.
    let inch = dual::Made::Inch(None);
    codes.push(code_with(doc, t, &inch, &dual::own(doc, &inch, t.diameter)));
    let letters = code_letters(t.kind);
    let size = length_input::shown(doc, t.diameter);
    codes.push(format!("{letters} {}", size.trim_end_matches(" mm").trim_end_matches(" in").trim_end_matches('"')));
    codes.push(format!("{letters} {}", code_length_in(doc, t.diameter)));
    codes.iter().any(|c| c == code)
}

/// A size as the first named forms wrote it: in the design's unit.
fn code_length_in(doc: &Document, mm: f64) -> String {
    if length_input::unit(doc) == "in" {
        dual::own(doc, &dual::Made::Inch(None), mm)
    } else {
        let text = format!("{mm:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// A new operation's name: the tool's code, what the operation does and its stage, numbered
/// 1, 2... when the setup already has an operation by that name (`EM .5 Pocket SF 1`). Without a
/// tool, what it does alone. `dims` are the print's numbers of what it cuts (`EM .5 Contour 43 FN`).
fn default_name(
    doc: &Document,
    tool: Option<&Tool>,
    choice: StrategyChoice,
    dims: Option<&str>,
    stage: Option<&str>,
    taken: &[&str],
) -> String {
    let word = strategy_word(choice);
    let mut base = match tool {
        Some(t) => format!("{} {word}", tool_code(doc, t)),
        None => word.to_string(),
    };
    if let Some(dims) = dims {
        base = format!("{base} {dims}");
    }
    if let Some(stage) = stage {
        base = format!("{base} {stage}");
    }
    if !taken.contains(&base.as_str()) {
        return base;
    }
    (1..).map(|n| format!("{base} {n}")).find(|name| !taken.contains(&name.as_str())).unwrap_or(base)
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
    if !(form.strategy.has_passes() || form.strategy == StrategyChoice::Drill) || form.kept_kind.is_some() {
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
        picks: match form.strategy {
            StrategyChoice::Pocket | StrategyChoice::Adaptive | StrategyChoice::Bore | StrategyChoice::Drill => form.geometry.clone(),
            _ => Vec::new(),
        },
        bored: matches!(form.strategy, StrategyChoice::Bore | StrategyChoice::Drill).then(|| {
            let round_a_boss = app.session.doc.manufacture.tool(&form.tool).filter(|_| form.strategy == StrategyChoice::Bore && !form.internal);
            round_a_boss.map_or(0.0, |t| t.diameter)
        }),
    };
    if form.clear.read_once(app, ctx, ask) {
        form.take_clear(&app.session.doc, true);
    }
    crate::manufacture_height_from::read_faces(app, ctx, form);
    crate::manufacture_height_from::settle(&app.session.doc, form, true);
}

/// The red line of a clearance or a retract that is lower than what stands under it.
fn too_low(doc: &Document, form: &OperationForm, retract: bool) -> Option<String> {
    use solidcraft_engine::schema::manufacture_toolpath::{StandsHighest, StockRead};
    let clear = form.clear.answer()?;
    let over = if retract { clear.retract.as_ref() } else { clear.clearance.as_ref() }?;
    // Raw stock the toolpaths before it may cut is no reason to warn yet.
    if retract && clear.stock == StockRead::RawForNow && over.by == StandsHighest::Stock {
        return None;
    }
    let at = form.eval(doc, if retract { &form.retract } else { &form.clearance }, ValueKind::Length).ok()?;
    crate::manufacture_clear_heights::below(doc, at, over)
}

/// The clearance and retract boxes: the hover says what each stands over, and a height below it
/// says so under the box.
fn clear_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Option<Press> {
    use crate::manufacture_clear_heights::{hover, unsure};
    let clear = form.clear.answer().cloned();
    let over = |retract: bool| clear.as_ref().and_then(|c| if retract { c.retract.as_ref() } else { c.clearance.as_ref() });
    let warn = |ui: &mut egui::Ui, form: &OperationForm, retract: bool| {
        if let Some(line) = too_low(doc, form, retract) {
            ui_kit::status_line(ui, &line, ui_kit::StatusTone::Error);
        }
    };
    let mut press = my_defaults::row(doc, ui, form, Own::Clearance, |ui, form| {
        height_row(doc, ui, form, HeightPick::Clearance, tr!("ui.cam_op_clearance"), &hover(tr!("ui.cam_op_tip_clearance"), over(false), None))
    });
    warn(ui, form, false);
    crate::manufacture_height_from::lost_line(ui, form, Height::Clearance);
    let retract = my_defaults::row(doc, ui, form, Own::Retract, |ui, form| {
        height_row(doc, ui, form, HeightPick::Retract, tr!("ui.cam_op_retract"), &hover(tr!("ui.cam_op_tip_retract"), over(true), clear.as_ref()))
    });
    press = retract.or(press);
    warn(ui, form, true);
    crate::manufacture_height_from::lost_line(ui, form, Height::Retract);
    for (line, why) in clear.as_ref().map(unsure).unwrap_or_default() {
        ui_kit::status_line(ui, &line, ui_kit::StatusTone::Warning).on_hover_text(why);
    }
    press
}

/// A library tool into the job at its library number, or the next free one, and into the form.
/// Its id stays the library's, so adding it from the library again refreshes the same tool.
pub(crate) fn take_library_tool(app: &mut SolveApp, program: &Value, form: &mut OperationForm, mut tool: Value) {
    let wanted = tool["number"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    let was = tool.clone();
    let number = crate::manufacture_tools::free_number(program, wanted);
    crate::manufacture_tool_offsets::set_number(&mut tool, &was, number);
    match app.run("cam.tools.add", json!({"tools": [tool.clone()]})) {
        Ok(_) => {
            if let Ok(t) = serde_json::from_value::<Tool>(tool) {
                form.take_tool(&app.session.doc, &t);
                if number != wanted {
                    let (wanted, number) = (wanted.to_string(), number.to_string());
                    form.note = Some(tr!("ui.cam_op_tool_number_taken", wanted = &wanted, number = &number).to_string());
                }
            }
        }
        Err(e) => form.note = Some(e),
    }
}

/// A pencil in the Tool list: the toolpath takes the tool, one of the shop's joining the job first,
/// and the tool's own form opens beside it.
fn edit_tool(app: &mut SolveApp, program: &Value, form: &mut OperationForm, picked: crate::manufacture_tool_choice::Picked) {
    use crate::manufacture_tool_choice::Picked;
    (form.tool_to_start, form.tool_by_hand) = (false, true);
    match picked {
        Picked::Job(id) if id != form.tool => {
            if let Some(tool) = program_of(program).tool(&id) {
                form.take_tool(&app.session.doc, tool);
            }
        }
        Picked::Shop(tool) => {
            let id = tool["id"].as_str().unwrap_or_default().to_owned();
            take_library_tool(app, program, form, tool);
            // It couldn't go in the job: the form says why.
            if form.tool != id {
                return;
            }
        }
        Picked::Job(_) | Picked::Edit(_) => {}
    }
    if let Some(tool) = app.session.doc.manufacture.tool(&form.tool).cloned() {
        crate::manufacture_tools::edit_for_toolpath(app, tool);
    }
}

/// The program's tools a strategy may use, split into those suited to it on `setup`'s machine and
/// the rest, each in the program's order. A tool from another machine's library is not suited: it is
/// in that machine, at that machine's length.
pub(crate) fn tools_for<'a>(p: &'a Manufacture, setup: &str, strategy: StrategyChoice) -> (Vec<&'a Tool>, Vec<&'a Tool>) {
    let machine = crate::manufacture_start_tool::machine_of(p, setup);
    let here = |t: &Tool| t.source.as_ref().is_none_or(|from| !crate::manufacture_tool_shelf::elsewhere(&from.library, machine));
    p.tools.iter().filter(|t| strategy.takes_tool(t)).partition(|t| strategy.suits(t) && here(t))
}

/// The tool a new toolpath starts with, of [`tools_for`]'s two lists: one of the right type from
/// another machine's library comes before one of another type. None where the job has only tools
/// that can't make it: the Tool box then asks for one.
pub(crate) fn starting_tool<'a>(strategy: StrategyChoice, suited: &[&'a Tool], others: &[&'a Tool]) -> Option<&'a Tool> {
    suited.first().or_else(|| others.iter().find(|t| strategy.suits(t))).or_else(|| others.iter().find(|t| strategy.starts_on(t))).copied()
}

/// One tool in the op form's tool list: its type's drawing, then its label (George 2026-12-20:
/// tool types get icons showing what they are), and at its end a pencil that opens the tool's own
/// form. The line and the pencil.
pub(crate) fn tool_choice(ui: &mut egui::Ui, selected: bool, tool: &Tool, label: String) -> (egui::Response, egui::Response) {
    let t = solidcraft_theme::Tokens::get();
    // The list grows to its longest line: the library at the end tells two alike tools apart.
    let side = ui_kit::row_height();
    let long = ui.painter().layout_no_wrap(label.clone(), egui::FontId::proportional(t.font_label), t.form_ink).size().x.ceil();
    ui.set_min_width((2.0 * side + long + t.space_4 * 4.0).min(side * 24.0));
    let line = ui_kit::list_picker(ui, &format!("cam_op_tool_{}", tool.id), "", selected);
    let room = line.rect.shrink2(egui::vec2(t.space_4, 0.0));
    let icon = egui::Rect::from_min_size(room.min, egui::Vec2::splat(room.height()));
    solidcraft_ui_kit::tint::icon(ui.painter(), icon.shrink(room.height() * 0.12), crate::manufacture_window::tool_kind_icon(tool.kind), 1.0);
    let pencil = egui::Rect::from_min_max(egui::pos2(room.right() - room.height(), room.top()), room.max);
    let words = egui::Rect::from_min_max(egui::pos2(icon.right() + t.space_4, room.top()), egui::pos2(pencil.left() - t.space_4, room.bottom()));
    let ink = if selected { t.selected_ink } else { t.form_ink };
    ui_kit::paint_text(ui, words, &label, egui::FontId::proportional(t.font_label), ink, false);
    line.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &label));
    let edit = ui.push_id(("cam_op_tool_edit", &tool.id), |ui| ui_kit::quiet_icon_button_at(ui, pencil, "edit", tr!("ui.cam_op_tool_edit"))).inner;
    solidcraft_ui_registry::publish_target(&format!("cam:op-tool-edit:{}", tool.id), edit.rect);
    (line, edit)
}

/// The tool list's label for `tool`: its number and code (`T29 BM .0625`), made from the tool
/// itself, its size in both units (`T9 DR 5mm [.1969]`), never its description.
pub(crate) fn tool_label(doc: &Document, tool: &Tool) -> String {
    let made = dual::of(doc, tool);
    let code = code_with(doc, tool, &made, &dual::both(doc, &made, tool.diameter));
    tr!("ui.cam_op_tool_choice", number = &tool.number.to_string(), code = &code)
}

/// What tells `tool` from another with the same number and code: a tap's or thread mill's pitch,
/// how long its flutes are and how far it sticks out (`20 TPI, flutes .75, out 2`).
pub(crate) fn tool_apart(doc: &Document, tool: &Tool) -> String {
    let made = dual::of(doc, tool);
    let metric = matches!(made, dual::Made::Metric(_));
    let size = |mm: f64| dual::own(doc, &made, mm);
    let mut said = Vec::new();
    if let Some(pitch) = tool.thread_pitch.filter(|p| *p > 0.0) {
        let tpi = 25.4 / pitch;
        let whole = (tpi - tpi.round()).abs() < 1e-3 && !metric;
        said.push(match whole {
            true => tr!("ui.cam_op_tool_tpi", count = &tpi.round().to_string()).to_string(),
            false => tr!("ui.cam_op_tool_pitch", value = &size(pitch)).to_string(),
        });
    }
    if tool.flute_length > 0.0 {
        said.push(tr!("ui.cam_op_tool_flutes", value = &size(tool.flute_length)).to_string());
    }
    if tool.body_length > 0.0 {
        said.push(tr!("ui.cam_op_tool_out", value = &size(tool.body_length)).to_string());
    }
    said.join(", ")
}

/// Whether `find` is `tool`'s own code, or its start up to a space: `dr 1` is a 1 in drill, not a
/// .125 one. A size in the other unit and a drill's `#7` find it too.
pub(crate) fn is_code(doc: &Document, tool: &Tool, find: &str) -> bool {
    let find = find.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let made = dual::of(doc, tool);
    let mut sizes = vec![dual::across(doc, &made, tool.diameter), dual::other(&made, tool.diameter).trim_matches(['[', ']']).to_owned()];
    if let dual::Made::Inch(Some(name)) = &made {
        sizes.push(name.clone());
    }
    let starts = |across: &String| {
        let code = code_with(doc, tool, &made, across).to_lowercase();
        code.strip_prefix(&find).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    };
    !find.is_empty() && sizes.iter().any(starts)
}

/// A fresh press of Enter alone this frame, taken so nothing else acts on it too.
pub(crate) fn enter_pressed(ui: &mut egui::Ui) -> bool {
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
/// `area` and `hole_boxes` are where the form and its hole size boxes were last drawn.
pub(crate) fn enter_does(ui: &egui::Ui, area: Option<egui::Rect>, hole_boxes: Option<egui::Rect>, focus: Option<egui::Id>) -> EnterDoes {
    let Some(area) = area else { return EnterDoes::Nothing };
    if egui::Popup::is_any_open(ui.ctx()) {
        return EnterDoes::Nothing;
    }
    match focus {
        Some(id) => {
            match ui.ctx().read_response(id) {
                Some(r) if r.layer_id == ui.layer_id() && area.contains(r.rect.center()) => {
                    if hole_boxes.is_some_and(|b| b.contains(r.rect.center())) { EnterDoes::HoleRange } else { EnterDoes::Save }
                }
                _ => EnterDoes::Nothing,
            }
        }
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
    if form.at_top.is_none() && form.editing.is_some() {
        opened_again(app, form);
    }
    if form.at_top != Some((form.strategy, form.choosing)) {
        form.at_top = Some((form.strategy, form.choosing));
        ui.scroll_to_cursor_animation(Some(egui::Align::TOP), egui::style::ScrollAnimation::none());
    }
    // Before anything reads the boxes: the person's own starting values.
    my_defaults::follow(&app.session.doc, form, &app.preferences.cam_my_defaults);
    if !form.measured || form.measured_for != tip_radius(&app.session.doc.manufacture, form) {
        let first = !std::mem::replace(&mut form.measured, true);
        measure(app, form);
        if first && form.strategy == StrategyChoice::Engrave {
            hold_saved_text(app, form);
        }
    }
    // A saved plane read back: check it against the setup's machine once.
    if form.kept_kind.is_none() && form.plane().is_some() && form.plane_info.is_none() && form.plane_note.is_none() {
        pick_plane(app, form, PlaneChange::Check);
    }
    crate::frame_watch::step(app, "toolpath form: measured, plane");
    read_side(app, form);
    form.read_dims(&app.session);
    form.name_by_default(&app.session.doc, program);
    // A box cleared to type a new number in stays clear until the person leaves it.
    let typing = form.focus.is_some_and(|id| ui.memory(|m| m.has_focus(id)) && egui::TextEdit::load_state(ui.ctx(), id).is_some());
    read_widest_hole(app, form);
    form.follow_values(&app.session.doc, typing);
    crate::frame_watch::step(app, "toolpath form: values followed");
    read_shop_feeds(app, Some(ui.ctx()), form);
    read_clear(app, Some(ui.ctx()), form);
    form.library.refresh(app, ui.ctx());
    crate::manufacture_start_tool::settle(app, program, form);
    crate::frame_watch::step(app, "toolpath form: feeds, heights, tool library");
    holes_for_tool(app, form);
    chamfer_holes::refresh(app, form);
    drop_covered(app, Some(ui.ctx()), form);
    crate::manufacture_same_size::follow(app, form);
    crate::manufacture_start_tool::drill_for_holes(app, program, form);
    // A tool lent just now isn't in the program read before the frame: the Tool row would put the
    // form back on one of the job's.
    let known = program["tools"].as_array().is_some_and(|tools| tools.iter().any(|t| t["id"] == form.tool.as_str()));
    let lent = !known && app.session.doc.manufacture.tool(&form.tool).is_some();
    let now = if lent { crate::manufacture_window::program(app) } else { Value::Null };
    let program = if lent { &now } else { program };
    refresh_under(app, Some(ui.ctx()), form);
    my_defaults::tip_by_holes(&app.session.doc, form);
    refresh_shown(app, form);
    crate::manufacture_contour_outline::follow(app, form);
    crate::manufacture_boundary_form::refresh(app, Some(ui.ctx()), form);
    crate::frame_watch::step(app, "toolpath form: picks shown");
    let alone_now = ui.input(|i| i.modifiers.alt);
    preview_hover(app, form, alone_now);
    refresh_bore_count(app, form);
    refresh_drill_deep(app, form);
    crate::frame_watch::step(app, "toolpath form: Bore passes");
    refresh_tool_fit(app, Some(ui.ctx()), form);
    refresh_finish_after(app, Some(ui.ctx()), form);
    refresh_starting_tabs(app, form);
    let alone = ui.input(|i| i.modifiers.alt);
    live_pick(app, form, alone);
    if matches!(
        form.pick_into,
        PickInto::Height(_) | PickInto::PassAngle | PickInto::DrillFace | PickInto::FaceOutline | PickInto::Limit | PickInto::Tabs
    ) && !crate::manufacture_contour_outline::on(form)
    {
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
    if !matches!(press, Press::None) {
        // The picks are lit before the rows are drawn: a cleared list goes dark on the next frame.
        ui.ctx().request_repaint();
    }
    crate::frame_watch::step(app, "toolpath form: its rows");
    my_defaults::act(&app.session.doc, form, &mut app.preferences.cam_my_defaults);
    let does = enter_does(ui, form.area, form.hole_boxes, focus);
    let enter = does != EnterDoes::Nothing && enter_pressed(ui);
    if enter && does == EnterDoes::HoleRange && matches!(press, Press::None) {
        press = Press::DiameterRange;
    }
    // An angle typed as Enter leaves its box turns the tool axis first, which can take the picks
    // out: the next Enter saves.
    let save = enter
        && does == EnterDoes::Save
        && form.choosing == Choosing::No
        && !crate::manufacture_tool_axis::typed(form)
        && !form.tool_sizes.typed(&app.session.doc);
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
        let open = crate::manufacture_window::form_buttons_with(ui, true, params, run, error);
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
        Press::SameDiameter(asked) => crate::manufacture_same_size::act(app, form, asked),
        Press::DiameterRange => {
            form.auto_holes = false;
            let doc = &app.session.doc;
            let mm = |t: &str| form.eval(doc, t, ValueKind::Length).ok();
            match (mm(&form.hole_from), mm(&form.hole_to)) {
                (Some(a), Some(b)) => {
                    let (lo, hi) = (a.min(b), a.max(b));
                    add_holes(app, form, |d| d >= lo - HOLE_SIZE_TOL && d <= hi + HOLE_SIZE_TOL);
                }
                _ => form.note = Some(tr!("ui.cam_op_hole_range_need").to_string()),
            }
        }
        Press::TapSize(tap) => chamfer_holes::take_tap(app, form, tap),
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
            (form.tool_to_start, form.tool_by_hand) = (false, true);
            if let Some(tool) = program_of(program).tool(&id) {
                form.take_tool(&app.session.doc, tool);
            }
        }
        Press::ToolSizes(sizes) => {
            (form.tool_to_start, form.tool_by_hand) = (false, true);
            if let Err(e) = crate::manufacture_stick_out::give(app, form, sizes) {
                *error = Some(crate::manufacture_window::shop_error(&e).to_owned());
            }
        }
        Press::LibraryTool(tool) => {
            (form.tool_to_start, form.tool_by_hand) = (false, true);
            take_library_tool(app, program, form, tool);
        }
        Press::EditTool(picked) => edit_tool(app, program, form, picked),
        Press::SetupAxis => to_setup_axis(app, form),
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
            let first = std::mem::replace(&mut form.choosing, Choosing::No) == Choosing::First;
            form.find_type.clear();
            *error = None;
            if choice == form.strategy {
                return open;
            }
            let tool = program_of(program).tool(&form.tool).cloned();
            form.switch_strategy(&app.session.doc, tool.as_ref(), choice);
            form.tool_for_type(&app.session.doc, program, first);
            if matches!(choice, StrategyChoice::Drill | StrategyChoice::Bore) {
                // The holes carried over are read for what lies under them, or for each its own bottom.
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
    /// The face the tool points at (Tool axis), then back to the geometry.
    PlaneFace,
    /// The edge X runs along, then back to the geometry.
    PlaneEdge,
    /// The faces whose silhouette bounds a 3D operation, until Done.
    Boundary,
    /// A surface group's faces, until Done.
    Group(usize),
    /// The edges of Blend's start curve (0) or end curve (1), until Done.
    BlendCurve(usize),
    /// One click on a face or edge sets this height, then back to the geometry. The toolpaths
    /// are hidden meanwhile, so they don't take the click (George, 2026-12-09).
    Height(HeightPick),
    /// One click on a straight edge or a face says which way the passes run (George, 2026-12-25),
    /// then back to the geometry.
    PassAngle,
    /// One click on a flat face says how deep a drill goes, then back to the geometry.
    DrillFace,
    /// The flat faces, or the edges of a loop, a face's passes stop at, until Done. The toolpaths are
    /// hidden meanwhile: a face's passes lie over all of them.
    FaceOutline,
    /// The faces, bodies, edges or sketch lines a box, circle, chain or sketch boundary goes by,
    /// until Done. The toolpaths are hidden meanwhile.
    Limit,
    /// Where a contour's holding tabs stand, until Done. The toolpaths are hidden meanwhile.
    Tabs,
}

/// The kind of geometry a click picks now.
fn wanted(form: &OperationForm) -> Geometry {
    match form.pick_into {
        PickInto::Geometry => form.strategy.geometry(),
        PickInto::BlendCurve(_) => Geometry::Curve,
        PickInto::Limit if crate::manufacture_boundary_form::picks_edges(form) => Geometry::Curve,
        PickInto::FaceOutline => Geometry::Floors,
        _ => Geometry::Surfaces,
    }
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
            let lost = form.note.as_deref() == Some(tr!("ui.cam_op_plane_picks_cleared"));
            if form.plane_note.is_none() && form.strategy.geometry() != Geometry::None && form.geometry.is_empty() && !lost {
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
        PickInto::DrillFace => match selected_height(app, form, HeightPick::Bottom) {
            Ok(PickedHeight { from: Some(HeightFrom::Face { face }), .. }) => {
                form.pick_into = PickInto::Geometry;
                form.drill_depth = DRILL_TO_FACE;
                form.drill_bottom_face = Some(face);
                form.note = None;
            }
            _ => form.note = Some(tr!("ui.cam_op_drill_face_need_pick").to_string()),
        },
        PickInto::Tabs => crate::manufacture_contour_tabs::pick(app, form),
        PickInto::Geometry if form.strategy.geometry() == Geometry::None => return,
        // The whole part's outline: there is nothing to pick for it.
        PickInto::Geometry if crate::manufacture_contour_outline::on(form) => {
            form.note = Some(tr!("ui.cam_op_outline_no_picks").to_string());
        }
        // The view's own click takes these (`manufacture_probe_pick::view`): the part under the
        // stock is not what was meant.
        PickInto::Geometry if form.strategy == StrategyChoice::Probe && !form.probe_on.on_part() => {}
        PickInto::Limit if crate::manufacture_boundary_form::picks_bodies(form) => crate::manufacture_boundary_form::toggle_bodies(app, form),
        PickInto::Limit if crate::manufacture_boundary_form::sketched(form) => {
            if !crate::manufacture_trace_sketch::take(app, form) {
                form.note = Some(tr!("ui.cam_op_limit_sketch_only").to_string());
            }
        }
        PickInto::Geometry | PickInto::Boundary | PickInto::Group(_) | PickInto::BlendCurve(_) | PickInto::FaceOutline | PickInto::Limit => {
            if form.pick_into != PickInto::Geometry || !crate::manufacture_trace_sketch::take(app, form) {
                toggle_picks(app, form, alone || form.single_edges);
            }
        }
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

/// Whether a tool starts holes a drill then follows.
fn spots(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::SpotDrill | ToolKind::CenterDrill)
}

/// How far a spot drill breaks each hole's edge to start with, mm a side.
fn spot_edge(doc: &Document) -> f64 {
    if length_input::unit(doc) == "in" { 0.01 * 25.4 } else { 0.25 }
}

/// A pointed tool that starts or chamfers a hole and drills none.
fn starts_holes(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::ChamferMill)
}

/// Why a drilling is wrong for its tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotADrill {
    /// A tap on a cycle that doesn't turn it back out.
    Tap,
    ThreadMill,
    /// A spot drill, center drill, countersink or chamfer mill sent to the hole's bottom.
    StartsHoles,
    /// A hole chamfer with a tool that gives no point angle: no hole is cut.
    NoPoint,
    /// A mill that bores.
    EndMill,
    /// Any other mill.
    Mill,
}

impl NotADrill {
    pub(crate) fn line(self) -> &'static str {
        match self {
            Self::Tap => tr!("ui.cam_op_drill_tap"),
            Self::ThreadMill => tr!("ui.cam_op_drill_thread_mill"),
            Self::StartsHoles => tr!("ui.cam_op_drill_spot"),
            Self::NoPoint => tr!("ui.cam_op_drill_no_point"),
            Self::EndMill | Self::Mill => tr!("ui.cam_op_drill_mill"),
        }
    }

    /// Red where the tool breaks, as Simulate and Post say it.
    fn tone(self) -> ui_kit::StatusTone {
        match self {
            Self::Tap | Self::ThreadMill => ui_kit::StatusTone::Error,
            Self::StartsHoles | Self::NoPoint | Self::EndMill | Self::Mill => ui_kit::StatusTone::Warning,
        }
    }

    /// The type of toolpath this tool is for.
    pub(crate) fn meant_for(self) -> Option<StrategyChoice> {
        match self {
            Self::ThreadMill => Some(StrategyChoice::ThreadMill),
            Self::EndMill => Some(StrategyChoice::Bore),
            Self::Tap | Self::StartsHoles | Self::NoPoint | Self::Mill => None,
        }
    }
}

/// What the form says when a click picked nothing it takes.
fn need_note(want: Geometry) -> String {
    match want {
        Geometry::Edges | Geometry::Curve => tr!("ui.cam_op_need_edges").to_string(),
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
    let want = wanted(form);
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
            items.extend(rims_as_walls(&st, app, form, more));
            if why.is_some() && wall_why.is_none() {
                wall_why = why;
            }
            if let Some(size) = size {
                modelled.get_or_insert(size);
            }
        }
        let items = whole_faces(&st, form, &items, picking_into(form));
        let at = Level {
            session: &app.session,
            state: &st,
            setup: &form.setup,
            plane,
            walls: form.strategy == StrategyChoice::Bore,
            climbs: climbs(form),
            uprights: alone || form.contour_open_chain && form.open_chain_set,
        };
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
    if form.note.is_none() && only_uprights(app, form) {
        form.note = Some(tr!("ui.cam_op_upright_needs_level").to_string());
    }
    if let Some(size) = modelled.filter(|_| form.geometry.len() > before) {
        take_chamfer_size(app, form, size);
    }
    if let Some(size) = countersink.filter(|_| form.geometry.len() > before) {
        form.hole_chamfer_by = 0;
        form.hole_chamfer_size = length_input::shown(&app.session.doc, size.width);
        form.note = Some(tr!("ui.cam_op_chamfer_from_model", width = &form.hole_chamfer_size).to_string());
    }
}

/// For a probe or a list of holes, each edge among `items` that is the rim of a round wall as that
/// wall: looking straight down a hole its rim is all there is to click, and often it is the bottom
/// one, or half of it. A countersink, or its wide rim, is the wall of the hole under it. Anything
/// else is left as it is, and so is a rim an older toolpath was saved with, for a click to take out.
fn rims_as_walls(st: &solidcraft_engine::doc::ModelState, app: &SolveApp, form: &OperationForm, items: Vec<Sel>) -> Vec<Sel> {
    if form.pick_into != PickInto::Geometry || !(form.strategy.is_probe() || form.strategy.geometry() == Geometry::Holes) {
        return items;
    }
    let along = |body: &str, face: u32| face_level(st, &app.session, &form.setup, form.plane(), body, face as usize) == FaceLevel::Along;
    let sunk = |body: &str, face: Option<usize>, edge: Option<usize>| {
        solidcraft_engine::cmd::manufacture_plane::countersunk_wall(st, &app.session, &form.setup, form.plane(), body, face, edge)
    };
    let wall = |item: &Sel| {
        if let Sel::Face { body, index, point } = item {
            return sunk(body, Some(*index), None).map(|index| Sel::Face { body: body.clone(), index, point: *point });
        }
        let Sel::Edge { body, index, point } = item else { return None };
        let names = solidcraft_engine::doc::naming::edge_names(st.body(body)?);
        if names.get(*index).is_some_and(|n| form.geometry.contains(&format_geometry_ref(body, n))) {
            return None;
        }
        let rim = solidcraft_engine::cmd::manufacture_plane::edge_chain(st, &app.session, &form.setup, form.plane(), body, *index, true);
        let all = st.body(body)?.edge_points();
        // Every edge of the rim runs along a round wall, so a rounded corner of the part is none.
        let round = |e: &usize| {
            let own = all.get(*e)?.0.iter().copied().find(|f| along(body, *f));
            own.map(|f| f as usize).or_else(|| sunk(body, None, Some(*e)))
        };
        let index = round(index).filter(|_| rim.closed && rim.edges.iter().all(|e| round(e).is_some()))?;
        Some(Sel::Face { body: body.clone(), index, point: *point })
    };
    items.into_iter().map(|item| wall(&item).unwrap_or(item)).collect()
}

/// The faces among `items` as the round faces they stand for, in the order picked. A hole, cone
/// or boss often comes in as two half faces, and one click means the whole of it: a list of faces
/// to cut gets every piece; a list of holes, or of what a probe measures, gets one piece for the
/// whole wall. Where `listed` holds some of its pieces already (an older job may name one half,
/// or both), it is those, so a click anywhere on it takes it out whole.
fn whole_faces(st: &solidcraft_engine::doc::ModelState, form: &OperationForm, items: &[Sel], listed: &[String]) -> Vec<Sel> {
    let into_geometry = form.pick_into == PickInto::Geometry;
    let want = wanted(form);
    let one = want == Geometry::Holes || (into_geometry && form.strategy.is_probe());
    if !one && want != Geometry::Surfaces {
        return items.to_vec();
    }
    whole_walls(st, items, listed, one)
}

/// [`whole_faces`] for a list of holes: one piece for each wall.
fn whole_holes(st: &solidcraft_engine::doc::ModelState, items: &[Sel], listed: &[String]) -> Vec<Sel> {
    whole_walls(st, items, listed, true)
}

/// [`whole_faces`], with `one` piece for each wall or all of them.
fn whole_walls(st: &solidcraft_engine::doc::ModelState, items: &[Sel], listed: &[String], one: bool) -> Vec<Sel> {
    use solidcraft_engine::doc::naming;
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
    st.body(body).map_or_else(|| vec![index], |b| solidcraft_engine::cmd::manufacture_plane::whole_wall(b, index))
}

/// The list a pick goes into.
fn picking_into(form: &OperationForm) -> &[String] {
    match form.pick_into {
        PickInto::Boundary => &form.boundary_faces,
        PickInto::Group(i) => form.groups.get(i).map_or(&[], |g| &g.faces),
        PickInto::BlendCurve(i) => form.blend_curves.get(i).map_or(&[], Vec::as_slice),
        PickInto::FaceOutline => &form.face_outline,
        PickInto::Limit => crate::manufacture_boundary_form::picks(form),
        _ => &form.geometry,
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
    use solidcraft_engine::cmd::manufacture_plane::{
        NotAWall, chamfer_edges, chamfer_of_edge, edge_chain, open_run, smooth_chain, stepped_run, wall_click,
    };
    let into_geometry = form.pick_into == PickInto::Geometry;
    let want = wanted(form);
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
        // Open chain ticked by hand asks for less than the loop: one wall of a slot, say.
        Sel::Edge { body, index, point } if walls && !alone && form.contour_open_chain && form.open_chain_set => {
            // A contour is cut as it is seen from above, so its chain goes on over a step.
            let run = if form.strategy == StrategyChoice::Contour { stepped_run } else { open_run };
            (edges_of(body, run(st, session, setup, plane, body, *index), *point), None, None)
        }
        Sel::Edge { body, index, point }
            if into_geometry && !alone && form.strategy == StrategyChoice::Contour && !edge_is_level(st, session, setup, plane, body, *index) =>
        {
            (edges_of(body, stepped_run(st, session, setup, plane, body, *index), *point), None, None)
        }
        Sel::Edge { body, index, point } if want == Geometry::Edges && !alone => {
            // A trace may climb; every other edge operation cuts at one height.
            let level = form.strategy != StrategyChoice::Trace;
            (edges_of(body, edge_chain(st, session, setup, plane, body, *index, level).edges, *point), None, None)
        }
        // A boundary's chain closes: the whole loop at one height when the edge has one.
        Sel::Edge { body, index, point } if form.pick_into == PickInto::Limit && want == Geometry::Curve && !alone => {
            let level = edge_chain(st, session, setup, plane, body, *index, true).edges;
            let edges = if level.len() > 1 { level } else { smooth_chain(st, session, setup, plane, body, *index) };
            (edges_of(body, edges, *point), None, None)
        }
        // A curve may climb: the smooth chain through the edge.
        Sel::Edge { body, index, point } if want == Geometry::Curve && !alone => {
            (edges_of(body, smooth_chain(st, session, setup, plane, body, *index), *point), None, None)
        }
        // Another edge of a loop picked already stands for the one that was picked, so a second
        // click takes the loop out.
        Sel::Edge { body, index, point } if want == Geometry::Floors => {
            let at = Level { session, state: st, setup, plane, walls: false, climbs: false, uprights: false };
            let names = st.body(body).map(solidcraft_engine::doc::naming::edge_names).unwrap_or_default();
            let picked = |e: &usize| names.get(*e).is_some_and(|n| picking_into(form).contains(&format_geometry_ref(body, n)));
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

/// A modelled chamfer picked: Width becomes what is cut past it, 0 to cut it as modelled
/// (George, 2026-12-22, like Fusion), with a note giving the modelled chamfer's own width; and
/// its angle, which [`chamfer_angle_off`] checks against the chosen tool.
pub(crate) fn take_chamfer_size(app: &SolveApp, form: &mut OperationForm, size: solidcraft_engine::cmd::manufacture_plane::ChamferFace) {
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
    let want = wanted(form);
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
        let at = Level {
            session: &app.session,
            state: &st,
            setup: &form.setup,
            plane: form.plane(),
            walls: form.strategy == StrategyChoice::Bore,
            climbs: climbs(form),
            uprights: false,
        };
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
    /// Blend's start and end curves on the model, and what they were found from.
    curves_from: Option<(std::sync::Arc<solidcraft_engine::doc::ModelState>, [Vec<String>; 2])>,
    pub(crate) curves: Vec<Sel>,
    /// What a face's passes stay inside of, on the model, and what it was found from.
    outline_from: Option<(std::sync::Arc<solidcraft_engine::doc::ModelState>, Vec<String>)>,
    pub(crate) outline: Vec<Sel>,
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
    /// How long the row's edges are together, mm; none where they are not measured.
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

impl RowKind {
    /// Its picture in the pick list.
    fn icon(self) -> &'static str {
        match self {
            Self::Loop => "boundary",
            Self::Chain => "chain",
            Self::Edge => "line",
            Self::Ring => "circle",
            Self::Hole => "hole",
            Self::Face => "select_faces_edges",
            Self::Missing => "status_warning",
        }
    }
}

/// Edges whose heights differ by no more than this (mm) are at one Z in the pick list's words.
const Z_SAME: f64 = 1e-6;

/// The edges `refs` name, as picks on the model; one that is gone is left out.
fn edge_sels<'a>(st: &solidcraft_engine::doc::ModelState, refs: impl Iterator<Item = &'a String>) -> Vec<Sel> {
    let mut names: Vec<(&str, Vec<String>)> = Vec::new();
    let mut out = Vec::new();
    for r in refs {
        let (Some(body), name) = parse_geometry_ref(r) else { continue };
        if !names.iter().any(|(b, _)| *b == body) {
            names.push((body, st.body(body).map(solidcraft_engine::doc::naming::edge_names).unwrap_or_default()));
        }
        if let Some(index) = names.iter().find(|(b, _)| *b == body).and_then(|(_, n)| n.iter().position(|n| n == name)) {
            out.push(Sel::Edge { body: body.to_string(), index, point: solidcraft_kernel::api::record::Vec3::new(0.0, 0.0, 0.0) });
        }
    }
    out
}

/// What a face's outline is made of, for the view to light: each picked face, and the whole loop of
/// each picked edge.
fn outline_sels(app: &SolveApp, st: &solidcraft_engine::doc::ModelState, form: &OperationForm, refs: &[String]) -> Vec<Sel> {
    use solidcraft_engine::doc::naming;
    let at = Level { session: &app.session, state: st, setup: &form.setup, plane: form.plane(), walls: false, climbs: false, uprights: false };
    let point = solidcraft_kernel::api::record::Vec3::new(0.0, 0.0, 0.0);
    let mut out = Vec::new();
    for r in refs {
        let (Some(body), name) = parse_geometry_ref(r) else { continue };
        let Some(b) = st.body(body) else { continue };
        if let Some(index) = naming::face_names(b).iter().position(|n| n == name) {
            out.push(Sel::Face { body: body.to_string(), index, point });
        } else if let Some(edge) = naming::edge_names(b).iter().position(|n| n == name) {
            let round = opening_loop(&at, body, edge).unwrap_or_else(|| vec![edge]);
            out.extend(round.into_iter().map(|index| Sel::Edge { body: body.to_string(), index, point }));
        }
    }
    out
}

/// Build the pick rows again when the model or the picks changed.
pub(crate) fn refresh_shown(app: &SolveApp, form: &mut OperationForm) {
    crate::manufacture_trace_sketch::refresh(app, form);
    let Ok(st) = app.session.world_state() else { return };
    let curves = if form.strategy == StrategyChoice::Blend && form.blend_from == 1 { form.blend_curves.clone() } else { Default::default() };
    if !form.shown.curves_from.as_ref().is_some_and(|(m, c)| std::sync::Arc::ptr_eq(m, &st) && *c == curves) {
        form.shown.curves = edge_sels(&st, curves.iter().flatten());
        form.shown.curves_from = Some((st.clone(), curves));
    }
    let picked = form.strategy == StrategyChoice::Face && !crate::manufacture_boundary_form::made(form);
    let outline = if picked { form.face_outline.clone() } else { Vec::new() };
    if !form.shown.outline_from.as_ref().is_some_and(|(m, o)| std::sync::Arc::ptr_eq(m, &st) && *o == outline) {
        form.shown.outline = outline_sels(app, &st, form, &outline);
        form.shown.outline_from = Some((st.clone(), outline));
    }
    let edges = form.pick_into == PickInto::Geometry && form.strategy.geometry() == Geometry::Edges;
    let fresh = form
        .shown
        .built_from
        .as_ref()
        .is_some_and(|(m, g, d, e)| std::sync::Arc::ptr_eq(m, &st) && *g == form.geometry && *d == form.diameters && *e == edges);
    if !fresh {
        form.shown.rows = pick_rows(app, &st, form, edges);
        form.shown.built_from = Some((st, form.geometry.clone(), form.diameters.clone(), edges));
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
        // A loop's Inside is the air in a pocket, so a chain made of one starts on its air side.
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

/// The area a face faces: the whole stock, a box, circle, chain or sketch as a 3D toolpath's boundary, or
/// the outline of picked faces and loops.
fn face_outline_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    use crate::manufacture_boundary_form as limits;
    let picking = form.pick_into == PickInto::FaceOutline;
    let was = if limits::made(form) {
        form.boundary
    } else if picking || !form.face_outline.is_empty() {
        limits::PICKED
    } else {
        limits::WHOLE
    };
    let picked = tr!("ui.cam_op_face_outline_picked", count = &form.face_outline.len().to_string());
    let choices = limits::choices(doc, form);
    let words: Vec<&str> = choices.iter().map(|(is, words)| if *is == limits::PICKED && was == *is { &*picked } else { *words }).collect();
    let mut at = choices.iter().position(|(is, _)| *is == was).unwrap_or(0);
    let mark = ui_kit::RowMark { icon: "select", tip: tr!("ui.cam_op_tip_pick_faces"), button: true };
    let again = tip(ui, tr!("ui.cam_op_tip_face_outline"), |ui| {
        let mark = (was == limits::PICKED && !picking).then_some(mark);
        ui_kit::marked_choice_row(ui, tr!("ui.cam_op_face_outline"), "cam_op_face_outline", &mut at, &words, mark)
    });
    form.boundary = choices.get(at).map_or(was, |(is, _)| *is);
    let fresh = form.boundary != was;
    if fresh {
        form.face_outline.clear();
        if matches!(form.pick_into, PickInto::FaceOutline | PickInto::Limit) {
            form.pick_into = PickInto::Geometry;
        }
    }
    if again || fresh && form.boundary == limits::PICKED {
        form.pick_into = PickInto::FaceOutline;
    }
    if limits::made(form) {
        limits::rows(doc, ui, form, fresh);
    }
    if form.pick_into == PickInto::FaceOutline {
        ui_kit::status_line(ui, tr!("ui.cam_op_face_outline_picking"), ui_kit::StatusTone::Dim);
        if action(ui, "cam_op_face_outline_done", tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_pick_done")) {
            form.pick_into = PickInto::Geometry;
        }
    }
}

/// How far a bored through hole is cut past its end; a boss has none. A bottom somebody set is where
/// it stops: the box is there then only with a value of its own in it, and says so.
fn bore_through_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let (past, label) = (form.bores_past_the_end(), tr!("ui.cam_op_break_through"));
    // The tool's own amount is put back in a box left empty, so that one is nobody's choice either.
    let chosen = !form.bore_through.trim().is_empty() && form.filled.bore_through.as_ref() != Some(&form.bore_through);
    if crate::manufacture_rows::left_out(ui, "bore_through", !past && !chosen) {
        return;
    }
    gray_unless(ui, past, tr!("ui.cam_op_tip_bore_through"), |ui| {
        tip(ui, tr!("ui.cam_op_tip_bore_through"), |ui| {
            if past {
                ui_kit::hint_row_positive(ui, label, &mut form.bore_through, tr!("ui.cam_op_from_automatic"))
            } else {
                ui_kit::hint_row_positive(ui, label, &mut String::new(), tr!("ui.cam_op_bore_through_bottom"))
            }
        })
    });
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
        at.retain(|k, _| ["strategy", "faces", "edges", "side", "from_outside", "open_chain", "rest", "tabs", "passes"].contains(&k.as_str()));
        if let Some(p) = at.get_mut("passes").and_then(Value::as_object_mut) {
            p.retain(|k, _| passes.contains(&k.as_str()));
        }
    }
    by
}

/// Takes out of the holes a new drilling picked by itself the ones the tool could only reach through
/// the part, as a web over them (Bill, 2026-12-25), once they are read ([`PartRead::follow`]), and
/// says how many went. Until then every hole stays; one picked by hand always does.
pub(crate) fn drop_covered(app: &mut SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Drill || !form.auto_holes {
        return form.under_metal.clear();
    }
    let by = json!({"setup": form.setup, "plane": form.plane(), "holes": form.geometry});
    let key = (app.session.uid, app.session.revision, String::new(), by);
    let (plane, holes) = (form.plane().copied(), form.geometry.clone());
    form.under_metal.follow(ctx, key, || {
        let st = app.session.world_state().ok()?;
        let setup = app.session.doc.manufacture.setup(&form.setup)?.clone();
        Some(move |stop: &AtomicBool| solidcraft_engine::cmd::manufacture_toolpath::holes_under_metal(&st, &setup, plane.as_ref(), &holes, stop))
    });
    let Some(covered) = form.under_metal.read.as_ref().filter(|covered| covered.contains(&true)) else { return };
    let first = covered.iter().zip(&form.geometry).find(|(c, _)| **c).map(|(_, r)| r);
    let theirs = first.and_then(|r| form.diameters.iter().find(|(d, _)| d == r)).map(|(_, d)| *d);
    let mut each = covered.iter();
    form.geometry.retain(|_| each.next() != Some(&true));
    let gone = covered.iter().filter(|c| **c).count();
    measure(app, form);
    let shown = |mm: f64| length_input::shown(&app.session.doc, mm);
    let tool = app.session.doc.manufacture.tool(&form.tool);
    let taps = tool.is_some_and(|t| t.kind == ToolKind::Tap);
    let size = tool.map_or_else(String::new, |t| shown(t.diameter));
    // A tap's holes are smaller than the tap.
    let hole = theirs.filter(|_| taps).map_or_else(|| size.clone(), shown);
    let left_out = tr!("ui.cam_op_holes_covered", count = &gone.to_string(), size = &hole).to_string();
    form.auto_holes = !form.geometry.is_empty();
    form.auto_holes_none = !form.auto_holes;
    if form.auto_holes {
        form.auto_holes_said = said_for_tool(form, taps, &size);
    }
    let guessed = tool.and_then(|t| picked_by_size(app, form, t));
    form.note = Some(guessed.map_or_else(|| left_out.clone(), |line| format!("{left_out} {line}")));
}

/// Read again how far each picked hole of a new drilling is open below it, when the holes, the plane
/// or the design changed ([`PartRead::follow`]).
pub(crate) fn refresh_under(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Drill || !form.by_hole || form.kept_kind.is_some() || form.geometry.is_empty() {
        return form.open_under.clear();
    }
    let by = json!({"setup": form.setup, "plane": form.plane(), "holes": form.geometry});
    let key = (app.session.uid, app.session.revision, String::new(), by);
    let (plane, holes) = (form.plane().copied(), form.geometry.clone());
    form.open_under.follow(ctx, key, || {
        let st = app.session.world_state().ok()?;
        let setup = app.session.doc.manufacture.setup(&form.setup)?.clone();
        Some(move |stop: &AtomicBool| solidcraft_engine::cmd::manufacture_toolpath::open_under(&st, &setup, plane.as_ref(), &holes, stop))
    });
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

/// Read again what the toolpaths before and after this one do to the same walls and floors
/// ([`PartRead::follow`]), and drop the ticks of [`leave_on_rows`] that no longer hold.
pub(crate) fn refresh_finish_after(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    let reads = matches!(form.strategy, StrategyChoice::Pocket | StrategyChoice::Contour);
    let kind = if reads && form.kept_kind.is_none() && !form.geometry.is_empty() { form.kind(&app.session.doc).ok() } else { None };
    let Some(kind) = kind else {
        // The ticks stay while a box is being typed in: Save has nothing to run then either.
        if !reads {
            form.leave_on.clear();
        }
        return form.finish_after.clear();
    };
    let by = read_by(&kind, &["top", "bottom", "height_refs", "axial_stock_to_leave", "radial_stock_to_leave"]);
    let key = (app.session.uid, app.session.revision, form.tool.clone(), by);
    form.finish_after.follow(ctx, key, || {
        let kind = serde_json::from_value::<OperationKind>(kind).ok()?;
        let job = begin_finish_after(&app.session, &form.setup, form.editing.as_deref(), &form.tool, &kind)?;
        Some(move |stop: &AtomicBool| job.run(stop))
    });
    // Ticks wait for the answer while there is none; Save does too.
    if form.finish_after.job.is_none() {
        let before = form.finish_after.read.as_ref().map_or(&[][..], |r| &r.before);
        form.leave_on.retain(|id| before.iter().any(|c| c.operation == *id));
    }
}

/// The toolpaths before this one that cut to size what this one finishes, each with a tick to have
/// it leave stock once this one is saved, so nothing is changed by a form that is cancelled.
/// And under a stock box, whether anything after this one takes that stock off.
fn leave_on_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let Some(read) = form.finish_after.read.clone() else { return };
    for c in &read.before {
        let amount = length_input::shown(doc, c.leaves);
        let mut on = form.leave_on.contains(&c.operation);
        tip(ui, &tr!("ui.cam_op_tip_leave_on", name = &c.name, amount = &amount), |ui| {
            light_cuts_row(ui, &tr!("ui.cam_op_leave_on", name = &c.name, amount = &amount), &mut on)
        });
        match (on, form.leave_on.contains(&c.operation)) {
            (true, false) => form.leave_on.push(c.operation.clone()),
            (false, true) => form.leave_on.retain(|id| *id != c.operation),
            _ => {}
        }
    }
    // Only of a saved one: what comes after a new one is usually made next.
    let left = |text: &str| form.eval(doc, text, ValueKind::Length).is_ok_and(|v| v > 1e-9);
    let (wall, floor) = (read.wall == After::Nothing && left(&form.radial_stock), read.floor == After::Nothing && left(&form.axial_stock));
    if form.editing.is_some() && (wall || floor) {
        ui_kit::status_line(ui, tr!("ui.cam_op_nothing_after"), ui_kit::StatusTone::Dim);
        if action(ui, "cam_op_cut_to_size", tr!("ui.cam_op_cut_to_size"), tr!("ui.cam_op_tip_cut_to_size")) {
            let zero = length_input::shown(doc, 0.0);
            if wall {
                form.radial_stock.clone_from(&zero);
            }
            if floor {
                form.axial_stock = zero;
            }
        }
    }
}

/// `help` with the toolpaths that take the stock off, where they are known.
fn left_for(help: &str, after: Option<&After>) -> String {
    match after {
        Some(After::Finished(names)) => format!("{help}\n{}", tr!("ui.cam_op_left_for", names = &names.join(", "))),
        _ => help.to_string(),
    }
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
    // The widest place is measured to .001 mm: shown to that, or to a ten-thousandth of an inch.
    let measured = |mm: f64| {
        let inch = length_input::unit(doc) == "in";
        let step = if inch { 0.00254 } else { 0.001 };
        len((mm / step).round() * step)
    };
    let stock = form.eval(doc, &form.radial_stock, ValueKind::Length).unwrap_or(0.0).max(0.0);
    let needs = len(tool.diameter + 2.0 * stock);
    let mut out = Vec::new();
    // Which pockets it is about, when there are several.
    let of = |line: String, count: usize| {
        if fit.pockets < 2 { line } else { tr!("ui.cam_op_fit_in_pockets", line = &line, count = &count.to_string(), all = &fit.pockets.to_string()) }
    };
    if let Some((count, width)) = fit.shut {
        out.push((of(tr!("ui.cam_op_fit_shut", needs = &needs, width = &measured(width)), count), ui_kit::StatusTone::Warning));
    }
    if let Some((count, width)) = fit.necked {
        out.push((of(tr!("ui.cam_op_fit_neck", needs = &needs, width = &measured(width)), count), ui_kit::StatusTone::Warning));
    }
    let corners = match (fit.tight, fit.sharp) {
        (None, 0) => return out,
        (None, sharp) => tr!("ui.cam_op_fit_sharp", count = &sharp.to_string()),
        (Some((tight, radius)), 0) => tr!("ui.cam_op_fit_tight", count = &tight.to_string(), radius = &len(radius)),
        (Some((tight, radius)), sharp) => {
            tr!("ui.cam_op_fit_tight_and_sharp", count = &tight.to_string(), radius = &len(radius), sharp = &sharp.to_string())
        }
    };
    out.push((of(corners, fit.cornered), ui_kit::StatusTone::Dim));
    out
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
    use solidcraft_engine::cmd::manufacture_plane::{edge_chain, edge_height, edge_loop, face_height, stepped_run};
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
        let mut ring = false;
        // The pieces of one round face are one row, and light together.
        let pieces = if *is_edge || floors { Vec::new() } else { whole_of(st, body, *index) };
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
                }
                if form.strategy == StrategyChoice::Contour && !(ch.closed && members.len() == ch.edges.len()) {
                    let run = stepped_run(st, &app.session, &form.setup, form.plane(), body, *index);
                    let in_run = found(&run);
                    if run.len() > members.len() && in_run.len() == run.len() {
                        (members, chain) = (in_run, true);
                    }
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
                    let size = length_input::shown(doc, *d);
                    let label = if on_bosses(form) {
                        tr!("ui.cam_op_row_boss_d", n = &n, diameter = &size)
                    } else {
                        tr!("ui.cam_op_row_hole_d", n = &n, diameter = &size)
                    };
                    (label.to_string(), RowKind::Hole)
                }
                _ if holes && on_bosses(form) => (tr!("ui.cam_op_row_boss", n = &n).to_string(), RowKind::Hole),
                _ if holes => (tr!("ui.cam_op_row_hole", n = &n).to_string(), RowKind::Hole),
                (_, Some(z)) if edges => (tr!("ui.cam_op_row_edge_z", n = &n, z = z).to_string(), if ring { RowKind::Ring } else { RowKind::Edge }),
                _ if edges => (tr!("ui.cam_op_row_edge", n = &n).to_string(), if ring { RowKind::Ring } else { RowKind::Edge }),
                (_, Some(z)) => (tr!("ui.cam_op_row_floor_z", n = &n, z = z).to_string(), RowKind::Face),
                _ => (tr!("ui.cam_op_row_face", n = &n).to_string(), RowKind::Face),
            }
        };
        let label = if several { format!("{body}: {label}") } else { label };
        let round = if floors && *is_edge {
            opening_loop(
                &Level { session: &app.session, state: st, setup: &form.setup, plane: form.plane(), walls: false, climbs: false, uprights: false },
                body,
                *index,
            )
        } else {
            None
        };
        let sels: Vec<Sel> = match round {
            Some(round) => round.into_iter().map(|e| sel(body, e, true)).collect(),
            None if pieces.len() > 1 => pieces.iter().map(|&f| sel(body, f, false)).collect(),
            None => members.iter().filter_map(|&j| resolved[j].as_ref().map(|(b, e, edge)| sel(b, *e, *edge))).collect(),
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
    let picking = matches!(
        form.pick_into,
        PickInto::Geometry | PickInto::Boundary | PickInto::Group(_) | PickInto::BlendCurve(_) | PickInto::FaceOutline | PickInto::Limit
    ) && !(form.pick_into == PickInto::Geometry && crate::manufacture_contour_outline::on(form));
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
        "{:p}|{}|{}|{body}|{index}|{edge}|{:?}|{:?}|{:?}|{alone}|{}|{}|{:?}|{:?}|{:?}|{:?}",
        std::sync::Arc::as_ptr(&st),
        app.session.revision,
        form.setup,
        form.strategy,
        form.pick_into,
        form.plane(),
        form.single_edges,
        form.contour_open_chain && form.open_chain_set,
        form.geometry,
        form.boundary_faces,
        form.blend_curves,
        (&form.face_outline, form.boundary, crate::manufacture_boundary_form::picks(form))
    );
    if form.hover_pick.0 == key {
        return;
    }
    let want = wanted(form);
    let (sels, picked) = if want == Geometry::None {
        (Vec::new(), false)
    } else {
        let (items, _, _) = expand_click(&st, &app.session, form, &item, alone || form.single_edges);
        let items = rims_as_walls(&st, app, form, items);
        let at = Level {
            session: &app.session,
            state: &st,
            setup: &form.setup,
            plane: form.plane(),
            walls: form.strategy == StrategyChoice::Bore,
            climbs: climbs(form),
            uprights: alone || form.contour_open_chain && form.open_chain_set,
        };
        let list = picking_into(form);
        let items = whole_faces(&st, form, &items, list);
        let refs = refs_from_selection(&at, &items, want).refs;
        // A click on what is all picked already takes it out (take_picked): shown so.
        let out = want != Geometry::Surface && !refs.is_empty() && refs.iter().all(|r| list.contains(r));
        // An opening's edge lights its whole loop.
        let items = match &item {
            Sel::Edge { body, index, point } if want == Geometry::Floors => opening_loop(&at, body, *index)
                .unwrap_or_default()
                .into_iter()
                .map(|e| Sel::Edge { body: body.clone(), index: e, point: *point })
                .collect(),
            _ => lit_whole(&st, items, want),
        };
        if refs.is_empty() { (Vec::new(), false) } else { (items, out) }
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

/// `items` as the view lights them: a hole kept as one piece of its wall shows the whole wall.
fn lit_whole(st: &solidcraft_engine::doc::ModelState, items: Vec<Sel>, want: Geometry) -> Vec<Sel> {
    if !matches!(want, Geometry::Holes | Geometry::Surfaces) {
        return items;
    }
    let mut out: Vec<Sel> = Vec::new();
    for item in items {
        let all = match &item {
            Sel::Face { body, index, point } => {
                whole_of(st, body, *index).into_iter().map(|index| Sel::Face { body: body.clone(), index, point: *point }).collect()
            }
            _ => vec![item],
        };
        for s in all {
            if !out.iter().any(|o| same_pick(o, &s)) {
                out.push(s);
            }
        }
    }
    out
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
    let sketched = f.sketch_rows.lit(f.hover_row.is_some());
    if f.sketch_rows.pointed() {
        return sketched;
    }
    match f.hover_row.and_then(|r| f.shown.rows.get(r)) {
        Some(row) => row.sels.clone(),
        // Over something picked already, it goes unlit: the click would take it out.
        None if f.hover_out => f
            .shown
            .rows
            .iter()
            .flat_map(|r| r.sels.iter().cloned())
            .chain(f.shown.curves.iter().chain(&f.shown.outline).chain(&f.limit.lit).cloned())
            .chain(sketched)
            .filter(|s| !f.hover_pick.1.iter().any(|h| same_pick(h, s)))
            .collect(),
        None => f
            .shown
            .rows
            .iter()
            .flat_map(|r| r.sels.iter().cloned())
            .chain(f.shown.curves.iter().chain(&f.shown.outline).chain(&f.limit.lit).cloned())
            .chain(sketched)
            .chain(f.hover_pick.1.iter().cloned())
            .collect(),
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
        PickInto::BlendCurve(i) => match form.blend_curves.get_mut(i) {
            Some(c) => c,
            None => return,
        },
        PickInto::FaceOutline => &mut form.face_outline,
        PickInto::Limit => match crate::manufacture_boundary_form::picks_mut(form) {
            Some(list) => list,
            None => return,
        },
        _ => &mut form.geometry,
    };
    if want == Geometry::Surface {
        *list = picked.refs;
    } else if picked.refs.iter().all(|r| list.contains(r)) {
        list.retain(|g| !picked.refs.contains(g));
        // Said, since a click meant only to look at a hole takes it out as well.
        if into_geometry {
            form.plain_note = Some(tr!("ui.cam_op_taken_out").to_string());
            form.note.clone_from(&form.plain_note);
        }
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
        if want == Geometry::Surface {
            text_to_face(app, form);
        }
    }
}

/// Sets what a probing measures by the part's picked faces, when those changed since it was last
/// set or read (George, 2026-12-26: "it should be able to determine that from the faces I select").
/// Faces on the stock and the fixtures are read in `manufacture_probe_pick`.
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

/// Engraved text kept on a spot: which point of its box sits where, and the Start X and Y that
/// gave, so a start typed since lets go of it.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldText {
    pub held: Held,
    pub start: [f64; 2],
}

/// How near (mm) Start X and Y must read to where the held spot put them to still be on it.
const START_TOL: f64 = 1e-3;

/// Put the text on the face just picked (George, 2026-12-23: picking a face snaps to its middle):
/// its middle on the face's middle, or where the face was clicked when the middle is in an opening
/// or a notch. A click on the text's own box is no new pick of the face under it.
fn text_to_face(app: &SolveApp, form: &mut OperationForm) {
    let Some(face) = form.geometry.first().cloned() else { return };
    let doc = &app.session.doc;
    let (size, angle) = form.text_size(doc).unwrap_or(([0.0; 2], 0.0));
    let clicked = app.session.selection.iter().find_map(|item| match item {
        Sel::Face { point, .. } => design_to_plane(&app.session, &form.setup, form.plane(), *point),
        _ => None,
    });
    if let Some(p) = clicked
        && form.text_face.as_ref() == Some(&face)
        && form.engrave(doc).is_ok_and(|e| crate::manufacture_engrave_view::on_box(&e, [p[0], p[1]]))
    {
        return;
    }
    let Ok(st) = app.session.world_state() else { return };
    let Some(on) = face_spots(&st, &app.session, &form.setup, form.plane(), &face, angle) else { return };
    let Some(middle) = on.spots.middle() else { return };
    form.text_face = Some(face);
    let at = match clicked {
        _ if on.middle_on_face => middle,
        Some(p) => [p[0], p[1]],
        None => {
            form.note = Some(tr!("ui.cam_engrave_middle_open").to_string());
            middle
        }
    };
    form.hold_text(doc, Held::center(at), size, angle);
}

/// A saved engraving opened again stays centered on its face when it was: the text it is changed
/// to keeps the middle.
fn hold_saved_text(app: &SolveApp, form: &mut OperationForm) {
    let Some(face) = form.geometry.first().cloned() else { return };
    form.text_face = Some(face.clone());
    let Ok(e) = form.engrave(&app.session.doc) else { return };
    let Some((size, angle)) = form.text_size(&app.session.doc) else { return };
    let Ok(st) = app.session.world_state() else { return };
    let Some(middle) = face_spots(&st, &app.session, &form.setup, form.plane(), &face, angle).and_then(|on| on.spots.middle()) else { return };
    let held = Held::center(middle);
    let start = held.start(size, angle);
    if (0..2).all(|i| (start[i] - e.start[i]).abs() <= START_TOL) {
        form.text_held = Some(HeldText { held, start: e.start });
    }
}

/// The ball or corner radius of the form's tool (mm, 0 for a flat one), where the bottom it is given hangs on it:
/// Flow and Blend finish the whole of the picked faces, and a round end touches a slope above its
/// tip, so the tip goes under a countersink's bottom edge.
pub(crate) fn tip_radius(p: &Manufacture, form: &OperationForm) -> Option<f64> {
    if !form.bottom_under_picks() || form.geometry.is_empty() {
        return None;
    }
    p.tool(&form.tool).map(|t| solidcraft_cam_library::cusp::round_end(t, 0.0).unwrap_or(0.0))
}

/// Read how low the walls under a contour's picked edges or faces go, and the highest floor one of
/// the edges' walls stands on, once for the picks, the plane and the design: a long outline has
/// hundreds of edges, and its other rows measure the picks again.
fn read_walls_foot(app: &SolveApp, form: &mut OperationForm) {
    let faces = crate::manufacture_contour_outline::picked_faces(form);
    if form.strategy != StrategyChoice::Contour || (form.geometry.is_empty() && faces.is_empty()) {
        (form.walls_foot, form.higher_floor, form.walls_read) = (None, None, None);
        return;
    }
    let by = json!({"setup": form.setup, "plane": form.plane(), "edges": form.geometry, "faces": faces});
    let key = (app.session.uid, app.session.revision, String::new(), by);
    if form.walls_read.as_ref() == Some(&key) {
        return;
    }
    use solidcraft_engine::cmd::manufacture_plane::{faces_foot, highest_foot, walls_foot};
    let st = app.session.world_state().ok();
    let (st, s, setup, plane) = (st.as_deref(), &app.session, &form.setup, form.plane());
    let foot = |st| if faces.is_empty() { walls_foot(st, s, setup, plane, &form.geometry) } else { faces_foot(st, s, setup, plane, faces) };
    let (walls_foot, higher_floor) = (st.and_then(foot), st.and_then(|st| highest_foot(st, s, setup, plane, &form.geometry)));
    (form.walls_foot, form.higher_floor) = (walls_foot, higher_floor);
    form.walls_read = Some(key);
}

/// The form of a saved toolpath as it opens: what was selected in the view before is no pick for
/// it, and its holes have their sizes. Its heights stay as saved.
pub(crate) fn opened_again(app: &mut SolveApp, form: &mut OperationForm) {
    if form.kept_kind.is_some() {
        return;
    }
    if !app.session.selection.is_empty() {
        let _ = app.run("select.set", json!({"items": []}));
    }
    read_walls_foot(app, form);
    if (form.strategy.geometry() == Geometry::Holes || form.strategy == StrategyChoice::Chamfer) && !form.geometry.is_empty() {
        measure_with(app, form, false);
    }
}

/// Fill the heights from the exact geometry (`cam.geometry.measure`). Where that command is not
/// there or refuses, the heights stay as they are for the person to type.
pub(crate) fn measure(app: &mut SolveApp, form: &mut OperationForm) {
    let heights = form.strategy.has_passes() || form.strategy == StrategyChoice::Engrave;
    measure_with(app, form, heights);
}

/// [`measure`], the sizes of the holes alone without `heights`.
fn measure_with(app: &mut SolveApp, form: &mut OperationForm, heights: bool) {
    // Holes are measured for their sizes even where the heights come from elsewhere.
    let sizes = form.strategy.geometry() == Geometry::Holes;
    read_side(app, form);
    // The measured answer holds no size for an edge: the holes' own, for "same diameter".
    if form.strategy == StrategyChoice::Chamfer {
        form.diameters = chamfer_holes::picked_diameters(app, form);
    }
    if !(heights || sizes) || solidcraft_engine::find_command("cam.geometry.measure").is_none() {
        return;
    }
    let outline = crate::manufacture_contour_outline::on(form);
    let refs = if outline { crate::manufacture_contour_outline::measured_faces(app, form) } else { form.geometry.clone() };
    let mut params = json!({"setup": form.setup, "refs": refs});
    if let (Some((origin, x_axis, z_axis)), Some(o)) = (form.plane(), params.as_object_mut()) {
        o.insert("work_plane".into(), json!({"origin": origin, "x_axis": x_axis, "z_axis": z_axis}));
    }
    form.measured_for = tip_radius(&app.session.doc.manufacture, form);
    if let (Some(r), Some(o)) = (form.measured_for, params.as_object_mut()) {
        o.insert("tip_radius".into(), json!(r));
    }
    read_walls_foot(app, form);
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
pub(crate) const DRILL_FITS: f64 = 0.01;

/// A new drilling picks every hole of its tool's size (George, 2026-12-07: the holes for the
/// tool, in one operation), once per tool and way it looks, while its holes are empty or still
/// that pick; holes picked by hand are never replaced.
pub(crate) fn holes_for_tool(app: &mut SolveApp, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Drill || form.editing.is_some() || form.kept_kind.is_some() || form.tool.is_empty() {
        return;
    }
    // A chamfering tool's size says nothing of the holes': holes picked by the drill's size go.
    if form.hole_chamfer {
        if form.auto_holes {
            form.geometry.clear();
            form.auto_holes = false;
        }
        form.auto_holes_for = None;
        return;
    }
    form.auto_holes_none &= form.geometry.is_empty();
    let looks = format!("{:?}", (app.session.doc.manufacture.setup(&form.setup).map(|s| &s.wcs), form.plane()));
    let turned = match &form.auto_holes_for {
        Some((tool, way)) if *tool == form.tool && *way == looks => return,
        Some((tool, _)) => *tool == form.tool,
        None => false,
    };
    form.auto_holes_for = Some((form.tool.clone(), looks));
    // Turned with the same tool, a list emptied by hand stays empty.
    if !(form.auto_holes || form.geometry.is_empty() && (!turned || form.auto_holes_none)) {
        return;
    }
    let Some(tool) = app.session.doc.manufacture.tool(&form.tool).filter(|t| t.diameter > 0.0).cloned() else { return };
    let taps = tool.kind == ToolKind::Tap;
    // The holes' own size: a tap's is its tap drill's.
    let sizes = if taps { tap_holes::tap_drill_range(&tool) } else { Some((tool.diameter - DRILL_FITS, tool.diameter + DRILL_FITS)) };
    let holes = all_holes(app, form);
    let st = app.session.world_state().ok();
    let fits = |r: &str, h: f64| match &st {
        Some(st) if taps => tap_holes::is_for(st, r, h, &tool),
        _ => sizes.is_some_and(|(least, most)| (least..=most).contains(&h)),
    };
    form.geometry = holes.into_iter().filter(|(r, h)| fits(r, *h)).map(|(r, _)| r).collect();
    drop(st);
    measure(app, form);
    form.auto_holes = !form.geometry.is_empty();
    form.auto_holes_none = !form.auto_holes;
    let shown = |mm: f64| length_input::shown(&app.session.doc, mm);
    let limit = |mm: f64| limit_text(&app.session.doc, mm, true);
    let size = shown(tool.diameter);
    // A tap's guess is a thing to see; holes found, and that there are none, are told in the hover.
    if form.auto_holes {
        form.note = picked_by_size(app, form, &tool);
        form.auto_holes_said = said_for_tool(form, taps, &size);
    } else {
        let tilted = sizes.and_then(|(least, most)| {
            let st = app.session.world_state().ok()?;
            let (mid, within) = ((least + most) / 2.0, (most - least) / 2.0);
            solidcraft_engine::cmd::manufacture_plane::tilted_hole(&st, &app.session, &form.setup, form.plane(), mid, within)
        });
        form.note = tilted.map(|t| {
            let size = match sizes {
                Some((least, most)) if taps => format!("{}–{}", limit(least), limit(most)),
                _ => size.clone(),
            };
            tr!("ui.cam_op_hole_for_tool_tilted", size = &size, angle = &tilt_words(t)).to_string()
        });
        // A tap with no pitch is for a person to put right.
        if sizes.is_none() {
            form.note = Some(tr!("ui.cam_op_tap_holes_no_pitch").to_string());
        }
        // No hole its size is nothing wrong: the empty Holes row asks for them, and says this in its hover.
        form.auto_holes_said = match (tilted, sizes) {
            (Some(_), _) | (None, None) => String::new(),
            (None, Some((least, most))) if taps => {
                tr!("ui.cam_op_no_hole_for_tap", size = &size, from = &limit(least), to = &limit(most)).to_string()
            }
            _ => tr!("ui.cam_op_no_hole_for_tool", size = &size).to_string(),
        };
    }
}

/// A hole size as a box or a line shows it. One `worked_out`, an end of a tap's range, has four places
/// in inches and three in millimetres.
pub(crate) fn limit_text(doc: &Document, mm: f64, worked_out: bool) -> String {
    let step = if length_input::unit(doc) == "in" { 25.4e-4 } else { 1e-3 };
    length_input::shown(doc, if worked_out { (mm / step).round() * step } else { mm })
}

/// What is said in sight of a tap's holes picked by their size and not by a thread marked in the
/// design: a screw's clearance hole can be the next tap's drill size (a #6's free fit, #10-24).
fn picked_by_size(app: &SolveApp, form: &OperationForm, tool: &Tool) -> Option<String> {
    if tool.kind != ToolKind::Tap {
        return None;
    }
    let st = app.session.world_state().ok()?;
    let count = form.geometry.iter().filter(|r| tap_holes::marked_for(&st, r, tool).is_none()).count();
    (count > 0).then(|| tr!("ui.cam_op_tap_holes_by_size", count = &count.to_string()).to_string())
}

/// What the picks' row says in its hover of the holes a new drilling picked by itself.
fn said_for_tool(form: &OperationForm, taps: bool, size: &str) -> String {
    let count = form.geometry.len().to_string();
    if taps {
        tr!("ui.cam_op_holes_for_tap", count = &count, size = size).to_string()
    } else {
        tr!("ui.cam_op_holes_for_tool", count = &count, size = size).to_string()
    }
}

/// Reads [`OperationForm::widest_hole`] for a type that works holes wider than its tool.
fn read_widest_hole(app: &mut SolveApp, form: &mut OperationForm) {
    let holes = form.strategy.geometry() == Geometry::Holes && form.strategy != StrategyChoice::Drill;
    let wants = (holes || form.strategy == StrategyChoice::Chamfer) && form.kept_kind.is_none();
    if !wants || form.widest_hole.is_some_and(|(of, _)| of == (form.strategy, form.internal)) {
        return;
    }
    form.widest_hole = Some(((form.strategy, form.internal), widest_round(app, form)));
}

/// The smallest (for a chamfer) and the widest of [`all_holes`] (of the bosses, where those are cut), read straight off the round walls' surfaces: this is asked as the
/// form opens, so it doesn't measure them.
fn widest_round(app: &SolveApp, form: &OperationForm) -> [f64; 2] {
    use solidcraft_engine::cmd::manufacture_toolpath::{go_round, rounds_inside};
    let chamfer = form.strategy == StrategyChoice::Chamfer;
    let none = [f64::INFINITY, 0.0];
    let Ok(st) = app.session.world_state() else { return none };
    let Some(setup) = app.session.doc.manufacture.setup(&form.setup) else { return none };
    let [mut least, mut widest] = none;
    // The walls that open the form's way, for a chamfer to be asked whether they go all the way round.
    let mut open: Vec<(String, f64)> = Vec::new();
    for (name, body) in setup.part_bodies.iter().filter_map(|n| Some((n, st.body(n)?))) {
        let (faces, sizes): (Vec<usize>, Vec<f64>) = (0..body.body.face_count())
            .filter_map(|face| match solidcraft_engine::cmd::manufacture_true_shape::face_surface(&body.body, face)? {
                solidcraft_kernel::FaceSurface::Cylinder { radius, .. } => Some((face, 2.0 * radius)),
                _ => None,
            })
            .filter(|(face, _)| face_level(&st, &app.session, &form.setup, form.plane(), name, *face) == FaceLevel::Along)
            .unzip();
        let names = solidcraft_engine::doc::naming::face_names(body);
        for ((face, size), inside) in faces.iter().zip(sizes).zip(rounds_inside(body, &faces)) {
            if inside == Some(!(form.internal || chamfer)) {
                continue;
            }
            if !chamfer {
                (least, widest) = (least.min(size), widest.max(size));
            } else if let Some(n) = names.get(*face) {
                open.push((format_geometry_ref(name, n), size));
            }
        }
    }
    let refs: Vec<&str> = open.iter().map(|(r, _)| r.as_str()).collect();
    let round = go_round(&st, &app.session, &form.setup, form.plane(), &refs);
    for ((_, size), _) in open.iter().zip(round).filter(|(_, round)| *round) {
        (least, widest) = (least.min(*size), widest.max(*size));
    }
    [least, widest]
}

/// How close two hole diameters must be to count as the same size, mm.
const HOLE_SIZE_TOL: f64 = 0.001;

/// Every hole in the setup's part bodies the strategy can take, with its diameter, as
/// `cam.geometry.measure` reads them.
pub(crate) fn all_holes(app: &mut SolveApp, form: &OperationForm) -> Vec<(String, f64)> {
    use solidcraft_engine::cmd::manufacture_toolpath::{WallSide, wall_sides};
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
        let at = Level { session: &app.session, state: &st, setup: &form.setup, plane: form.plane(), walls: false, climbs: false, uprights: false };
        let walls: Vec<Sel> = faces
            .into_iter()
            .filter(|f| {
                matches!(f, Sel::Face { body, index, .. } if face_level(&st, &app.session, &form.setup, form.plane(), body, *index) == FaceLevel::Along)
            })
            .collect();
        // A wall in two halves is one hole.
        let mut refs = refs_from_selection(&at, &whole_holes(&st, &walls, &form.geometry), Geometry::Holes).refs;
        // A boss, or an outside corner's round, is no hole; bosses are asked for by one picked.
        let want = if on_bosses(form) { WallSide::Boss } else { WallSide::Hole };
        let mut sides = wall_sides(&st, &app.session, &form.setup, form.plane(), &refs).into_iter();
        refs.retain(|_| sides.next().flatten() == Some(want));
        refs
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

/// What [`read_side`] reads: the design's revision, the work plane and the picks.
type SideKey = (u64, Option<Plane>, Vec<String>);

/// Works out from the picked walls whether a Bore or a Thread Mill cuts inside holes or round
/// bosses, so nobody has to say it. One toolpath does one of the two: walls of the other kind picked
/// beside them go out again, and the note says so. Those a saved toolpath came with stay.
fn read_side(app: &SolveApp, form: &mut OperationForm) {
    use solidcraft_engine::cmd::manufacture_toolpath::{WallSide, wall_sides};
    if !matches!(form.strategy, StrategyChoice::Bore | StrategyChoice::ThreadMill) || form.kept_kind.is_some() {
        form.side_read = None;
        return;
    }
    let (revision, plane) = (app.session.revision, form.plane().copied());
    if form.side_read.as_ref().is_some_and(|(r, p, g)| *r == revision && *p == plane && *g == form.geometry) {
        return;
    }
    let Ok(st) = app.session.world_state() else { return };
    let opened = form.side_read.is_none() && form.editing.is_some();
    let before = match form.side_read.take() {
        Some((_, _, picks)) => picks,
        None if form.editing.is_some() => form.geometry.clone(),
        None => Vec::new(),
    };
    let sides = wall_sides(&st, &app.session, &form.setup, plane.as_ref(), &form.geometry);
    let known = |old: bool| {
        let mut of = form.geometry.iter().zip(&sides).filter(|(r, _)| !old || before.contains(r));
        of.find_map(|(_, s)| *s)
    };
    let side = known(true).or_else(|| known(false));
    form.side_asked = side.is_none() && !form.geometry.is_empty();
    if let Some(side) = side {
        let internal = side == WallSide::Hole;
        if internal != form.internal {
            form.internal = internal;
            form.thread_series = 0;
            // Saved to cut the other kind: never turned round without a word.
            if opened {
                form.note = Some(if internal { tr!("ui.cam_op_side_now_holes") } else { tr!("ui.cam_op_side_now_bosses") }.to_string());
            }
        }
        let picks = form.geometry.len();
        let mut each = sides.iter();
        form.geometry.retain(|r| each.next().copied().flatten().is_none_or(|s| s == side) || before.contains(r));
        let out = (picks - form.geometry.len()).to_string();
        if form.geometry.len() < picks {
            let said = if internal { tr!("ui.cam_op_bosses_left_out", count = &out) } else { tr!("ui.cam_op_holes_left_out", count = &out) };
            form.note = Some(said.to_string());
        }
    }
    form.side_read = Some((revision, plane, form.geometry.clone()));
}

/// Whether the form's round walls are bosses.
pub(crate) fn on_bosses(form: &OperationForm) -> bool {
    matches!(form.strategy, StrategyChoice::Bore | StrategyChoice::ThreadMill) && !form.internal
}

/// Add to the picks every hole whose diameter passes `keep`.
pub(crate) fn add_holes(app: &mut SolveApp, form: &mut OperationForm, keep: impl Fn(f64) -> bool) {
    if form.strategy == StrategyChoice::Chamfer {
        return chamfer_holes::add_by_diameter(app, form, keep);
    }
    let before = form.geometry.len();
    for (r, d) in all_holes(app, form) {
        if keep(d) && !form.geometry.contains(&r) {
            form.geometry.push(r);
        }
    }
    let none = form.geometry.len() == before;
    measure(app, form);
    // The ones that came in are listed: only a press that found none has something to say.
    form.note = none
        .then(|| if on_bosses(form) { tr!("ui.cam_op_bosses_added", count = "0") } else { tr!("ui.cam_op_holes_added", count = "0") }.to_string());
}

/// Whether a toolpath of the job taps or thread mills the hole `pick`.
fn threaded_in_job(doc: &Document, pick: &String) -> bool {
    use solidcraft_engine::doc::manufacture::model::{DrillCycle, OperationKind, Strategy};
    doc.manufacture.setups.iter().flat_map(|s| &s.operations).filter(|o| !o.suppressed).any(|o| {
        let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = &o.kind else { return false };
        match strategy {
            Strategy::Drill { cycle: DrillCycle::Tap { .. }, holes, .. } | Strategy::ThreadMill { internal: true, holes, .. } => holes.contains(pick),
            _ => false,
        }
    })
}

/// Whether the form's drill is too big for the hole of `row`: what its row says then, and the whole
/// sentence for its hover. Not of a drilling that only chamfers.
pub(crate) fn drill_too_big(doc: &Document, form: &OperationForm, row: &PickRow) -> Option<(String, String)> {
    use solidcraft_engine::cmd::manufacture_toolpath::{DrillFit, drill_fit};
    if form.strategy != StrategyChoice::Drill || form.hole_chamfer || row.kind != RowKind::Hole {
        return None;
    }
    let tool = doc.manufacture.tool(&form.tool).filter(|t| t.kind == ToolKind::Drill)?;
    let pick = row.refs.iter().find_map(|i| form.geometry.get(*i))?;
    let hole = form.diameters.iter().find(|(r, _)| r == pick).map(|(_, mm)| *mm)?;
    if drill_fit(tool.diameter, hole) == DrillFit::Fits {
        return None;
    }
    // The tap drill check judges the drill of a hole the job threads.
    if threaded_in_job(doc, pick) {
        return None;
    }
    let over = length_input::shown(doc, tool.diameter - hole);
    Some((
        tr!("ui.cam_op_row_drill_over", row = &row.label, over = &over).to_string(),
        tr!("ui.cam_op_tip_drill_over", drill = &length_input::shown(doc, tool.diameter), hole = &length_input::shown(doc, hole), over = &over)
            .to_string(),
    ))
}

/// What a Tool axis row asks of the work plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaneChange {
    /// Make it from the selected flat face.
    Face,
    /// Lay X along the selected edge.
    Edge,
    /// Stand the tool where the typed rotary angles put it.
    Angles,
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

/// [`OperationForm::take_plane`], keeping the picked holes that run along the new tool axis: a bore
/// picked before the face it is square to is still the bore meant.
fn turn_to(app: &SolveApp, form: &mut OperationForm, orientation: usize, plane: Option<Plane>) {
    let picked = form.geometry.clone();
    form.take_plane(&app.session.doc, orientation, plane);
    if form.strategy.geometry() != Geometry::Holes || picked.is_empty() || !form.geometry.is_empty() {
        return;
    }
    let Ok(st) = app.session.world_state() else { return };
    let along = |reference: &String| {
        let (Some(body), name) = parse_geometry_ref(reference) else { return false };
        let face = st.body(body).and_then(|b| solidcraft_engine::doc::naming::face_names(b).iter().position(|n| n == name));
        face.is_some_and(|f| face_level(&st, &app.session, &form.setup, form.plane(), body, f) == FaceLevel::Along)
    };
    let kept: Vec<String> = picked.iter().filter(|r| along(r)).cloned().collect();
    if kept.len() == picked.len() {
        form.note = None;
    }
    form.geometry = kept;
}

/// Make, change or check the form's work plane through `cam.work_plane`. A refusal (not a flat
/// face, an edge along the tool axis) is kept in `plane_note` and the plane stays as it was; a
/// plane the machine can't turn to is taken, with why shown in red.
pub(crate) fn pick_plane(app: &mut SolveApp, form: &mut OperationForm, change: PlaneChange) {
    let Ok(st) = app.session.world_state() else { return };
    let (mut face, mut edge, mut flip) = (form.plane_face.clone(), form.plane_x_edge.clone(), form.plane_flip);
    let mut angles = form.plane_by_angles;
    match change {
        PlaneChange::Face => match first_pick(&st, &app.session.selection, false) {
            Some(f) => {
                face = Some(f);
                angles = None;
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
        PlaneChange::Angles => {
            let doc = &app.session.doc;
            let read = |text: &String| form.eval(doc, text, ValueKind::Angle).ok().map(|v| (v.to_degrees() * 1e9).round() / 1e9);
            let read = form.plane_angles.each_ref().map(read);
            let [Some(first), Some(second)] = read else {
                form.plane_note = Some(tr!("ui.cam_op_axis_unread").to_string());
                form.plane_angles = form.plane_angles_set.clone();
                return;
            };
            if form.pick_into == PickInto::PlaneFace {
                form.pick_into = PickInto::Geometry;
            }
            if [first, second] == [0.0, 0.0] {
                to_setup_axis(app, form);
                return;
            }
            angles = Some([first, second]);
            face = None;
            edge = None;
            flip = false;
        }
        PlaneChange::WcsX => edge = None,
        PlaneChange::Flip => flip = !flip,
        PlaneChange::Check => {}
    }
    let params = match (&face, form.work_plane) {
        _ if angles.is_some() && change != PlaneChange::Check => json!({"setup": form.setup, "angles": angles, "x_edge": edge, "flip": flip}),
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
            form.plane_by_angles = angles;
            form.plane_info = Some(plane_info(&answer));
            form.plane_out_of_reach = answer.get("reachable").and_then(Value::as_bool) == Some(false);
            let upright = angles.is_some() && z[2] > 1.0 - 1e-9;
            form.plane_note = upright.then(|| tr!("ui.cam_op_axis_upright").to_string());
            if angles.is_none() {
                form.plane_angles = angle_texts(&answer);
            }
            form.plane_angles_set = form.plane_angles.clone();
            turn_to(app, form, 1, Some((o, x, z)));
            if change != PlaneChange::Check {
                measure(app, form);
            }
        }
        Err(e) => {
            form.plane_angles = form.plane_angles_set.clone();
            form.plane_note = Some(e);
        }
    }
}

/// The tool axis back to the setup's own.
fn to_setup_axis(app: &mut SolveApp, form: &mut OperationForm) {
    form.plane_note = None;
    turn_to(app, form, 0, None);
    form.pick_into = PickInto::Geometry;
    measure(app, form);
}

/// The rotary angles of a `cam.work_plane` answer for the form's boxes; empty where the machine
/// can't stand the tool so.
fn angle_texts(answer: &Value) -> [String; 2] {
    let turns = answer.get("rotary").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let text = |p: &Value| p.get("degrees").and_then(Value::as_f64).map(|d| trim_number((d * 1e4).round() / 1e4)).unwrap_or_default();
    match turns {
        [.., first, second] => [text(first), text(second)],
        _ => Default::default(),
    }
}

enum Press {
    None,
    /// The tool axis back to the setup's.
    SetupAxis,
    Plane(PlaneChange),
    Clear,
    /// Take the picks of this pick list row out (a whole loop at once).
    Remove(usize),
    /// Add every hole the diameter of one already picked.
    SameDiameter(crate::manufacture_same_size::Asked),
    /// Add every hole whose diameter is in the typed range.
    DiameterRange,
    /// Take the holes of this tap size on the part, in place of the last one's; `None`: of none.
    TapSize(Option<usize>),
    PickInto(PickInto),
    Tool(String),
    /// Give the tool this stick-out and flute length, mm, in every toolpath that has it.
    ToolSizes([f64; 2]),
    /// A tool from one of the shop's libraries, to bring into the job and use.
    LibraryTool(Value),
    /// Take the tool, and open its own form.
    EditTool(crate::manufacture_tool_choice::Picked),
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

/// Rows that are gray unless `on`, and then say `why` on hover: a gray box shows no hover of its own.
fn gray_unless<R>(ui: &mut egui::Ui, on: bool, why: &str, add: impl FnOnce(&mut egui::Ui) -> R) {
    let rect = ui.add_enabled_ui(on, add).response.rect;
    if !on {
        ui.interact(rect, ui.next_auto_id().with("cam_op_gray"), egui::Sense::hover()).backing_on_hover_text(why);
    }
}

/// A button on a row of its own, which says on hover what it does (George, 2026-12-05).
pub(crate) fn action(ui: &mut egui::Ui, key: &str, label: &str, help: &str) -> bool {
    tip(ui, help, |ui| ui_kit::action_row(ui, key, label))
}

/// The button that takes every pick off, with a bin: the setup's "Clear" row, a room round the
/// fixtures, reads the same.
pub(crate) fn clear_action(ui: &mut egui::Ui, key: &str) -> bool {
    ui_kit::with_label_icons(ui, |_| Some("delete"), |ui| action(ui, key, tr!("ui.cam_op_clear"), tr!("ui.cam_op_tip_clear")))
}

/// A tick box with a long line (light cuts, stock left on another toolpath): in a narrow panel it wraps and never
/// ends in "…" before the number (Verify Vera).
pub(crate) fn light_cuts_row(ui: &mut egui::Ui, text: &str, on: &mut bool) -> egui::Response {
    ui.scope(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        ui_kit::checkbox(ui, text, on)
    })
    .inner
}

/// The pick rows of a contour's loops whose side is a guess, for their walls don't tell it.
fn unread_loops(form: &OperationForm) -> Vec<usize> {
    if form.strategy != StrategyChoice::Contour || form.contour_open_chain {
        return Vec::new();
    }
    let unread = |r: &PickRow| r.refs.iter().filter_map(|i| form.geometry.get(*i)).any(|pick| form.unread_sides.contains(pick));
    form.shown.rows.iter().enumerate().filter(|(_, r)| unread(r)).map(|(i, _)| i).collect()
}

/// Whether the section or line `key` has a line in orange or red in it, for its folded band to say.
fn warns(doc: &Document, form: &OperationForm, key: &str) -> bool {
    use crate::manufacture_height_from::lost;
    let plane = || form.plane_out_of_reach || form.plane_note.is_some();
    match key {
        "tool" => form.shop_feeds.unreachable() || form.tap_feed_note(doc).is_some() || orientation_on_form(doc, form) && plane(),
        "cut" => {
            let fit = tool_fit_lines(doc, form).iter().any(|(_, tone)| *tone != ui_kit::StatusTone::Dim);
            fit || form.note.is_some() || !unread_loops(form).is_empty()
        }
        "depth" if form.strategy == StrategyChoice::Drill => form.not_a_drill(doc).is_some() || lost(form, Height::Top),
        "depth" => lost(form, Height::Top) || lost(form, Height::Bottom),
        "size" => match form.strategy {
            StrategyChoice::Chamfer => chamfer_angle_off(doc, form).is_some(),
            StrategyChoice::ThreadMill => {
                let thread = form.thread.trim();
                !thread.is_empty() && named_thread(thread).is_none_or(|t| !on_side(&t, form.internal))
            }
            StrategyChoice::Engrave => form.engrave_warning(doc).is_some(),
            _ => false,
        },
        "clearance" if form.strategy.has_passes() => {
            let unsure = || form.clear.answer().is_some_and(|c| !crate::manufacture_clear_heights::unsure(c).is_empty());
            lost(form, Height::Clearance) || lost(form, Height::Retract) || unsure()
        }
        _ => false,
    }
}

/// The names of the compensations `strategy` offers, in the list's order; Computer alone (or
/// none) where there is nothing to choose.
pub(crate) fn compensation_names(strategy: StrategyChoice) -> Vec<&'static str> {
    let names = [
        tr!("ui.cam_op_compensation_computer"),
        tr!("ui.cam_op_compensation_wear"),
        tr!("ui.cam_op_compensation_inverse"),
        tr!("ui.cam_op_compensation_control"),
    ];
    names.into_iter().take(strategy.compensations().len()).collect()
}

/// The form: the toolpath's name and type, then its sections, then what is rarely changed on lines
/// that open (George, 2026-12-26, "I like it" on the drawings).
fn draw(app: &SolveApp, ui: &mut egui::Ui, program: &Value, form: &mut OperationForm) -> Press {
    let p = program_of(program);
    if form.choosing != Choosing::No {
        let now = (form.choosing == Choosing::Change).then_some(form.strategy);
        return layout::pick_type(ui, now, &mut form.find_type).map_or(Press::None, Press::Strategy);
    }
    let mut press = Press::None;
    if form.kept_kind.is_none() {
        if layout::header(ui, form) {
            press = Press::ChangeType;
        }
    } else {
        tip(ui, tr!("ui.cam_op_tip_name"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_name"), &mut form.name, tr!("ui.cam_op_name_hint")));
        ui_kit::status_line(ui, tr!("ui.cam_op_no_form"), ui_kit::StatusTone::Dim);
    }
    // The box pointed at or typed in lights its size in the drawing, which is over the boxes: the
    // drawing shows the one of the frame before.
    let mut hot = None;
    let unit = length_input::unit(&app.session.doc);
    // Only a box being typed in has a list, so nothing is worked out for a form just looked at.
    let sizes = match p.tool(&form.tool) {
        Some(tool) if ui.memory(|m| m.focused().is_some()) => tool_suggestions(&app.session.doc, tool),
        _ => Vec::new(),
    };
    let math = crate::manufacture_formula_boxes::shown_values(app, ui.ctx(), form);
    let rows = crate::params_dialog::with_tool_sizes(ui, sizes, |ui| {
        ui_kit::with_math_values(ui, math, |ui| {
            ui_kit::with_one_label_column(ui, "cam_op_rows", |ui| ui_kit::with_own_unit(ui, unit, |ui| draw_sections(app, ui, &p, form, &mut hot)))
        })
    });
    if form.hot != hot {
        form.hot = hot;
        ui.ctx().request_repaint();
    }
    if matches!(rows, Press::None) { press } else { rows }
}

/// The form's sections and the lines under them.
fn draw_sections(app: &SolveApp, ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm, hot: &mut Option<CutDim>) -> Press {
    let doc = &app.session.doc;
    let mut press = Press::None;
    let mut take = |new: Press| {
        if !matches!(new, Press::None) {
            press = new;
        }
    };

    // Speeds and feeds change on nearly every toolpath, so they are at the top, by the tool they
    // go with (George, 2026-12-23).
    crate::manufacture_rows::first_section(ui.ctx());
    let comp = crate::manufacture_comp::has_button(form);
    let (open, band) = layout::tool_band(ui, comp, || warns(doc, form, "tool"));
    if comp {
        crate::manufacture_comp::button(ui, doc, form, band);
    }
    // Folded away with an angle just typed: it counts as left.
    if !open && crate::manufacture_tool_axis::typed(form) {
        take(Press::Plane(PlaneChange::Angles));
    }
    if open {
        // Probes for probing, anything else for cutting.
        let strategy = if form.kept_kind.is_some() { StrategyChoice::Face } else { form.strategy };
        match crate::manufacture_tool_choice::row(ui, doc, p, form, strategy) {
            Some(crate::manufacture_tool_choice::Picked::Job(id)) => take(Press::Tool(id)),
            Some(crate::manufacture_tool_choice::Picked::Shop(tool)) => take(Press::LibraryTool(tool)),
            Some(crate::manufacture_tool_choice::Picked::Edit(tool)) => take(Press::EditTool(*tool)),
            None => {}
        }
        if form.kept_kind.is_some() || !form.strategy.is_probe() {
            if let Some(sizes) = crate::manufacture_stick_out::rows(app, ui, form) {
                take(Press::ToolSizes(sizes));
            }
            draw_feeds(app, ui, form);
        }
        if form.kept_kind.is_none() && orientation_on_form(doc, form) {
            use crate::manufacture_tool_axis::Asked;
            match crate::manufacture_tool_axis::rows(doc, ui, form) {
                Some(Asked::Pick(into)) => take(Press::PickInto(into)),
                Some(Asked::Clear) => take(Press::SetupAxis),
                Some(Asked::Plane(change)) => take(Press::Plane(change)),
                None => {}
            }
        }
    } else if form.kept_kind.is_some() || !form.strategy.is_probe() {
        // Folded away, they still follow the tool and each other, and no box is being typed in.
        form.links.unread = [None, None];
        form.follow_speed(doc);
        layout::link_speeds(doc, form);
    }
    if form.kept_kind.is_some() {
        return press;
    }

    form.hover_row = None;
    form.hole_boxes = None;
    if form.strategy.geometry() != Geometry::None {
        let what = match form.strategy.geometry() {
            Geometry::Holes if on_bosses(form) => tr!("ui.cam_op_row_bosses"),
            Geometry::Holes => tr!("ui.cam_op_section_holes"),
            _ if form.strategy.is_probe() => tr!("ui.cam_op_section_probe"),
            _ => tr!("ui.cam_op_section_cut"),
        };
        let picked = if form.strategy.geometry() == Geometry::Edges { picked_words(form) } else { String::new() };
        if layout::band(ui, "cut", what, &picked, || warns(doc, form, "cut")) {
            take(draw_geometry(app, ui, p, form));
            draw_cut_rows(ui, form);
            if form.strategy == StrategyChoice::Adaptive {
                from_outside_row(doc, ui, form);
            }
        }
    } else if form.strategy == StrategyChoice::Face && layout::band(ui, "cut", tr!("ui.cam_op_section_cut"), "", || warns(doc, form, "cut")) {
        face_outline_row(doc, ui, form);
    }

    if form.strategy.has_passes() {
        let (open, drawing) = layout::depth_band(ui, &layout::follows(doc, form), || warns(doc, form, "depth"));
        if open {
            if drawing {
                layout::depth_drawing(ui, form, doc);
            }
            take(draw_heights(doc, ui, form, hot));
            if form.strategy == StrategyChoice::Bore && form.internal {
                bore_through_row(ui, form);
            }
        }
        if layout::band(ui, "passes", tr!("ui.cam_op_section_passes"), "", || false) {
            draw_passes(doc, p, ui, form, hot);
            single_rows(doc, p, ui, form);
        }
    } else if form.strategy == StrategyChoice::Drill {
        let (open, drawing) = layout::depth_band(ui, "", || warns(doc, form, "depth"));
        if open {
            if drawing {
                layout::depth_drawing(ui, form, doc);
            }
            take(draw_drill_depths(doc, ui, form, hot));
            single_rows(doc, p, ui, form);
        }
    } else {
        let how = if form.strategy.is_probe() { tr!("ui.cam_op_section_touch") } else { tr!("ui.cam_op_section_size") };
        if layout::band(ui, "size", how, "", || warns(doc, form, "size")) {
            draw_strategy(app, ui, p, form);
            single_rows(doc, p, ui, form);
        }
    }
    take(draw_lines(doc, ui, form));
    press
}

/// The line `key` of the form: closed it says what is in it, `summary`; true while it is open.
fn fold_line(ui: &mut egui::Ui, key: &str, name: &str, summary: &str) -> bool {
    fold_line_warned(ui, key, name, summary, || false)
}

/// [`fold_line`] with a mark on it while it is closed, where something in it `warns`.
fn fold_line_warned(ui: &mut egui::Ui, key: &str, name: &str, summary: &str, warns: impl FnOnce() -> bool) -> bool {
    let key = format!("cam_op_{key}");
    let warns = crate::manufacture_rows::is_folded(ui.ctx(), &key) && warns();
    crate::manufacture_rows::gap_after_open(ui);
    let open = crate::manufacture_rows::fold(ui, &key, crate::manufacture_label_icons::for_label(name), name, summary, warns);
    crate::manufacture_rows::drawn_open(ui, open);
    open
}

/// Every line of the form opened, for the tests.
#[cfg(test)]
pub(crate) fn open_lines(ctx: &egui::Context) {
    for key in ["tabs", "thread", "boundary", "groups", "holes", "tolerance", "lead", "probe", "clearance", "note", "sizes"] {
        crate::manufacture_rows::unfold(ctx, &format!("cam_op_{key}"));
    }
}

/// "on" or "off", for a line's summary.
fn on_off(on: bool) -> &'static str {
    if on { tr!("ui.cam_op_shop_on") } else { tr!("ui.cam_op_shop_off") }
}

/// Everything rarely changed, each on a line of its own that opens. One holding a value that is not
/// the shop's opens by itself, once (lean forms plan).
fn draw_lines(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Press {
    let mut press = Press::None;
    let s = form.strategy;
    let off = off_shop(doc, form);
    if !std::mem::replace(&mut form.lines_drawn, true) {
        crate::manufacture_rows::fold_once_opened(ui.ctx());
    }
    if !form.more_opened {
        for line in off.iter().filter_map(|(rare, _)| rare.line()) {
            crate::manufacture_rows::unfold_once(ui.ctx(), &format!("cam_op_{line}"));
            form.more_opened = true;
        }
    }
    if s == StrategyChoice::Contour {
        let count = match (&form.contour_tabs.picked, form.contour_tabs.on) {
            (_, false) => on_off(false).to_string(),
            (Some(places), _) => places.len().to_string(),
            (None, _) => form.contour_tabs.count.trim().to_string(),
        };
        if fold_line(ui, "tabs", tr!("ui.cam_op_tabs"), &count) {
            crate::manufacture_contour_tabs::draw(ui, form);
        }
    }
    // Folded away or not, a chamfer is no tapping.
    if s == StrategyChoice::Drill && form.hole_chamfer && CYCLES.get(form.cycle) == Some(&"tap") {
        form.cycle = 0;
    }
    if s == StrategyChoice::ThreadMill && fold_line(ui, "thread", tr!("ui.cam_op_line_thread"), form.major.trim()) {
        draw_thread_more(doc, ui, form, &off);
    }
    if s.is_3d() {
        let more = lines_3d(doc, ui, form, &off);
        if !matches!(more, Press::None) {
            press = more;
        }
    }
    if s.has_passes() {
        lead_line(doc, ui, form);
    }
    if s.is_probe() && fold_line(ui, "probe", tr!("ui.cam_op_line_probe"), form.probe_clearance.trim()) {
        draw_probe_more(doc, ui, form);
    }
    if form.keeps_off_fixtures() {
        let clearance = clearance_line(doc, ui, form);
        if !matches!(clearance, Press::None) {
            press = clearance;
        }
    }
    note_line(ui, form);
    press
}

/// What the person at the machine reads ahead of this toolpath, in the program and on the setup
/// sheet.
fn note_line(ui: &mut egui::Ui, form: &mut OperationForm) {
    let first = form.note_to_operator.trim().lines().next().unwrap_or_default().to_string();
    if !fold_line(ui, "note", tr!("ui.cam_op_line_note"), if first.is_empty() { tr!("ui.cam_op_note_none") } else { &first }) {
        return;
    }
    tip(ui, tr!("ui.cam_op_tip_note"), |ui| {
        let width = ui.available_width();
        let id = egui::Id::unique("cam_op_note");
        // Enter alone saves the form, as in its other boxes.
        ui_kit::note_field(ui, id, &mut form.note_to_operator, tr!("ui.cam_op_note_hint"), width, ui_kit::row_height() * 4.0);
        solidcraft_ui_registry::publish_handle("dialog:control:cam_op_note", ui.min_rect().center());
    });
    if let Some((end, _)) = form.note_to_operator.char_indices().nth(Operation::MAX_NOTE_CHARS) {
        form.note_to_operator.truncate(end);
    }
}

/// How the tool goes into and out of the cut.
fn lead_line(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let radius = form.lead_radius.trim();
    let summary = if form.ramp {
        tr!("ui.cam_op_line_lead_ramp", radius = radius, angle = form.ramp_angle.trim())
    } else {
        tr!("ui.cam_op_line_lead_plain", radius = radius)
    }
    .to_string();
    if !fold_line(ui, "lead", tr!("ui.cam_op_line_lead"), &summary) {
        return;
    }
    let halves = [ui_kit::Half::typed(ui, tr!("ui.cam_op_lead_radius"), 8, ""), ui_kit::Half::check(ui, tr!("ui.cam_op_row_ramp"))];
    ui_kit::pair_row(ui, &halves, |ui, i| match i {
        0 => lead_radius_row(doc, ui, form),
        _ => {
            my_defaults::row(doc, ui, form, Own::Ramp, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_ramp"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_row_ramp"), &mut form.ramp))
            });
        }
    });
    if form.ramp {
        my_defaults::row(doc, ui, form, Own::RampAngle, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_ramp_angle"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_ramp_angle"), &mut form.ramp_angle))
        });
    }
    if form.strategy.closes_on_a_wall() {
        overlap_row(doc, ui, form);
    }
}

fn overlap_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::Overlap, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_overlap"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_overlap"), &mut form.overlap))
    });
}

fn lead_radius_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::LeadRadius, |ui, form| {
        let hover = match form.strategy {
            StrategyChoice::Chamfer => tr!("ui.cam_op_tip_chamfer_lead_radius"),
            _ => tr!("ui.cam_op_tip_lead_radius"),
        };
        tip(ui, hover, |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_lead_radius"), &mut form.lead_radius))
    });
}

/// How far the tool stays off everything it does not cut.
fn clearance_line(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Press {
    let heights = form.strategy.has_passes();
    // With nothing on the table there is nothing to stay off.
    let fixtures = doc.manufacture.setup(&form.setup).is_none_or(|s| !s.workholding.is_empty() || !s.fixture_bodies.is_empty())
        || [Own::FixtureClearance, Own::FixtureFloor].into_iter().any(|own| my_defaults::chosen(doc, form, own));
    if !fixtures && !heights && form.strategy != StrategyChoice::Engrave {
        return Press::None;
    }
    let summary = match form.strategy {
        // Not numbers to go by while the vise is read: they may still go up.
        _ if [Height::Clearance, Height::Retract].iter().any(|h| form.still_reading(*h)) => tr!("ui.cam_op_height_reading").to_string(),
        _ if heights => format!("{}, {}", form.clearance.trim(), form.retract.trim()),
        StrategyChoice::Engrave => form.engrave_clearance.trim().to_string(),
        _ if form.fixture_clearance.trim() == form.fixture_floor.trim() => form.fixture_clearance.trim().to_string(),
        _ => format!("{}, {}", form.fixture_clearance.trim(), form.fixture_floor.trim()),
    };
    let name = if heights { tr!("ui.cam_op_line_clearance") } else { tr!("ui.cam_op_clearance") };
    let mut press = Press::None;
    if fold_line_warned(ui, "clearance", name, &summary, || warns(doc, form, "clearance")) {
        if heights && let Some(new) = clear_rows(doc, ui, form) {
            press = new;
        }
        if form.strategy == StrategyChoice::Engrave {
            my_defaults::row(doc, ui, form, Own::EngraveClearance, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_engrave_clearance"), |ui| {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_engrave_clearance"), &mut form.engrave_clearance)
                })
            });
        }
        if fixtures {
            tip(ui, tr!("ui.cam_op_tip_fixture_wall_floor"), |ui| {
                ui_kit::boxes_row(ui, tr!("ui.cam_op_row_fixtures"), &[tr!("ui.cam_op_unit_wall"), tr!("ui.cam_op_unit_floor")], |ui, i| {
                    let (own, help) = match i {
                        0 => (Own::FixtureClearance, tr!("ui.cam_op_tip_fixture_wall")),
                        _ => (Own::FixtureFloor, tr!("ui.cam_op_tip_fixture_floor")),
                    };
                    my_defaults::row(doc, ui, form, own, |ui, form| {
                        tip(ui, help, |ui| match i {
                            0 => ui_kit::expr_row_positive(ui, tr!("ui.cam_op_fixture_wall"), &mut form.fixture_clearance),
                            _ => ui_kit::expr_row_positive(ui, tr!("ui.cam_op_fixture_floor"), &mut form.fixture_floor),
                        })
                    });
                });
            });
        }
    } else if heights {
        // Folded away, a height that is too low is still said.
        for line in [false, true].into_iter().filter_map(|retract| too_low(doc, form, retract)) {
            ui_kit::status_line(ui, &line, ui_kit::StatusTone::Error);
        }
    }
    press
}

/// What is picked, in words: "Loops: 2, Edges: 1", "8 holes", "The whole part".
fn picked_words(form: &OperationForm) -> String {
    let geometry = form.strategy.geometry();
    // A round face in two halves is one row, and counts once.
    let count = if form.shown.rows.is_empty() { form.geometry.len() } else { form.shown.rows.len() }.to_string();
    match geometry {
        Geometry::Edges if crate::manufacture_contour_outline::on(form) => crate::manufacture_contour_outline::words(form),
        Geometry::Edges if form.sketch_rows.len() > 0 => {
            let sketched = tr!("ui.cam_op_count_sketch", count = &form.sketch_rows.len().to_string()).to_string();
            if form.geometry.is_empty() { sketched } else { format!("{}, {sketched}", edge_counts(&form.shown.rows)) }
        }
        Geometry::Edges | Geometry::Floors | Geometry::Holes if form.geometry.is_empty() => tr!("ui.cam_op_probe_none_picked").to_string(),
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
        // "Nothing picked yet" over a ticked stock box read as broken (George, 2026-12-23).
        Geometry::Surfaces if form.strategy == StrategyChoice::Probe && form.stock_alone() => tr!("ui.cam_op_probe_from_stock_whole").to_string(),
        Geometry::Surfaces if form.geometry.is_empty() && form.strategy.is_probe() => tr!("ui.cam_op_probe_none_picked").to_string(),
        Geometry::Surfaces if form.geometry.is_empty() && form.strategy == StrategyChoice::Flow => tr!("ui.cam_op_need_flow_faces").to_string(),
        Geometry::Surfaces if form.geometry.is_empty() && form.strategy == StrategyChoice::Blend => tr!("ui.cam_op_need_blend_faces").to_string(),
        Geometry::Surfaces if form.geometry.is_empty() => tr!("ui.cam_op_all_faces").to_string(),
        Geometry::Surfaces => tr!("ui.cam_op_faces_picked", count = &count),
        _ if on_bosses(form) => tr!("ui.cam_op_bosses_picked", count = &count),
        _ => tr!("ui.cam_op_holes_picked", count = &count),
    }
}

/// The picked geometry: what a click does, the picks as rows, and the quicker ways to pick.
fn draw_geometry(app: &SolveApp, ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm) -> Press {
    let mut press = Press::None;
    let geometry = form.strategy.geometry();
    let elsewhere = form.strategy == StrategyChoice::Probe && crate::manufacture_probe_pick::rows(ui, p, form);
    // However the picks changed: clicked, taken off a row, by color, or back from the stock.
    measure_what_was_picked(app, form);
    if geometry != Geometry::None && !elsewhere {
        let help = match form.strategy {
            _ if geometry == Geometry::Floors => tr!("ui.cam_op_tip_floors_or_edges"),
            StrategyChoice::Contour => tr!("ui.cam_op_tip_contour_edges"),
            _ => tr!("ui.cam_op_tip_geometry"),
        };
        if form.strategy == StrategyChoice::Contour {
            crate::manufacture_contour_outline::rows(ui, form);
        }
        let outline = crate::manufacture_contour_outline::on(form);
        // Where the next click goes, when that is not here.
        let elsewhere = if matches!(form.pick_into, PickInto::PlaneFace | PickInto::PlaneEdge) {
            Some(tr!("ui.cam_op_pick_geometry_back"))
        } else if let PickInto::Height(which) = form.pick_into {
            Some(match which {
                HeightPick::Top => tr!("ui.cam_op_pick_next_top"),
                HeightPick::Bottom => tr!("ui.cam_op_pick_next_bottom"),
                HeightPick::Clearance => tr!("ui.cam_op_pick_next_clearance"),
                HeightPick::Retract => tr!("ui.cam_op_pick_next_retract"),
            })
        } else if form.pick_into == PickInto::PassAngle {
            Some(tr!("ui.cam_op_pick_next_angle"))
        } else if form.pick_into == PickInto::DrillFace {
            Some(tr!("ui.cam_op_pick_next_drill_face"))
        } else if form.pick_into == PickInto::Tabs {
            Some(tr!("ui.cam_op_tabs_picking"))
        } else if form.pick_into != PickInto::Geometry && !outline {
            Some(tr!("ui.cam_op_pick_elsewhere"))
        } else {
            None
        };
        let how = match geometry {
            Geometry::Edges if form.strategy == StrategyChoice::Trace => tr!("ui.cam_op_pick_trace_how"),
            Geometry::Edges => tr!("ui.cam_op_pick_edges_how"),
            _ if form.strategy == StrategyChoice::Probe && form.stock_alone() => "",
            _ => tr!("ui.cam_op_pick_how"),
        };
        // Holes the form picked by itself are told in the hover, not warned about.
        let picked = if form.auto_holes || form.auto_holes_none { form.auto_holes_said.as_str() } else { "" };
        let help = format!("{help}\n{how}\n{picked}");
        match geometry {
            // The band over it says what is picked.
            Geometry::Edges if outline => {}
            Geometry::Edges => tip(ui, help.trim_end(), |ui| pick_row(ui, form)),
            Geometry::Holes => tip(ui, help.trim_end(), |ui| {
                let label = if on_bosses(form) { tr!("ui.cam_op_row_bosses") } else { tr!("ui.cam_op_row_holes") };
                ui_kit::value_row(ui, label, &picked_words(form));
            }),
            Geometry::None => {}
            _ => tip(ui, help.trim_end(), |ui| {
                ui_kit::value_row(ui, tr!("ui.cam_op_row_faces"), &picked_words(form));
            }),
        }
        if let Some(words) = elsewhere {
            ui_kit::status_line(ui, words, ui_kit::StatusTone::Dim);
        }
        // Faces by colour (pick by colour, George 2026-12-07): for every face list.
        // A contour's or 2D chamfer's colour takes the loops of its walls (selection plan, step 2).
        let walls = geometry == Geometry::Edges && !outline && matches!(form.strategy, StrategyChoice::Contour | StrategyChoice::Chamfer);
        let takes_faces = (form.pick_into != PickInto::Geometry
            && !matches!(form.pick_into, PickInto::BlendCurve(_))
            && (form.pick_into != PickInto::Limit || crate::manufacture_boundary_form::picks_faces(form)))
            || walls
            || matches!(geometry, Geometry::Floors | Geometry::Holes | Geometry::Surfaces);
        if takes_faces
            && !matches!(
                form.pick_into,
                PickInto::PlaneFace | PickInto::PlaneEdge | PickInto::Height(_) | PickInto::PassAngle | PickInto::DrillFace | PickInto::Tabs
            )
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
                    let mut at = side.min(names.len() - 1);
                    let long = row.length.map_or_else(|| row.label.clone(), |mm| short_length(&app.session.doc, mm));
                    let said = format!("{}\n{tips}", row.label);
                    let line = crate::manufacture_rows::picked_with(
                        ui,
                        crate::manufacture_rows::Front::Number(i + 1),
                        form.pointed_at(row),
                        &long,
                        &said,
                        tr!("ui.cam_op_pick_remove"),
                        Some((&names, &mut at)),
                    );
                    // A press on the side it is on settles it too: a guessed one asks for a look.
                    if line.chosen {
                        turned = Some((i, at));
                    }
                    line
                }
                None => {
                    let remove = tr!("ui.cam_op_pick_remove");
                    match drill_too_big(&app.session.doc, form, row) {
                        Some((words, why)) => {
                            let front = crate::manufacture_rows::Front::Picture("warning");
                            crate::manufacture_rows::picked_with(ui, front, false, &words, &why, remove, None)
                        }
                        None => crate::manufacture_rows::picked(ui, row.kind.icon(), &row.label, remove),
                    }
                }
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
        crate::manufacture_trace_sketch::rows(ui, form);
        if form.geometry.len() + form.sketch_rows.len() > 1 && clear_action(ui, "cam_op_clear") {
            press = Press::Clear;
        }
        // Holes by size (George, 2026-12-07): every hole the size of those picked, or in a range.
        let chamfer = form.strategy == StrategyChoice::Chamfer;
        if form.pick_into == PickInto::Geometry && (geometry == Geometry::Holes || chamfer) {
            let bosses = on_bosses(form);
            if let Some(asked) = crate::manufacture_same_size::rows(ui, form) {
                press = Press::SameDiameter(asked);
            }
            // A range of sizes is there to add more by, folded away until it is wanted.
            let by_size = tr!("ui.cam_op_by_size");
            let icon = crate::manufacture_label_icons::for_label(by_size);
            if crate::manufacture_rows::fold(ui, "cam_op_sizes", icon, by_size, "", false) {
                let none = layout::empty_word(&app.session.doc, form);
                let size = if bosses { tr!("ui.cam_op_row_size_boss") } else { tr!("ui.cam_op_row_size") };
                let boxes = tip(ui, tr!("ui.cam_op_tip_hole_range"), |ui| {
                    ui.scope(|ui| {
                        let units = [tr!("ui.cam_op_unit_from"), tr!("ui.cam_op_unit_to")];
                        ui_kit::boxes_row(ui, size, &units, |ui, i| {
                            if i == 0 {
                                ui_kit::hint_row_positive(ui, tr!("ui.cam_op_hole_from"), &mut form.hole_from, none);
                            } else {
                                ui_kit::hint_row_positive(ui, tr!("ui.cam_op_hole_to"), &mut form.hole_to, none);
                            }
                        });
                    })
                    .response
                    .rect
                });
                form.hole_boxes = Some(boxes);
                let add = if bosses { tr!("ui.cam_op_hole_range_bosses") } else { tr!("ui.cam_op_hole_range") };
                if tip(ui, tr!("ui.cam_op_tip_hole_range"), |ui| whole_button(ui, "cam_op_hole_range", add)) {
                    press = Press::DiameterRange;
                }
            }
            if chamfer && let Some(tap) = chamfer_holes::tap_row(ui, form) {
                press = Press::TapSize(tap);
            }
        }
        for (line, tone) in tool_fit_lines(&app.session.doc, form) {
            ui_kit::status_line(ui, &line, tone);
        }
        if let Some(note) = &form.note {
            ui_kit::status_line(ui, note, form.note_tone());
        }
    }

    press
}

/// A button in the boxes' column, wider where its words need it.
pub(crate) fn whole_button(ui: &mut egui::Ui, key: &str, words: &str) -> bool {
    let room = ui_kit::ContentWidth::button(ui, words) + solidcraft_theme::Tokens::get().space_8;
    ui_kit::with_control_room(ui, room, |ui| ui_kit::action_row(ui, key, words))
}

/// A choice in the boxes' column, wider where one of its choices needs it.
fn whole_choice_row(ui: &mut egui::Ui, label: &str, key: &str, at: &mut usize, names: &[&str]) {
    let room = ui_kit::ContentWidth::dropdown(ui, names) + solidcraft_theme::Tokens::get().space_24;
    ui_kit::with_control_room(ui, room, |ui| ui_kit::choice_row(ui, label, key, at, names));
}

/// The From outside box of a 2D adaptive; a tick by hand stays.
fn from_outside_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let was = form.clears_outside(doc);
    let mut outside = was;
    tip(ui, tr!("ui.cam_op_tip_from_outside"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_from_outside"), &mut outside));
    if outside != was {
        form.from_outside = outside;
        form.from_outside_set = true;
    }
}

/// The sides a contour's loop can be on, as its line offers them, and what they mean. An open chain
/// has no inside or outside: beside the metal, over it, or on the edge.
fn side_names(open: bool) -> (Vec<&'static str>, &'static str) {
    if open {
        (vec![tr!("ui.cam_op_pick_air"), tr!("ui.cam_op_pick_metal"), tr!("ui.cam_op_pick_on")], tr!("ui.cam_op_tip_side_open"))
    } else {
        (vec![tr!("ui.cam_op_pick_out"), tr!("ui.cam_op_pick_in"), tr!("ui.cam_op_pick_on")], tr!("ui.cam_op_tip_side"))
    }
}

/// A loop's length as its line says it: to a thousandth of an inch, or a hundredth of a millimetre.
fn short_length(doc: &Document, mm: f64) -> String {
    let step = if length_input::unit(doc) == "in" { 0.0254 } else { 0.01 };
    length_input::shown(doc, (mm / step).round() * step)
}

/// The rows of a toolpath that has a size of its own and no levels: a chamfer, a trace, a thread,
/// engraving and probing.
fn draw_strategy(app: &SolveApp, ui: &mut egui::Ui, p: &Manufacture, form: &mut OperationForm) {
    match form.strategy {
        StrategyChoice::Chamfer => {
            tip(ui, tr!("ui.cam_op_tip_chamfer_width"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_chamfer_width"), &mut form.chamfer_width));
            if let Some(off) = chamfer_angle_off(&app.session.doc, form) {
                ui_kit::status_line(ui, &off, ui_kit::StatusTone::Warning);
            }
        }
        StrategyChoice::Engrave => draw_engrave(app, ui, form),
        StrategyChoice::ThreadMill => draw_thread(app, ui, form),
        StrategyChoice::Trace => {
            my_defaults::row(&app.session.doc, ui, form, Own::BelowLine, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_axial_offset"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_axial_offset"), &mut form.axial_offset));
            });
            tip(ui, tr!("ui.cam_op_tip_trace_chamfer"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_trace_chamfer"), &mut form.trace_chamfer));
            if form.trace_chamfer {
                tip(ui, tr!("ui.cam_op_tip_chamfer_width"), |ui| {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_chamfer_width"), &mut form.chamfer_width)
                });
            }
        }
        StrategyChoice::Probe | StrategyChoice::ProbeGeometry => draw_probe(app, ui, p, form),
        _ => {}
    }
}

/// What a bore or a blend asks beside the faces picked for it.
fn draw_cut_rows(ui: &mut egui::Ui, form: &mut OperationForm) {
    match form.strategy {
        // The picked walls say it (`read_side`); asked only where they don't.
        StrategyChoice::Bore if form.side_asked => {
            let on = [tr!("ui.cam_op_bore_holes"), tr!("ui.cam_op_bore_bosses")];
            let mut side = usize::from(!form.internal);
            tip(ui, tr!("ui.cam_op_tip_bore_on"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_bore_on"), "cam_op_bore_on", &mut side, &on));
            form.internal = side == 0;
        }
        StrategyChoice::Blend => {
            let from = [tr!("ui.cam_op_blend_from_edges"), tr!("ui.cam_op_blend_from_curves")];
            let before = form.blend_from;
            tip(ui, tr!("ui.cam_op_tip_blend_from"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam_op_blend_from"), "cam_op_blend_from", &mut form.blend_from, &from)
            });
            if form.blend_from != before {
                // On to the start curve at once; back to the faces when they are left.
                form.pick_into = if form.blend_from == 1 && !form.geometry.is_empty() { PickInto::BlendCurve(0) } else { PickInto::Geometry };
            }
            if form.blend_from == 1 {
                for (i, label) in [tr!("ui.cam_op_blend_start_curve"), tr!("ui.cam_op_blend_end_curve")].into_iter().enumerate() {
                    let count = form.blend_curves.get(i).map_or(0, Vec::len).to_string();
                    tip(ui, tr!("ui.cam_op_tip_blend_curve"), |ui| ui_kit::value_row(ui, label, &tr!("ui.cam_op_edges_picked", count = &count)));
                    if form.pick_into == PickInto::BlendCurve(i) {
                        ui_kit::status_line(ui, tr!("ui.cam_op_picking_blend_curve"), ui_kit::StatusTone::Dim);
                        if action(ui, &format!("cam_op_blend_curve_done_{i}"), tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_pick_done")) {
                            form.pick_into = PickInto::Geometry;
                        }
                    } else if action(ui, &format!("cam_op_blend_curve_pick_{i}"), tr!("ui.cam_op_pick_edges"), tr!("ui.cam_op_tip_pick_curve")) {
                        form.pick_into = PickInto::BlendCurve(i);
                    }
                }
            }
            if form.blend_from == 0 {
                tip(ui, tr!("ui.cam_op_tip_blend_turned"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_blend_turned"), &mut form.blend_turned));
            }
        }
        _ => {}
    }
}

/// Which way the passes run, over the stepover.
fn draw_pass_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    match form.strategy {
        StrategyChoice::Face => face_direction_row(ui, form),
        StrategyChoice::Bore => {
            let directions = [tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional")];
            my_defaults::row(doc, ui, form, Own::BoreDirection, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_bore_direction"), |ui| {
                    ui_kit::choice_row(ui, tr!("ui.cam_op_direction"), "cam_op_bore_direction", &mut form.bore_direction, &directions)
                })
            });
        }
        StrategyChoice::Parallel => {
            let picking = form.pick_into == PickInto::PassAngle;
            let mark = ui_kit::RowMark { icon: "select", tip: tr!("ui.cam_op_height_pick"), button: true };
            let mut pressed = false;
            my_defaults::row(doc, ui, form, Own::ParallelAngle, |ui, form| {
                let (changed, pick) = tip(ui, tr!("ui.cam_op_tip_parallel_angle"), |ui| {
                    ui_kit::marked_signed_row(ui, tr!("ui.cam_op_parallel_angle"), &mut form.parallel_angle, "", (!picking).then_some(mark))
                });
                pressed = pick;
                changed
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
        }
        StrategyChoice::Flow => {
            let along = [tr!("ui.cam_op_flow_longer"), tr!("ui.cam_op_flow_u"), tr!("ui.cam_op_flow_v")];
            tip(ui, tr!("ui.cam_op_tip_flow_along"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam_op_flow_along"), "cam_op_flow_along", &mut form.flow_along, &along)
            });
        }
        _ => {}
    }
}

/// Which way a Face's passes run, the quicker way first: what a new one starts on.
const FACE_DIRECTIONS: [FaceDirection; 3] = [FaceDirection::Automatic, FaceDirection::AlongX, FaceDirection::AlongY];

fn face_direction_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let names = [tr!("ui.cam_op_face_automatic"), tr!("ui.cam_op_face_along_x"), tr!("ui.cam_op_face_along_y")];
    let mut at = FACE_DIRECTIONS.iter().position(|d| *d == form.face_direction).unwrap_or_default();
    tip(ui, tr!("ui.cam_op_tip_face_direction"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam_op_face_direction"), "cam_op_face_direction", &mut at, &names)
    });
    form.face_direction = FACE_DIRECTIONS.get(at).copied().unwrap_or(form.face_direction);
}

fn both_ways_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::BothWays, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_both_ways"), |ui| light_cuts_row(ui, tr!("ui.cam_op_both_ways"), &mut form.both_ways))
    });
}

/// The slope steep begins at.
fn slope_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::Slope, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_slope"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_slope"), &mut form.slope, tr!("ui.cam_op_slope_hint")))
    });
}

fn blend_band_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::BlendBand, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_blend_band"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_blend_band"), &["%"], |ui, _| {
                ui_kit::text_row(ui, tr!("ui.cam_op_blend_band"), &mut form.blend_band, tr!("ui.cam_op_blend_band_hint"));
            })
        })
    });
}

/// The slopes a 3D finish cuts: from and to, or only to where the steep angle over it is the from.
fn slopes_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let units = [tr!("ui.cam_op_unit_from"), tr!("ui.cam_op_unit_to")];
    let only_to = form.strategy == StrategyChoice::Contour3d;
    let units = if only_to { &units[1..] } else { &units[..] };
    let help = if only_to { tr!("ui.cam_op_tip_slope_to") } else { tr!("ui.cam_op_tip_slopes") };
    tip(ui, help, |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_slopes"), units, |ui, i| {
            let (label, text, hint) = if only_to || i == 1 {
                (tr!("ui.cam_op_slope_to"), &mut form.slope_to, "90 deg")
            } else {
                (tr!("ui.cam_op_slope_from"), &mut form.slope_from, "0 deg")
            };
            ui_kit::text_row(ui, label, text, hint);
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

/// The rows under the stepover: how far the passes carry on, and where steep begins.
fn draw_pass_ends(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let follows = form.strategy == StrategyChoice::SteepShallow && form.shallow_passes != ShallowPasses::Straight;
    let idle = follows && !my_defaults::chosen(doc, form, Own::BlendBand);
    let blends = !crate::manufacture_rows::left_out(ui, "blend_band", idle);
    match form.strategy {
        StrategyChoice::Flow => draw_extension(doc, ui, form),
        // George, 2026-12-22: the extension stays in sight, not in the fold.
        StrategyChoice::Blend => {
            draw_extension(doc, ui, form);
            if form.blend_from == 1 {
                let orders = [tr!("ui.cam_op_blend_start_to_end"), tr!("ui.cam_op_blend_end_to_start")];
                tip(ui, tr!("ui.cam_op_tip_blend_order_curves"), |ui| {
                    ui_kit::choice_row(ui, tr!("ui.cam_op_blend_order"), "cam_op_blend_order", &mut form.blend_order, &orders)
                });
            }
        }
        StrategyChoice::Contour3d => {
            slope_row(doc, ui, form);
            slopes_row(ui, form);
        }
        // Passes that follow the edge leave no band to blend.
        StrategyChoice::SteepShallow if !blends => {
            slope_row(doc, ui, form);
            slopes_row(ui, form);
            shallow_passes_row(ui, form);
        }
        StrategyChoice::SteepShallow => {
            let halves = [ui_kit::Half::typed(ui, tr!("ui.cam_op_slope"), 6, ""), ui_kit::Half::typed(ui, tr!("ui.cam_op_blend_band"), 3, "%")];
            ui_kit::pair_row(ui, &halves, |ui, i| match i {
                0 => slope_row(doc, ui, form),
                _ => {
                    let straight = form.shallow_passes == ShallowPasses::Straight;
                    gray_unless(ui, straight, tr!("ui.cam_op_blend_band_off"), |ui| blend_band_row(doc, ui, form));
                }
            });
            slopes_row(ui, form);
            shallow_passes_row(ui, form);
        }
        StrategyChoice::Parallel => slopes_row(ui, form),
        _ => {}
    }
}

/// The drilling cycle: a list, since "Chip break" and "Bore" don't fit side by side.
fn cycle_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) -> Press {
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
    tip(ui, tr!("ui.cam_op_tip_cycle"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_cycle"), "cam_op_cycle", &mut at, &labels));
    form.cycle = shown.get(at).copied().unwrap_or(0);
    let Some(wrong) = form.not_a_drill(doc) else { return Press::None };
    ui_kit::status_line(ui, wrong.line(), wrong.tone());
    if wrong == NotADrill::Tap && action(ui, "cam_op_drill_set_tap", tr!("ui.cam_op_drill_set_tap"), tr!("ui.cam_op_tip_drill_set_tap")) {
        form.tap_it();
    }
    match wrong.meant_for() {
        Some(choice) => {
            let label = tr!("ui.cam_op_drill_change_to", kind = choice.label()).to_string();
            let pressed = action(ui, "cam_op_drill_change_to", &label, tr!("ui.cam_op_tip_drill_change_to"));
            if pressed { Press::Strategy(choice) } else { Press::None }
        }
        None => Press::None,
    }
}

/// How far Flow's and Blend's passes carry on past the picked faces.
fn draw_extension(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::BlendExtension, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_blend_extension"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_blend_extension"), &mut form.blend_extension))
    });
}

/// A drill's cycle and depths, under the picture.
fn draw_drill_depths(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>) -> Press {
    let mut press = cycle_row(doc, ui, form);
    if matches!(CYCLES.get(form.cycle).copied(), Some("peck" | "chip_break")) {
        layout::watch(ui, hot, CutDim::Peck, |ui| {
            my_defaults::row(doc, ui, form, Own::Peck, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_peck"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_peck"), &mut form.peck))
            })
        });
    }
    let top = layout::watch(ui, hot, CutDim::Top, |ui| {
        height_row(doc, ui, form, HeightPick::Top, tr!("ui.cam_op_top"), tr!("ui.cam_op_tip_drill_top"))
    });
    press = top.unwrap_or(press);
    crate::manufacture_height_from::lost_line(ui, form, Height::Top);
    layout::watch(ui, hot, CutDim::FeedHeight, |ui| {
        my_defaults::row(doc, ui, form, Own::DrillFeedHeight, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_drill_feed_height"), |ui| {
                ui_kit::expr_row_positive(ui, tr!("ui.cam_op_drill_feed_height"), &mut form.drill_feed_height)
            })
        })
    });
    // A hole chamfer's depth is the chamfer's own.
    if !form.hole_chamfer {
        let picking = form.pick_into == PickInto::DrillFace;
        let mut to = [tr!("ui.cam_op_drill_to_hole"), tr!("ui.cam_op_drill_to_stock"), tr!("ui.cam_op_drill_to_face")].map(str::to_string);
        if !picking && let (Some((least, most)), Some(to)) = (form.drill_deep.read, to.get_mut(form.drill_depth)) {
            let (least, depth) = (limit_text(doc, least, true), limit_text(doc, most, true));
            *to = if least == depth {
                tr!("ui.cam_op_drill_to_deep", to = to, depth = &depth)
            } else {
                tr!("ui.cam_op_drill_to_deepest", to = to, depth = &depth)
            }
            .to_string();
        }
        let to = to.each_ref().map(String::as_str);
        drill_to_row(ui, form, &to);
        if CYCLES.get(form.cycle) != Some(&"tap") {
            my_defaults::row(doc, ui, form, Own::TipThrough, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_tip_through"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_tip_through"), &mut form.tip_through))
            });
        }
        layout::watch(ui, hot, CutDim::Through, |ui| {
            my_defaults::row(doc, ui, form, Own::BreakThrough, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_break_through"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_break_through"), &mut form.break_through))
            })
        });
    } else if form.pick_into == PickInto::DrillFace {
        form.pick_into = PickInto::Geometry;
    }
    press
}

/// The third of the Drill to choices: down to a picked face.
const DRILL_TO_FACE: usize = 2;

/// Where a drill stops: the hole's own depth, the stock's bottom or a picked face. The depth stays as
/// it was until a face is picked.
fn drill_to_row(ui: &mut egui::Ui, form: &mut OperationForm, names: &[&str]) {
    let picking = form.pick_into == PickInto::DrillFace;
    let was = if picking { DRILL_TO_FACE } else { form.drill_depth };
    let mut to = was;
    let mark = ui_kit::RowMark { icon: "select", tip: tr!("ui.cam_op_height_pick"), button: true };
    let again = tip(ui, tr!("ui.cam_op_tip_drill_to"), |ui| {
        let mark = (was == DRILL_TO_FACE && !picking).then_some(mark);
        ui_kit::marked_choice_row(ui, tr!("ui.cam_op_drill_to"), "cam_op_drill_to", &mut to, names, mark)
    });
    if again || (to != was && to == DRILL_TO_FACE) {
        form.pick_into = PickInto::DrillFace;
    } else if to != was {
        form.drill_depth = to;
        form.drill_bottom_face = None;
        if picking {
            form.pick_into = PickInto::Geometry;
        }
    }
    if form.pick_into == PickInto::DrillFace {
        ui_kit::status_line(ui, tr!("ui.cam_op_drill_face_picking"), ui_kit::StatusTone::Dim);
        if action(ui, "cam_op_pick_drill_face_cancel", tr!("ui.cam_op_height_pick_cancel"), tr!("ui.cam_op_tip_pick_cancel")) {
            form.pick_into = PickInto::Geometry;
        }
    }
}

/// Chamfer each hole's top edge, and its size.
fn hole_chamfer_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    // Chamfer each hole's top edge (George, 2026-12-07): a pointed tool plunged to the
    // depth that makes the chamfer the size asked; a tap can't, so it is not offered.
    tip(ui, tr!("ui.cam_op_tip_hole_chamfer"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_hole_chamfer"), &mut form.hole_chamfer));
    if form.hole_chamfer {
        let by = [tr!("ui.cam_op_hole_chamfer_by_width"), tr!("ui.cam_op_hole_chamfer_by_diameter")];
        tip(ui, tr!("ui.cam_op_tip_hole_chamfer_by"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam_op_hole_chamfer_by"), "cam_op_hole_chamfer_by", &mut form.hole_chamfer_by, &by)
        });
        // The model may have no chamfer there: the row says what the spot leaves.
        if form.breaks_edge() {
            my_defaults::row(doc, ui, form, Own::SpotEdge, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_spot_edge"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_spot_edge"), &mut form.hole_chamfer_size))
            });
            return;
        }
        let label = if form.hole_chamfer_by == 1 { tr!("ui.cam_op_hole_chamfer_diameter") } else { tr!("ui.cam_op_hole_chamfer_width") };
        tip(ui, tr!("ui.cam_op_tip_hole_chamfer_size"), |ui| ui_kit::expr_row_positive(ui, label, &mut form.hole_chamfer_size));
    }
}

/// The top and the bottom of the cut, and how far a bore breaks through.
fn draw_heights(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>) -> Press {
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
    if matches!(form.strategy, StrategyChoice::SteepShallow | StrategyChoice::Contour3d | StrategyChoice::Adaptive3d) {
        tip(ui, tr!("ui.cam_op_tip_stop_at_part"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_stop_at_part"), &mut form.stop_at_part));
        if form.stop_at_part {
            tip(ui, tr!("ui.cam_op_tip_past_part"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_past_part"), &mut form.past_part));
        }
    }
    press
}

/// The passes and the stock they leave: every type with levels or a stepover (George, 2026-12-26:
/// "Stepdown and stepover should be in passes").
fn draw_passes(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>) {
    use StrategyChoice as S;
    draw_pass_rows(doc, ui, form);
    if form.strategy == S::Contour {
        contour_count_row(doc, ui, form);
    }
    match form.strategy {
        // Its rings are this far apart; how deep each goes is its drop per turn.
        S::Bore => {
            stepover_row(doc, ui, form, hot, tr!("ui.cam_op_stepover"), tr!("ui.cam_op_tip_stepover"));
        }
        // One of the two alone, with the ridge it leaves beside it.
        S::Contour3d => {
            with_cusp(doc, p, ui, form, hot, Cusp::Walls, tr!("ui.cam_op_tip_stepdown"));
            my_defaults::row(doc, ui, form, Own::Spiral, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_ramp_walls"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_ramp_walls"), &mut form.spiral))
            });
        }
        S::Flow | S::Blend => with_cusp(doc, p, ui, form, hot, Cusp::Floors, tr!("ui.cam_op_tip_flow_stepover")),
        S::Parallel => with_cusp(doc, p, ui, form, hot, Cusp::Floors, tr!("ui.cam_op_tip_stepover")),
        S::Slot => {
            stepdown_row(doc, ui, form, hot, tr!("ui.cam_op_tip_stepdown"), "");
        }
        S::Contour => {
            // Blank or 0 cuts a contour in one pass at full depth.
            let help = format!("{}\n\n{}", tr!("ui.cam_op_tip_stepdown_contour"), one_pass_hint(doc, form));
            step_row(doc, p, ui, form, hot, &help, tr!("ui.cam_op_one_pass"));
            contour_finish_step_row(doc, ui, form);
            contour_trim_row(ui, form);
            contour_repeat_row(ui, form);
        }
        _ => step_row(doc, p, ui, form, hot, tr!("ui.cam_op_tip_stepdown"), ""),
    }
    if form.strategy == S::Adaptive3d {
        step_up_row(doc, ui, form);
    }
    if matches!(form.strategy, S::Adaptive | S::Adaptive3d) {
        tip(ui, tr!("ui.cam_op_tip_corner_to_leave"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_corner_to_leave"), &mut form.corner_to_leave));
    }
    if form.strategy == S::Face {
        tip(ui, tr!("ui.cam_op_tip_finish_depth"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_finish_depth"), &mut form.face_finish_depth));
    }
    if form.strategy == S::Adaptive3d {
        between_passes_row(ui, form);
    }
    draw_pass_ends(doc, ui, form);
    match form.strategy {
        S::Bore => {
            if form.internal && form.bore_count.read.is_none_or(|c| c.applies) {
                bore_passes_row(ui, form);
            }
        }
        S::Face => {
            face_ends_row(doc, ui, form);
        }
        S::Contour if form.contour_open_chain => {
            tip(ui, tr!("ui.cam_op_tip_both_ways_open"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_both_ways"), &mut form.both_ways));
        }
        _ => {}
    }
    if form.strategy == S::Adaptive3d {
        let halves = [ui_kit::Half::check(ui, tr!("ui.cam_op_both_ways")), ui_kit::Half::check(ui, tr!("ui.cam_op_flats"))];
        ui_kit::pair_row(ui, &halves, |ui, i| match i {
            0 => both_ways_row(doc, ui, form),
            _ => {
                my_defaults::row(doc, ui, form, Own::Flats, |ui, form| {
                    tip(ui, tr!("ui.cam_op_tip_flats"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_flats"), &mut form.flats))
                });
            }
        });
    } else if form.strategy.speeds_up_light_cuts() {
        both_ways_row(doc, ui, form);
    }
    tip(ui, tr!("ui.cam_op_tip_radial_stock"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_leave"), &[tr!("ui.cam_op_unit_wall"), tr!("ui.cam_op_unit_floor")], |ui, i| {
            let dim = if i == 0 { CutDim::WallStock } else { CutDim::FloorStock };
            layout::watch(ui, hot, dim, |ui| {
                my_defaults::row(doc, ui, form, if i == 0 { Own::WallStock } else { Own::FloorStock }, |ui, form| {
                    let after = form.finish_after.read.as_ref();
                    if i == 0 {
                        let help = left_for(tr!("ui.cam_op_tip_radial_stock"), after.map(|a| &a.wall));
                        tip(ui, &help, |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_radial_stock"), &mut form.radial_stock))
                    } else {
                        let help = left_for(tr!("ui.cam_op_tip_axial_stock"), after.map(|a| &a.floor));
                        tip(ui, &help, |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_axial_stock"), &mut form.axial_stock))
                    }
                })
            });
        })
    });
    leave_on_rows(doc, ui, form);
    // Last in the section, so typing a value never moves a row of it.
    let said = match form.strategy {
        S::Contour => form.contour_passes_said(doc),
        S::Parallel | S::Flow | S::Blend | S::Bore | S::SteepShallow | S::Contour3d => None,
        _ => form.held_under_flutes(doc).map(|flutes| tr!("ui.cam_op_stepdown_over_foot", flutes = &length_input::shown(doc, flutes)).to_string()),
    };
    if let Some(said) = said {
        ui_kit::status_line(ui, &said, ui_kit::StatusTone::Dim);
    }
}

/// Stepdown and stepover side by side, as the stock to leave is, and for Steep and Shallow the ridges
/// a round end leaves on walls and floors on a row under them. `hint` is what an empty stepdown does.
fn step_row(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, help: &str, hint: &str) {
    let (over, label, over_help) = match form.is_adaptive() {
        true => (tr!("ui.cam_op_unit_load"), tr!("ui.cam_op_optimal_load"), tr!("ui.cam_op_tip_optimal_load")),
        false => (tr!("ui.cam_op_unit_over"), tr!("ui.cam_op_stepover"), tr!("ui.cam_op_tip_stepover")),
    };
    // One pass steps over to no other.
    let steps_over = form.strategy != StrategyChoice::Contour || form.rough_passes.trim() != "1";
    let idle = !steps_over && !my_defaults::chosen(doc, form, Own::Stepover);
    if crate::manufacture_rows::left_out(ui, "stepover", idle) {
        tip(ui, help, |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_row_step"), &[tr!("ui.cam_op_unit_down")], |ui, _| {
                if stepdown_row(doc, ui, form, hot, help, hint) {
                    form.wall_cusp_typed = false;
                }
            })
        });
        return;
    }
    tip(ui, help, |ui| {
        ui_kit::two_mark_boxes_row(ui, tr!("ui.cam_op_row_step"), &[tr!("ui.cam_op_unit_down"), over], |ui, i| {
            if i == 0 {
                if stepdown_row(doc, ui, form, hot, help, hint) {
                    form.wall_cusp_typed = false;
                }
            } else {
                gray_unless(ui, steps_over, tr!("ui.cam_op_stepover_one_pass"), |ui| {
                    if stepover_row(doc, ui, form, hot, label, over_help) {
                        form.cusp_typed = false;
                    }
                });
            }
        })
    });
    if form.strategy != StrategyChoice::SteepShallow {
        return;
    }
    let rho = round_end(doc, p, form);
    if rho.is_none() {
        // A flat end leaves no ridge to ask for.
        (form.wall_cusp_typed, form.cusp_typed) = (false, false);
        return;
    }
    tip(ui, tr!("ui.cam_op_tip_cusp"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_cusp"), &[tr!("ui.cam_op_unit_wall"), tr!("ui.cam_op_unit_floor")], |ui, i| match i {
            0 => cusp_row(doc, ui, rho, &mut form.stepdown, &mut form.wall_cusp, &mut form.wall_cusp_typed, Cusp::Walls),
            _ => cusp_row(doc, ui, rho, &mut form.stepover, &mut form.cusp, &mut form.cusp_typed, Cusp::Floors),
        })
    });
}

/// The stepdown of a wall or the stepover of a floor, with the ridge it leaves beside it where the
/// tool has a round end.
fn with_cusp(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, which: Cusp, help: &str) {
    let walls = matches!(which, Cusp::Walls);
    let label = if walls { tr!("ui.cam_op_stepdown") } else { tr!("ui.cam_op_stepover") };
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

/// 3D Adaptive's finer steps back up the wall, off or by how much (George, 2026-12-10: "step up
/// should be above the fold").
fn step_up_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    my_defaults::row(doc, ui, form, Own::StepUp, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_step_up"), |ui| {
            let mut on = form.step_up;
            let pressed = ui_kit::tick_box_row(ui, tr!("ui.cam_op_step_up"), tr!("ui.cam_op_step_up"), &mut on, |ui| {
                my_defaults::row(doc, ui, form, Own::FineStepdown, |ui, form| {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_fine_stepdown"), &mut form.fine_stepdown)
                });
            });
            form.step_up = on;
            pressed
        })
    });
}

/// How many roughing and finishing passes a contour takes at each level (the shop's own habits
/// survey).
fn contour_count_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_rough_passes"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_section_passes"), &[tr!("ui.cam_op_unit_rough"), tr!("ui.cam_op_unit_finish")], |ui, i| {
            if i == 0 {
                my_defaults::row(doc, ui, form, Own::RoughPasses, |ui, form| {
                    tip(ui, tr!("ui.cam_op_tip_rough_passes"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_rough_passes"), &mut form.rough_passes, ""))
                });
            } else {
                my_defaults::row(doc, ui, form, Own::FinishPasses, |ui, form| {
                    tip(ui, tr!("ui.cam_op_tip_finish_passes"), |ui| {
                        ui_kit::text_row(ui, tr!("ui.cam_op_finish_passes"), &mut form.finish_passes, "")
                    })
                });
            }
        })
    });
}

/// The stepover of a contour's finishing passes, once it takes any.
fn contour_finish_step_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    if !form.finish_passes.trim().parse::<u32>().is_ok_and(|n| n > 0) {
        return;
    }
    tip(ui, tr!("ui.cam_op_tip_finish_stepover"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_finish_step"), &[tr!("ui.cam_op_unit_over")], |ui, _| {
            my_defaults::row(doc, ui, form, Own::FinishStepover, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_finish_stepover"), |ui| {
                    ui_kit::expr_row_positive(ui, tr!("ui.cam_op_finish_stepover"), &mut form.finish_stepover)
                })
            });
        })
    });
}

/// Whether a contour's roughing passes are cut only where stock stands (George, 2026-12-26: Fusion
/// "takes into account stock when you tell it to on 2d contours, so it cuts less air").
fn contour_trim_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    // The pass that makes the wall is never trimmed: a lone rough pass with no finish pass after it.
    let steps = form.rough_passes.trim() != "1" || form.finish_passes.trim() != "0";
    if crate::manufacture_rows::left_out(ui, "contour_trim", !steps && !form.contour_full_passes) {
        return;
    }
    gray_unless(ui, steps, tr!("ui.cam_op_trim_one_pass"), |ui| {
        let mut on = !form.contour_full_passes;
        tip(ui, tr!("ui.cam_op_tip_trim_to_stock"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_trim_to_stock"), &mut on));
        form.contour_full_passes = !on;
    });
}

/// Whether an adaptive's tool stays down on its way to the next pass, or lifts where that is quicker.
fn between_passes_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let names = [tr!("ui.cam_op_stay_down"), tr!("ui.cam_op_quickest")];
    let mut at = usize::from(form.between_passes == BetweenPasses::Quicker);
    tip(ui, tr!("ui.cam_op_tip_between_passes"), |ui| {
        whole_choice_row(ui, tr!("ui.cam_op_between_passes"), "cam_op_between_passes", &mut at, &names)
    });
    form.between_passes = if at == 1 { BetweenPasses::Quicker } else { BetweenPasses::StayDown };
}

/// Whether a contour's last pass along the wall runs a second time, with or without finish passes.
fn contour_repeat_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_repeat_finish"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_repeat_finish"), &mut form.contour_spring_pass));
}

/// The stepdown row; whether its value was changed.
fn stepdown_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, help: &str, hint: &str) -> bool {
    let before = form.stepdown.clone();
    layout::watch(ui, hot, CutDim::Stepdown, |ui| {
        my_defaults::row(doc, ui, form, Own::Stepdown, |ui, form| {
            tip(ui, help, |ui| shop_row(doc, ui, form, ShopField::Stepdown, tr!("ui.cam_op_stepdown"), hint))
        })
    });
    form.stepdown != before
}

/// The stepover (or optimal load) row; whether its value was changed.
fn stepover_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, hot: &mut Option<CutDim>, label: &str, help: &str) -> bool {
    let before = form.stepover.clone();
    let own = if form.is_adaptive() { Own::OptimalLoad } else { Own::Stepover };
    layout::watch(ui, hot, CutDim::Stepover, |ui| {
        my_defaults::row(doc, ui, form, own, |ui, form| tip(ui, help, |ui| shop_row(doc, ui, form, ShopField::Stepover, label, "")))
    });
    form.stepover != before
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

/// Whether the form has the tool axis: when the setup's machine has a rotary axis, when no machine
/// is named (nothing is assumed), or when the operation is already tilted. Not on a 3-axis machine.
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
    let at = |text: &str| form.eval(doc, text, ValueKind::Length).ok();
    match (at(&form.top), at(&form.bottom)) {
        (Some(top), Some(bottom)) if top > bottom => tr!("ui.cam_op_one_pass_is", value = &length_input::shown(doc, top - bottom)).to_string(),
        _ => tr!("ui.cam_op_one_pass").to_string(),
    }
}

/// A row the lean forms plan keeps on a closed line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rare {
    TipOffset,
    Dwell,
    RigidTap,
    BoreFinish,
    SpringPass,
    Tolerance,
    RadialPasses,
}

impl OperationForm {
    /// The size of the drawing to light.
    pub(crate) fn hot(&self) -> Option<CutDim> {
        self.hot
    }
}

impl Rare {
    /// The line of the form it is folded in; `None` for a row of its own.
    fn line(self) -> Option<&'static str> {
        match self {
            Self::Tolerance => Some("tolerance"),
            Self::RadialPasses => Some("thread"),
            Self::TipOffset | Self::Dwell | Self::RigidTap | Self::BoreFinish | Self::SpringPass => None,
        }
    }
}

/// The rows in the More fold whose value differs from the shop default, each with the shop's
/// value as shown. Compared in the shown unit at the shown precision, so a value that only went
/// through mm and back never counts. With no shop defaults read, nothing is off.
pub(crate) fn off_shop(doc: &Document, form: &OperationForm) -> Vec<(Rare, String)> {
    let Some(d) = &form.shop else { return Vec::new() };
    let mut off = Vec::new();
    let length = |text: &str, shop: f64| {
        let ours = form.eval(doc, text, ValueKind::Length).ok().map(|mm| length_input::shown(doc, mm));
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
        StrategyChoice::ThreadMill => {
            if form.radial_passes.trim().parse::<u32>().ok() != Some(d.thread_radial_passes) {
                off.push((Rare::RadialPasses, d.thread_radial_passes.to_string()));
            }
        }
        s if s.is_3d() => {
            let shop = if s == StrategyChoice::Adaptive3d { d.rough_tolerance } else { d.finish_tolerance };
            if let Some(shop) = length(&form.tolerance, shop) {
                off.push((Rare::Tolerance, shop));
            }
        }
        _ => {}
    }
    // The person's own default is meant, not a slip.
    off.retain(|(rare, _)| {
        !form.mine.holds(match rare {
            Rare::TipOffset => Own::TipOffset,
            Rare::Dwell => Own::Dwell,
            Rare::RigidTap => Own::RigidTap,
            Rare::BoreFinish => Own::BoreFinish,
            Rare::SpringPass => Own::SpringPass,
            Rare::Tolerance => Own::Tolerance,
            Rare::RadialPasses => Own::RadialPasses,
        })
    });
    off
}

/// A box whose value the shop has a default for: another value says the shop's in the box's end, so
/// typing never moves the rows under it.
fn shop_box(ui: &mut egui::Ui, off: &[(Rare, String)], rare: Rare, label: &str, mut add: impl FnMut(&mut egui::Ui)) {
    let shop = off.iter().find(|(r, _)| *r == rare).map(|(_, shop)| tr!("ui.cam_op_shop_has", value = shop).to_string());
    ui_kit::boxes_row(ui, label, &[shop.as_deref().unwrap_or_default()], |ui, _| add(ui));
}

/// The same for a tick square, which has no room of its own: said under it.
fn shop_note(ui: &mut egui::Ui, off: &[(Rare, String)], rare: Rare) {
    if let Some((_, shop)) = off.iter().find(|(r, _)| *r == rare) {
        ui_kit::status_line(ui, &tr!("ui.cam_op_not_shop_default", value = shop), ui_kit::StatusTone::Warning);
    }
}

/// What is rarely changed and is one box or one tick square: a row of its own at the end of the
/// section it belongs to. A line that opens would say its name twice and take more height.
fn single_rows(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm) {
    let off = off_shop(doc, form);
    match form.strategy {
        StrategyChoice::Drill => {
            if CYCLES.get(form.cycle) == Some(&"tap") {
                my_defaults::row(doc, ui, form, Own::RigidTap, |ui, form| {
                    tip(ui, tr!("ui.cam_op_tip_rigid"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_rigid"), &mut form.rigid))
                });
                shop_note(ui, &off, Rare::RigidTap);
            }
            if dwells(form) {
                my_defaults::row(doc, ui, form, Own::Dwell, |ui, form| {
                    tip(ui, tr!("ui.cam_op_tip_dwell"), |ui| {
                        shop_box(ui, &off, Rare::Dwell, tr!("ui.cam_op_dwell"), |ui| {
                            ui_kit::expr_row_positive(ui, tr!("ui.cam_op_dwell"), &mut form.dwell);
                        });
                    })
                });
            }
            hole_chamfer_rows(doc, ui, form);
        }
        StrategyChoice::Chamfer => {
            my_defaults::row(doc, ui, form, Own::TipOffset, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_tip_offset"), |ui| {
                    shop_box(ui, &off, Rare::TipOffset, tr!("ui.cam_op_tip_offset"), |ui| {
                        ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tip_offset"), &mut form.tip_offset);
                    });
                })
            });
            lead_radius_row(doc, ui, form);
        }
        StrategyChoice::Bore => bore_rows(doc, p, ui, form, &off),
        StrategyChoice::Engrave => {
            my_defaults::row(doc, ui, form, Own::SharpCorners, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_sharp_corners"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_sharp_corners"), &mut form.sharp_corners))
            });
        }
        StrategyChoice::Adaptive => {
            let bites = [tr!("ui.cam_op_heavy_bite_slow"), tr!("ui.cam_op_heavy_bite_even")];
            my_defaults::row(doc, ui, form, Own::HeavyBite, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_heavy_bite"), |ui| {
                    ui_kit::choice_row(ui, tr!("ui.cam_op_heavy_bite"), "cam_op_heavy_bite", &mut form.heavy_bite, &bites)
                })
            });
            new_passes_row(ui, form);
        }
        StrategyChoice::Adaptive3d => {
            tolerance_row(doc, ui, form, &off);
            new_passes_row(ui, form);
        }
        _ => {}
    }
}

/// A trial: no default of its own, so no toolpath is on it unless it was ticked there.
fn new_passes_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_new_passes"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_new_passes"), &mut form.new_passes));
}

fn tolerance_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, off: &[(Rare, String)]) {
    my_defaults::row(doc, ui, form, Own::Tolerance, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_tolerance"), |ui| {
            shop_box(ui, off, Rare::Tolerance, tr!("ui.cam_op_tolerance"), |ui| {
                ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tolerance"), &mut form.tolerance);
            });
        })
    });
}

/// A bore's pitch, finishing turns and spring pass.
fn bore_rows(doc: &Document, p: &Manufacture, ui: &mut egui::Ui, form: &mut OperationForm, off: &[(Rare, String)]) {
    let pitch_hint = bore_pitch_hint(doc, p, form);
    my_defaults::row(doc, ui, form, Own::BorePitch, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_bore_pitch"), |ui| ui_kit::hint_row_positive(ui, tr!("ui.cam_op_bore_pitch"), &mut form.bore_pitch, &pitch_hint))
    });
    my_defaults::row(doc, ui, form, Own::BoreFinish, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_bore_finish"), |ui| {
            shop_box(ui, off, Rare::BoreFinish, tr!("ui.cam_op_bore_finish"), |ui| {
                ui_kit::text_row(ui, tr!("ui.cam_op_bore_finish"), &mut form.bore_finish, "");
            });
        })
    });
    my_defaults::row(doc, ui, form, Own::SpringPass, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_spring_pass"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_spring_pass"), &mut form.spring_pass))
    });
    shop_note(ui, off, Rare::SpringPass);
    overlap_row(doc, ui, form);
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
    let stock = form.eval(doc, &form.radial_stock, ValueKind::Length).unwrap_or(0.0);
    p.tool(&form.tool).and_then(|t| solidcraft_cam_library::cusp::round_end(t, stock))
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
    let surface = if length_input::unit(doc) == "in" { tr!("ui.cam_op_unit_sfm") } else { tr!("ui.cam_op_unit_m_min") };
    let rpm = |ui: &mut egui::Ui, form: &mut OperationForm| {
        tip(ui, tr!("ui.cam_op_tip_spindle"), |ui| shop_row(doc, ui, form, ShopField::Rpm, tr!("ui.cam_op_spindle"), layout::empty_word(doc, form)));
    };
    // With no size of tool there is no surface speed to show or type.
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
    let minute = if unit == "in" { tr!("ui.cam_op_unit_ipm") } else { tr!("ui.cam_op_unit_mm_min") };
    let help = if form.feed_field() == ShopField::PlungeFeed { tr!("ui.cam_op_tip_drill_feed") } else { tr!("ui.cam_op_tip_cutting_feed") };
    let feed = |ui: &mut egui::Ui, form: &mut OperationForm| {
        tip(ui, help, |ui| {
            shop_row(doc, ui, form, form.feed_field(), &tr!("ui.cam_op_cutting_feed_unit", unit = &unit), layout::empty_word(doc, form))
        });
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
    if let Some(why) = form.tap_feed_note(doc) {
        ui_kit::status_line(ui, &why, ui_kit::StatusTone::Warning);
    }
    let plunges = form.feed_field() == ShopField::CuttingFeed;
    let light_cuts = form.strategy.speeds_up_light_cuts();
    let plunge = ui_kit::Half::typed(ui, tr!("ui.cam_op_row_plunge"), 5, minute);
    if plunges && light_cuts {
        let air = ui_kit::Half::typed(ui, tr!("ui.cam_op_row_free_feed"), 5, minute);
        ui_kit::pair_row(ui, &[plunge, air], |ui, i| match i {
            0 => plunge_row(doc, ui, form, minute),
            _ => free_feed_row(doc, ui, form, minute),
        });
    } else if plunges {
        let coolant = ui_kit::Half::list(ui, tr!("ui.cam_op_coolant"), coolants().get(form.coolant).copied().unwrap_or_default());
        ui_kit::pair_row(ui, &[plunge, coolant], |ui, i| match i {
            0 => plunge_row(doc, ui, form, minute),
            _ => coolant_row(ui, form),
        });
    } else if light_cuts {
        free_feed_row(doc, ui, form, minute);
    }
    if light_cuts {
        let text = form.light_cuts_text(doc);
        my_defaults::row(doc, ui, form, Own::LightCuts, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_light_cuts"), |ui| light_cuts_row(ui, &text, &mut form.speed_up_light_cuts))
        });
    }
    if light_cuts || !plunges {
        coolant_row(ui, form);
    }
}

fn plunge_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, minute: &str) {
    let label = tr!("ui.cam_op_plunge_feed_unit", unit = length_input::unit(doc));
    tip(ui, tr!("ui.cam_op_tip_plunge_feed"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_plunge"), &[minute], |ui, _| {
            tip(ui, tr!("ui.cam_op_tip_plunge_feed"), |ui| shop_row(doc, ui, form, ShopField::PlungeFeed, &label, layout::empty_word(doc, form)));
        })
    });
}

/// The feed when not cutting: always a number, worked out from the cutting feed until one is typed.
fn free_feed_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, minute: &str) {
    form.follow_cutting_feed(doc);
    let help = if form.free_feed_typed { tr!("ui.cam_op_tip_free_feed_typed") } else { tr!("ui.cam_op_tip_free_feed") };
    let label = tr!("ui.cam_op_free_feed_unit", unit = length_input::unit(doc));
    // Typed from the first key on, or the next frame puts the worked out feed back over it.
    // Emptied, it stays empty while the cursor is in it, then gives the worked out one.
    let before = form.free_feed.clone();
    let typing = crate::manufacture_page::typed_in(ui, |ui| {
        tip(ui, help, |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_row_free_feed"), &[minute], |ui, _| {
                let hint = layout::empty_word(doc, form);
                ui_kit::marked_expr_row(ui, &label, &mut form.free_feed, hint, None);
            })
        })
    });
    form.free_feed_typed |= form.free_feed != before;
    if form.free_feed.trim().is_empty() && !typing {
        form.free_feed_typed = false;
    }
}

/// Whether the drilling waits at the bottom: a tap and the pecking cycles don't.
fn dwells(form: &OperationForm) -> bool {
    form.strategy == StrategyChoice::Drill && !matches!(CYCLES.get(form.cycle).copied(), Some("peck" | "chip_break" | "tap"))
}

pub(crate) fn coolants() -> [&'static str; 6] {
    [
        tr!("ui.cam_op_coolant_off"),
        tr!("ui.cam_op_coolant_flood"),
        tr!("ui.cam_op_coolant_mist"),
        tr!("ui.cam_op_coolant_through"),
        tr!("ui.cam_op_coolant_air"),
        tr!("ui.cam_op_coolant_air_through"),
    ]
}

fn coolant_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_coolant"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_coolant"), "cam_op_coolant", &mut form.coolant, &coolants()));
}

#[cfg(test)]
#[path = "manufacture_operation_form_tests.rs"]
pub(crate) mod tests;

/// The thread mill's rows: a hole's or a shaft's thread, picked from the catalogue's series and
/// sizes or typed (`1/2-13 UNC-2B`), else its pitch typed.
fn draw_thread(app: &SolveApp, ui: &mut egui::Ui, form: &mut OperationForm) {
    let doc = &app.session.doc;
    let sides = [tr!("ui.cam_op_thread_inside"), tr!("ui.cam_op_thread_outside")];
    let mut side = usize::from(!form.internal);
    // The picked walls say it (`read_side`); asked only where they don't.
    if form.side_asked {
        tip(ui, tr!("ui.cam_op_tip_thread_on"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_thread_on"), "cam_op_thread_on", &mut side, &sides));
    }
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
            let picked = sizes.iter().find(|s| *s == form.thread.trim()).map_or(tr!("ui.cam_op_thread_size_pick"), String::as_str);
            let halves = [ui_kit::Half::list(ui, tr!("ui.cam_op_thread_size"), picked), ui_kit::Half::typed(ui, tr!("ui.cam_op_pitch"), 9, "")];
            ui_kit::pair_row(ui, &halves, |ui, i| match i {
                0 => thread_size_row(ui, form, &sizes),
                _ => pitch_row(doc, ui, form),
            });
        }
    } else {
        pitch_row(doc, ui, form);
    }
    tip(ui, tr!("ui.cam_op_tip_thread"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_thread"), &mut form.thread, tr!("ui.cam_op_thread_hint")));
    match named_thread(&form.thread) {
        Some(t) => {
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
        }
    }
}

/// The sizes of the series picked. Picking one names the thread.
fn thread_size_row(ui: &mut egui::Ui, form: &mut OperationForm, sizes: &[String]) {
    let mut labels: Vec<&str> = vec![tr!("ui.cam_op_thread_size_pick")];
    labels.extend(sizes.iter().map(String::as_str));
    let mut index = sizes.iter().position(|s| s == form.thread.trim()).map_or(0, |i| i + 1);
    let before = index;
    tip(ui, tr!("ui.cam_op_tip_thread_size"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_thread_size"), "cam_op_thread_size", &mut index, &labels));
    if index != before
        && let Some(size) = index.checked_sub(1).and_then(|i| sizes.get(i))
    {
        form.thread = size.clone();
    }
}

/// The pitch: a named thread's own to read, else a box.
fn pitch_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    match named_thread(&form.thread) {
        Some(t) => {
            let pitch = length_input::shown(doc, t.pitch);
            let help = format!("{} {}", tr!("ui.cam_op_tip_pitch"), tr!("ui.cam_op_from_thread", value = &pitch));
            tip(ui, &help, |ui| ui_kit::value_row(ui, tr!("ui.cam_op_pitch"), &pitch));
        }
        None => {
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

/// The stock `setup` began with, before an earlier setup cut it or it was changed in Design: which
/// sides it has.
fn bar_of<'a>(p: &'a Manufacture, setup: &'a Setup) -> &'a Stock {
    let mut at = setup;
    for _ in 0..p.setups.len() {
        let Stock::FromSetup { setup, .. } = at.typed_stock() else { break };
        let Some(before) = p.setup(setup) else { break };
        at = before;
    }
    at.typed_stock()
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
            form.probe_depth = form.probe_depth_made.map_or_else(|| typed_depth_start(doc, ball), |made| limit_text(doc, made, true));
        }
        tip(ui, tr!("ui.cam_op_tip_probe_depth_value"), |ui| {
            ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_depth_value"), &mut form.probe_depth)
        });
    }
}

/// Where a typed depth starts, for a ball `ball` across, mm: what a tall wall is given, in inches
/// up to the next .010 in.
pub(crate) fn typed_depth_start(doc: &Document, ball: f64) -> String {
    let deep = ball + WALL_MARGIN;
    let step = 0.254;
    length_input::shown(doc, if length_input::unit(doc) == "in" { (deep / step - 1e-6).ceil() * step } else { deep })
}

/// How far past the surface the probe goes, and its feed.
fn probe_travel_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let unit = length_input::unit(doc).to_string();
    my_defaults::row(doc, ui, form, Own::Overtravel, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_overtravel"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_overtravel"), &mut form.overtravel))
    });
    let minute = if unit == "in" { tr!("ui.cam_op_unit_ipm") } else { tr!("ui.cam_op_unit_mm_min") };
    tip(ui, tr!("ui.cam_op_tip_probe_feed"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_feed"), &[minute], |ui, _| {
            ui_kit::expr_row_positive(ui, &tr!("ui.cam_op_probe_feed_unit", unit = &unit), &mut form.probe_feed);
        });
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
    my_defaults::row(doc, ui, form, Own::ProbeClearance, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_probe_clearance"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_clearance"), &mut form.probe_clearance))
    });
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
        my_defaults::row(doc, ui, form, Own::CorrectionLimit, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_probe_limit"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_limit"), &mut form.probe_limit))
        });
    } else {
        my_defaults::row(doc, ui, form, Own::SizeTolerance, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_probe_size_tolerance"), |ui| {
                ui_kit::expr_row_positive(ui, tr!("ui.cam_op_probe_size_tolerance"), &mut form.probe_size_tolerance)
            })
        });
    }
}

/// A 3D toolpath's rarely changed settings, each on a line: where the tool may go (the boundary),
/// the faces it treats its own way, the holes it rides over, and the direction and tolerance.
fn lines_3d(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, off: &[(Rare, String)]) -> Press {
    let mut press = Press::None;
    // Flow and Blend run on the picked faces and nowhere else: they are the boundary.
    if !matches!(form.strategy, StrategyChoice::Flow | StrategyChoice::Blend) {
        let choices = crate::manufacture_boundary_form::choices(doc, form);
        // "The part outline (plus a tool width)": the line says it short, the list in full.
        let now = choices.iter().find(|(is, _)| *is == form.boundary).map_or("", |(_, words)| words);
        let now = now.split(['(', '\u{FF08}']).next().unwrap_or_default().trim();
        if fold_line(ui, "boundary", tr!("ui.cam_op_boundary"), now) {
            boundary_rows(doc, ui, form, &choices, &mut press);
        }
    }
    let groups = if form.groups.is_empty() { on_off(false).to_string() } else { form.groups.len().to_string() };
    if fold_line(ui, "groups", tr!("ui.cam_op_line_groups"), &groups) {
        group_rows(doc, ui, form, &mut press);
    }
    // Contours never cross an opening's mouth, and Flow's passes stop at the faces' edges: nothing
    // to ride over.
    let rides = matches!(form.strategy, StrategyChoice::Parallel | StrategyChoice::SteepShallow | StrategyChoice::Adaptive3d);
    if rides && fold_line(ui, "holes", tr!("ui.cam_op_line_holes"), on_off(form.cover_undrilled || form.cap_holes)) {
        my_defaults::row(doc, ui, form, Own::CoverUndrilled, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_cover_undrilled"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_cover_undrilled"), &mut form.cover_undrilled))
        });
        my_defaults::row(doc, ui, form, Own::CapHoles, |ui, form| {
            tip(ui, tr!("ui.cam_op_tip_cap_holes"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_cap_holes"), &mut form.cap_holes))
        });
        if form.cap_holes {
            my_defaults::row(doc, ui, form, Own::CapWidth, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_cap_holes"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_cap_width"), &mut form.cap_width))
            });
        }
    }
    // Roughing cuts one way or both by its own box, and has its tolerance with the passes.
    if form.strategy != StrategyChoice::Adaptive3d {
        let directions = [tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional"), tr!("ui.cam_op_direction_both")];
        let way = directions.get(form.cut_direction).copied().unwrap_or_default();
        if fold_line(ui, "tolerance", tr!("ui.cam_op_line_direction"), &format!("{way}, {}", form.tolerance.trim())) {
            my_defaults::row(doc, ui, form, Own::CutDirection, |ui, form| {
                tip(ui, tr!("ui.cam_op_tip_cut_direction"), |ui| {
                    ui_kit::choice_row(ui, tr!("ui.cam_op_direction"), "cam_op_cut_direction", &mut form.cut_direction, &directions)
                })
            });
            if form.strategy == StrategyChoice::SteepShallow {
                my_defaults::row(doc, ui, form, Own::Spiral, |ui, form| {
                    tip(ui, tr!("ui.cam_op_tip_spiral"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_spiral"), &mut form.spiral))
                });
            }
            tolerance_row(doc, ui, form, off);
        }
    }
    press
}

/// Which outline the tool stays in, and the faces that make it.
fn boundary_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, choices: &[(usize, &str)], press: &mut Press) {
    let before = form.boundary;
    let words: Vec<&str> = choices.iter().map(|(_, words)| *words).collect();
    let mut at = choices.iter().position(|(is, _)| *is == before).unwrap_or(0);
    tip(ui, tr!("ui.cam_op_tip_boundary"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_boundary"), "cam_op_boundary", &mut at, &words));
    form.boundary = choices.get(at).map_or(before, |(is, _)| *is);
    let fresh = form.boundary != before;
    if fresh && matches!(form.pick_into, PickInto::Boundary | PickInto::Limit) {
        form.pick_into = PickInto::Geometry;
    }
    if crate::manufacture_boundary_form::made(form) {
        crate::manufacture_boundary_form::rows(doc, ui, form, fresh);
    }
    if form.boundary == 2 {
        let count = form.boundary_faces.len().to_string();
        ui_kit::value_row(ui, "", &tr!("ui.cam_op_faces_picked", count = &count));
        if form.pick_into == PickInto::Boundary {
            ui_kit::status_line(ui, tr!("ui.cam_op_picking_boundary"), ui_kit::StatusTone::Dim);
            if action(ui, "cam_op_boundary_done", tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_pick_done")) {
                *press = Press::PickInto(PickInto::Geometry);
            }
        } else if action(ui, "cam_op_boundary_pick", tr!("ui.cam_op_pick_faces"), tr!("ui.cam_op_tip_pick_faces")) {
            *press = Press::PickInto(PickInto::Boundary);
        }
    }
    let held = matches!(form.strategy, StrategyChoice::Parallel | StrategyChoice::SteepShallow | StrategyChoice::Contour3d);
    if held && (form.boundary == 4 || crate::manufacture_boundary_form::made(form)) {
        let names = [tr!("ui.cam_op_limit_contact"), tr!("ui.cam_op_limit_center")];
        let mut at = usize::from(form.boundary_by == BoundaryBy::Center);
        tip(ui, tr!("ui.cam_op_tip_limit_by"), |ui| whole_choice_row(ui, tr!("ui.cam_op_limit_by"), "cam_op_limit_by", &mut at, &names));
        form.boundary_by = if at == 1 { BoundaryBy::Center } else { BoundaryBy::Contact };
    }
}

/// The groups of faces the tool stays off, cuts or rides over in its own way.
fn group_rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, press: &mut Press) {
    let roles = [tr!("ui.cam_op_group_avoid"), tr!("ui.cam_op_group_cut"), tr!("ui.cam_op_group_ride")];
    let [walls, floors, zero] = form.group_starts(doc);
    for (i, g) in form.groups.iter_mut().enumerate() {
        let number = (i + 1).to_string();
        let title = tr!("ui.cam_op_group", group = &number, count = &g.faces.len().to_string());
        if ui_kit::row(ui, &title, |ui| ui_kit::bin_button(ui, tr!("ui.cam_op_group_remove"))).clicked() {
            *press = Press::RemoveGroup(i);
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
                *press = Press::PickInto(PickInto::Geometry);
            }
        } else if action(ui, &format!("cam_op_group_pick_{i}"), tr!("ui.cam_op_pick_faces"), tr!("ui.cam_op_tip_pick_faces")) {
            *press = Press::PickInto(PickInto::Group(i));
        }
    }
    if tip(ui, tr!("ui.cam_op_tip_group_add"), |ui| ui_kit::action_row(ui, "cam_op_group_add", tr!("ui.cam_op_group_add"))) {
        *press = Press::AddGroup;
    }
}

/// The thread mill's rarely changed rows, in the More fold. Empty boxes are left to the thread or
/// the hole; a named thread gives its own hand and starts.
fn draw_thread_more(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, off: &[(Rare, String)]) {
    let named = named_thread(&form.thread);
    // A box is blank only while what it follows is not known: its hint says what is missing.
    let holes = if form.geometry.is_empty() { tr!("ui.cam_op_hint_pick_holes") } else { tr!("ui.cam_op_hint_each_hole") };
    let hands = [tr!("ui.cam_op_hand_right"), tr!("ui.cam_op_hand_left")];
    let hand = hands.get(named.as_ref().map_or(form.hand, |t| usize::from(t.left_hand))).copied().unwrap_or_default();
    let halves = [ui_kit::Half::list(ui, tr!("ui.cam_op_hand"), hand), ui_kit::Half::typed(ui, tr!("ui.cam_op_starts"), 3, "")];
    ui_kit::pair_row(ui, &halves, |ui, i| match (i, &named) {
        (0, Some(_)) => {
            let help = format!("{} {}", tr!("ui.cam_op_tip_hand"), tr!("ui.cam_op_from_thread", value = hand));
            tip(ui, &help, |ui| ui_kit::value_row(ui, tr!("ui.cam_op_hand"), hand));
        }
        (_, Some(t)) => {
            let starts = t.starts.to_string();
            let help = format!("{} {}", tr!("ui.cam_op_tip_starts"), tr!("ui.cam_op_from_thread", value = &starts));
            tip(ui, &help, |ui| ui_kit::value_row(ui, tr!("ui.cam_op_starts"), &starts));
        }
        (0, None) => {
            tip(ui, tr!("ui.cam_op_tip_hand"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_hand"), "cam_op_hand", &mut form.hand, &hands));
        }
        (_, None) => {
            tip(ui, tr!("ui.cam_op_tip_starts"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_starts"), &mut form.starts, ""));
        }
    });
    let directions = [tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional")];
    my_defaults::row(doc, ui, form, Own::ThreadDirection, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_direction"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam_op_direction"), "cam_op_direction", &mut form.direction, &directions)
        })
    });
    my_defaults::row(doc, ui, form, Own::RadialPasses, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_radial_passes"), |ui| {
            shop_box(ui, off, Rare::RadialPasses, tr!("ui.cam_op_radial_passes"), |ui| {
                ui_kit::text_row(ui, tr!("ui.cam_op_radial_passes"), &mut form.radial_passes, "");
            });
        })
    });
    my_defaults::row(doc, ui, form, Own::SpringPass, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_spring_pass"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_spring_pass"), &mut form.spring_pass))
    });
    tip(ui, tr!("ui.cam_op_tip_teeth_per_step"), |ui| {
        ui_kit::text_row(ui, tr!("ui.cam_op_teeth_per_step"), &mut form.teeth_per_step, tr!("ui.cam_op_hint_pick_tool"))
    });
    tip(ui, tr!("ui.cam_op_tip_major"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_major"), &mut form.major, holes));
    tip(ui, tr!("ui.cam_op_tip_thread_depth"), |ui| {
        ui_kit::text_row(ui, tr!("ui.cam_op_thread_depth"), &mut form.thread_depth, tr!("ui.cam_op_hint_set_depth"))
    });
    tip(ui, tr!("ui.cam_op_tip_thread_z"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_thread_z"), &[tr!("ui.cam_op_unit_top"), tr!("ui.cam_op_unit_bottom")], |ui, i| match i {
            0 => {
                tip(ui, tr!("ui.cam_op_tip_thread_top"), |ui| ui_kit::text_row(ui, tr!("ui.cam_op_thread_top"), &mut form.thread_top, holes));
            }
            _ => {
                tip(ui, tr!("ui.cam_op_tip_thread_bottom"), |ui| {
                    ui_kit::text_row(ui, tr!("ui.cam_op_thread_bottom"), &mut form.thread_bottom, holes)
                });
            }
        })
    });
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
    let doc = &app.session.doc;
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
        // A dash pasted from a print or a file name is the machine's own dash, not one left out.
        let plain = solidcraft_cam_engrave::plain_dashes(&form.text);
        if plain != form.text {
            form.text = plain;
        }
        // What the shop engraves most (George, 2026-12-07).
        let number = part_number(app).map(|n| solidcraft_cam_engrave::plain_dashes(&n));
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
    my_defaults::row(doc, ui, form, Own::LetterHeight, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_letter_height"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_letter_height"), &mut form.letter_height))
    });
    my_defaults::row(doc, ui, form, Own::EngraveDepth, |ui, form| {
        tip(ui, tr!("ui.cam_op_tip_depth"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_depth"), &mut form.depth))
    });
    tip(ui, tr!("ui.cam_op_tip_angle"), |ui| ui_kit::expr_row(ui, tr!("ui.cam_op_angle"), &mut form.angle));
    form.keep_text_held(&app.session.doc);
    if let Some(warning) = form.engrave_warning(&app.session.doc) {
        ui_kit::status_line(ui, &warning, ui_kit::StatusTone::Warning);
    }
}
