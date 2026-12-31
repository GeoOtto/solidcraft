//! SolidCraft CAM: the shared data model.
//!
//! Every CAM workstream (tool library import, toolpath strategies, posts, kinematics, simulation,
//! the Manufacture workspace and the ProShop link) talks through these types and nothing else.
//! Changes here are owned by the CAM integrator (see `cam-plan/INTERFACES.md`): propose them in a
//! pull request to the `cam` branch, never change them inside a workstream branch.
//!
//! Conventions, fixed for every module:
//! - Lengths are millimetres, angles are radians (SolidCraft's internal units), feeds are mm/min,
//!   speeds are rpm. Inch and degree output is the post's job, never the model's.
//! - Coordinates are right-handed. A toolpath is in its setup's WCS. The tool axis points from
//!   the tool tip up the shank (+Z for a plain 3-axis cut).
//! - Independence (AGENTS.md ground rules): nothing here, and no fixture, comes from a commercial
//!   CAD or CAM product. Formats and behaviour come from public documentation (for example Haas
//!   programming manuals) and general machining practice.
//! - Everything is plain data with serde, so a design file, a test fixture and an MCP call all
//!   carry the same JSON.
#![forbid(unsafe_code)]

pub mod auto;
pub mod copies;
pub mod edit;
pub mod fixture;
pub mod formula;
pub mod level;
pub mod machine;
pub mod manual;
pub mod nc;
pub mod nc_time;
pub mod operation;
mod pasted;
pub mod post;
pub mod pre_op;
pub mod probe;
pub mod setup;
pub mod tool;
pub mod toolpath;
pub mod zero;

pub use edit::{Boundary, BoundarySeg, EditKind, Keep, Lead, LinkKind, PassRef, SkipReason, ToolpathEdit};
pub use fixture::{
    ChangedPart, DesignPiece, DovetailRule, FixtureAvoid, FixtureConfig, FixtureDef, FixtureGroup, FixtureKind, FixtureLibrary, FixturePart, FixtureUse, Frame, HeldShape,
    JawBlank, JawCut, JawTurn, JawsTurned, ReversedJaws, JawGrip, JawMix, JawPair, JawPoint, JawSet, JawStep, JointMiss, LEAST_GRIP, ModelRef, Mount, Opening, OwnJaw, Parallels, PartPoint, PartRole, PieceChild, PieceJoint, PieceRead, QuarterTurn, Seat, SetupFinding, Slide, SoftJawNote, StockAxis, StockJoint, Tenon,
    holding_use,
};
pub use formula::{FieldFormula, FieldKind};
pub use machine::{Axis, AxisKind, BodyMount, BodyRole, BodyShape, Machine, MachineBody, MachineTiming, Primitive, RapidMode, RotaryLimits, TABLE_TOP_MAX, TableTop, check_bodies};
pub use manual::{BREAK_TOLERANCE_MAX, DWELL_MAX, DWELL_MIN, MANUAL_LINE_MAX, MANUAL_LINES_MAX, MANUAL_TEXT_MAX, ManualAction, ManualNc};
pub use nc::{NcAxes, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, NcSection};
pub use nc_time::{NcTime, NcTimeParts, NcTimeSection, NotTimed, NotTimedKind};
pub use operation::{
    BetweenPasses, BlendCurves, BlendOrder, Boundary3d, BoundaryAround, BoundaryBy, CONTOUR_OVERLAP, Compensation, CutDirection,
    DRILL_BREAK_THROUGH, DRILL_USUAL_POINT,
    DEFAULT_CHAMFER_CUSP, DEFAULT_DRILL_FEED_HEIGHT, DrillCycle, DrillTop, EdgeProfile, Engrave, EngraveContent, FACE_ARC_OF_DIAMETER, FACE_LEAST_RUN_OUT,
    FACE_RUN_OUT_OF_DIAMETER, FaceDirection, FaceEnds, FeedField, FeedFrom, FeedsSource, FilledFeed, FlowLines, HeavyBite, HeightFrom, HeightLevels,
    HeightRef, HeightRefs, HoleChamfer, ImportCompare, ImportInAir, ImportedFrom, Leads, LockedCheckKey, LockedModel, LockedToolpath, LoopSide,
    MAX_EDGE_BAND, MAX_TABS, MultiAxisStrategy, Operation, OperationKind, OwnModel, Passes, ROUGH_LEAVES_OF_DIAMETER, ResolvedHeights, SameSize,
    ShallowPasses, Side, SketchCurves, Strategy, SurfaceGroup, SurfaceRole, TabPlacement, Tabs, ThreadDirection, ThreadFeed, ThreadHand,
    TraceChamfer, UnresolvedHeight, chamfer_whole_width, rough_leaves,
};
pub use post::{ControlSmoothing, ParkAtEnd, PostOptions, Units};
pub use pre_op::{PRE_OP_ANGLE_TOL, PRE_OP_LENGTH_TOL, pre_op_findings};
pub use probe::{
    AngleSettings, AngleUse, DEFAULT_ANGLE_TOLERANCE, DEFAULT_CORRECTION_LIMIT, DEFAULT_SIZE_TOLERANCE, MAX_PROBE_PICKS, Probe, ProbeAxis,
    ProbeCycle, ProbeKind, ProbeLeftOut, ProbePrint, ProbeUpdate, angle_probe_not_first,
};
pub use setup::{
    FixtureLink, OFFSET_PLACE_MAX, OffsetFrom, OffsetPlace, PostLeftOut, Run, RunOn, RunOrder, SawCut, Setup, Stock, StockChange, StockRule,
    TypedStock, Visit, Wcs, WorkOffset, post_slot, run_visits,
};
pub use tool::{Holder, HolderSegment, LIBRARY_NAME_MAX, Preset, Tool, ToolDrift, ToolKind, ToolLibrary, ToolSource, library_name_problem};
pub use level::Level;
pub use pasted::{PasteCheck, Pasted};
pub use toolpath::{
    CompSide, CompSpan, Coolant, Finding, FindingKind, JAWS_IN_DOUBT, LIBRARY_GONE, LIBRARY_NEWER, LOCKED_WHY, LeftOutChar, Move, MoveKind, MoveRole, STOCK_STANDS_IN, ShownMove, TOO_LONG, Toolpath,
    check_control_profile, comp_left_off, comp_notes, compensation_spans, engrave_left_out_text, kept_off_as_drawn, made_without_original, note_text, says_too_long, says_why_locked,
    stock_change_broken_text,
};
pub use zero::{
    BoxOf, BoxSide, DatumKind, FixtureDatum, MAX_ZERO_PICKS, MAX_ZERO_RULES, SetupAxis, ZERO_AGREE_TOL, ZERO_MOVED_TOL, ZERO_SAME_DIRECTION,
    ZERO_SQUARE_ENOUGH, ZeroGeometry, ZeroPick, ZeroRule, ZeroSolve, moved_along, on_axes,
};

/// The model's version, written into every saved CAM document. Bump it on any breaking change.
pub const MODEL_VERSION: u32 = 1;

/// A point or vector in millimetres.
pub type Vec3 = [f64; 3];
