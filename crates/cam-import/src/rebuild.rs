//! An operation's optional `rebuild` block: what the exporter says the source operation was, in
//! Millmold's own terms, so the caller can make a live operation of it beside the locked one (plan
//! `cam-plan/Plan - Rebuilt SurfCAM operations (2026-12-09).md`).
//!
//! The block is neutral. The exporter, which knows its own program, maps the source's operation
//! type to one of [`RebuildKind`] and its settings to the fields below; this crate never reads a
//! source program's type or setting names (`source_type` and `source_settings` are only shown).
//! Every field but `kind` may be left out: what is missing takes Millmold's default, and the
//! caller says so. The exporter's own list of what it could not map comes in `gaps`.
//!
//! Lengths are in the job's units. Heights are along the operation's tool axis in its frame (the
//! setup's WCS, or its work plane): the same frame as its moves. Picks are in the model's
//! coordinates, like a setup's origin:
//!
//! - `edges`: the curves picked (a contour's chain), each a `line` (`from`, `to`), an `arc`
//!   (`from`, `to`, `center`, unit `normal`, turning anticlockwise about it from `from` to `to`),
//!   or `points` along any other curve.
//! - `faces`: the surfaces picked (a pocket's floor, a face op's top), each as points the
//!   exporter sampled on it, inside its trim.
//! - `holes`: one per hole drilled: the point on its axis where the cycle starts (`at`), the unit
//!   `axis` pointing out of the hole, the `depth` drilled below `at`, and its `diameter` when
//!   known.
//! - `boundary`: what a 3D operation was held within, as closed `chains` of the same curves.
//! - `surfaces`: faces a 3D operation keeps off (`avoid`) or cuts alone (`machine`).
//!
//! A block that can't be read never stops the operation: it imports locked, as a job without
//! the block would, and the report says why.

use serde::Deserialize;
use solidcraft_cam_model::{CutDirection, DrillCycle, Side, Vec3};

use crate::{MAX_LENGTH, MAX_SOURCE_CHARS, dot, norm, scaled};

/// At most this many curves, faces or holes in one operation's picks.
pub const MAX_PICKS: usize = 10_000;
/// At most this many sample points on one face.
pub const MAX_FACE_SAMPLES: usize = 1_000;
/// At most this many points along one curve.
pub const MAX_CURVE_POINTS: usize = 1_000;
/// At most this many gap lines and source settings in one block.
pub const MAX_GAPS: usize = 200;
/// The most roughing or finishing passes a contour takes.
const MAX_PASSES: u32 = 50;
/// How far an arc's end may be from its start's radius, mm.
const ARC_TOLERANCE: f64 = 0.001;
/// How far a direction's length may be from 1.
const UNIT_TOLERANCE: f64 = 1e-6;

/// The Millmold strategy an imported operation is rebuilt as (B1: the 2.5D ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RebuildKind {
    Face,
    Contour2d,
    Pocket2d,
    Drill,
    /// A chamfer on the picked top edges with a pointed tool: needs `chamfer_width`.
    Chamfer2d,
    /// As `Pocket2d`, with `optimal_load` in place of the step-over, and `rest`.
    Adaptive2d,
    /// Passes that follow the picked faces' own lines.
    Flow3d,
    /// Passes over the picked faces, from one curve along their edges to another.
    Blend3d,
    /// Straight rows followed over the faces.
    Parallel3d,
    /// Levels down the steep places and rows over the rest.
    SteepShallow3d,
    /// Levels down the walls.
    Contour3d,
    /// Roughing down in levels, each cleared as `Adaptive2d` is.
    Adaptive3d,
    /// The tool's tip along the picked lines, edges of the part or not.
    Trace,
}

impl RebuildKind {
    /// Whether it follows or clears down to the faces themselves, whatever its heights.
    pub fn is_3d(self) -> bool {
        use RebuildKind::{Adaptive3d, Blend3d, Contour3d, Flow3d, Parallel3d, SteepShallow3d};
        matches!(self, Flow3d | Blend3d | Parallel3d | SteepShallow3d | Contour3d | Adaptive3d)
    }
}

/// Where a step-over is measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepoverAt {
    /// Between the tool's tips.
    Tip,
    /// On the faces.
    Face,
}

/// Which way the tool stands to its boundary's curves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryTool {
    /// The whole tool stays within them.
    Inside,
    /// The tool's center does.
    #[default]
    Center,
    /// The tool goes just past them.
    Outside,
}

/// The boundary a 3D operation was held within.
#[derive(Clone, Debug, PartialEq)]
pub struct Boundary {
    /// Closed loops, each its curves in order (any of them may run backwards).
    pub chains: Vec<Vec<PickCurve>>,
    pub tool: BoundaryTool,
    /// How far out the boundary was moved, mm; below 0 it was moved in.
    pub offset: f64,
    /// It held where the tool touches the part, not where the tool is.
    pub contact: bool,
}

/// What a 3D operation does with picked faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMode {
    Avoid,
    Machine,
    Fixtures,
}

/// Faces a 3D operation treats their own way.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfacePick {
    pub mode: SurfaceMode,
    /// Every face not in another group, in place of `faces`.
    pub whole_model: bool,
    /// Each face, as the points sampled on it.
    pub faces: Vec<Vec<Vec3>>,
    pub wall_clearance: f64,
    pub floor_clearance: f64,
}

/// A picked curve, in model coordinates and millimetres.
#[derive(Clone, Debug, PartialEq)]
pub enum PickCurve {
    Line {
        from: Vec3,
        to: Vec3,
    },
    /// Anticlockwise about `normal` (unit) from `from` to `to`.
    Arc {
        from: Vec3,
        to: Vec3,
        center: Vec3,
        normal: Vec3,
    },
    /// A curve that is neither, as points along it: straight from each to the next.
    Points(Vec<Vec3>),
}

impl PickCurve {
    /// Where it starts and ends.
    pub fn ends(&self) -> [Vec3; 2] {
        match self {
            PickCurve::Line { from, to } | PickCurve::Arc { from, to, .. } => [*from, *to],
            PickCurve::Points(p) => [p.first().copied().unwrap_or_default(), p.last().copied().unwrap_or_default()],
        }
    }
}

/// A picked hole, in model coordinates and millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickHole {
    /// Where the cycle starts, on the hole's axis.
    pub at: Vec3,
    /// Unit, pointing out of the hole.
    pub axis: Vec3,
    /// Drilled below `at`, above 0.
    pub depth: f64,
    pub diameter: Option<f64>,
}

/// Heights along the operation's tool axis, in its frame, mm. `None`: Millmold's default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RebuildHeights {
    pub top: Option<f64>,
    pub bottom: Option<f64>,
    pub clearance: Option<f64>,
    pub retract: Option<f64>,
    /// Above `top`.
    pub feed_height: Option<f64>,
}

/// The level a height was measured from in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeightLevel {
    StockTop,
    StockBottom,
    ModelTop,
    ModelBottom,
    Contour,
    HoleTop,
    HoleBottom,
    /// The operation's own top, bottom, clearance or retract.
    Top,
    Bottom,
    Clearance,
    Retract,
    Origin,
    /// A picked face (`HeightSource::face`) or point.
    Pick,
}

/// Where one height came from: `offset` (mm) above `from`.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightSource {
    pub from: HeightLevel,
    pub offset: f64,
    /// The points sampled on the picked face. Empty: no face was picked.
    pub face: Vec<Vec3>,
}

/// Where each of [`RebuildHeights`]' heights came from; `None` where the job doesn't say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeightSources {
    pub top: Option<HeightSource>,
    pub bottom: Option<HeightSource>,
    pub clearance: Option<HeightSource>,
    pub retract: Option<HeightSource>,
}

/// An operation's `rebuild` block, read and in millimetres.
#[derive(Clone, Debug, PartialEq)]
pub struct Rebuild {
    pub kind: RebuildKind,
    /// The exporter's name for the source operation's type: shown, never parsed.
    pub source_type: String,
    pub heights: RebuildHeights,
    pub heights_from: HeightSources,
    pub stepdown: Option<f64>,
    pub stepover: Option<f64>,
    /// Where a blend's is measured.
    pub stepover_at: Option<StepoverAt>,
    /// How wide an adaptive's cut is held.
    pub optimal_load: Option<f64>,
    /// An adaptive cuts only what the toolpaths before it left.
    pub rest: bool,
    /// Stock left on walls (radial) and floors (axial); may be negative.
    pub wall_stock: Option<f64>,
    pub floor_stock: Option<f64>,
    /// Radians. `None`: the source plunged (Millmold's default is no ramp either; George,
    /// 2026-12-08).
    pub ramp_angle: Option<f64>,
    /// A contour's roughing passes and, after them, its finishing passes and how far apart those are.
    pub roughing_passes: Option<u32>,
    pub finish_passes: Option<u32>,
    pub finish_stepover: Option<f64>,
    /// Its last finishing pass is run a second time at the same size.
    pub repeat_finish: bool,
    /// A contour's roughing passes ran only where stock stood (true) or their whole length.
    pub take_stock: Option<bool>,
    /// Which side of the picked edges a contour cuts.
    pub side: Option<Side>,
    pub cycle: Option<DrillCycle>,
    /// A chamfer's width on the top face, and how far the tip runs below the chamfer's lower
    /// edge (mm), as `Strategy::Chamfer2d` takes them.
    pub chamfer_width: Option<f64>,
    pub tip_offset: Option<f64>,
    /// A scallop height to leave, in place of the step-over.
    pub cusp: Option<f64>,
    /// How far each pass carries on past the faces' edges.
    pub extension: Option<f64>,
    /// How far a 3D path may stand from the exact one.
    pub tolerance: Option<f64>,
    /// The source held the cut to a range of slopes.
    pub slope_limits: bool,
    /// The slopes it kept to, radians from flat: all of them where the job gives none.
    pub slopes: [f64; 2],
    /// Where a steep and shallow changes from levels to rows, radians from flat.
    pub steep_angle: Option<f64>,
    /// The way a finish's rows run, radians anticlockwise from X in the operation's frame.
    pub angle: Option<f64>,
    pub direction: Option<CutDirection>,
    /// Levels are joined into one spiral down where they close round.
    pub spiral: bool,
    /// The source cut in several layers down to the faces.
    pub layers: bool,
    /// The finer steps an adaptive goes back up in between its levels.
    pub fine_stepdown: Option<f64>,
    /// An adaptive adds a level at each flat.
    pub flats: bool,
    /// The exporter's lines of what it could not map, in shop words.
    pub gaps: Vec<String>,
    /// The source's own setting names and values, shown on the sheet; never decide.
    pub source_settings: serde_json::Map<String, serde_json::Value>,
    pub edges: Vec<PickCurve>,
    /// The curves a blend runs between, in its order, each the picks it is made of.
    pub curves: Vec<Vec<PickCurve>>,
    /// Each face picked, as the points sampled on it.
    pub faces: Vec<Vec<Vec3>>,
    pub holes: Vec<PickHole>,
    /// The source took every hole of a picked one's diameter.
    pub same_diameter: bool,
    pub boundary: Option<Boundary>,
    pub surfaces: Vec<SurfacePick>,
    /// The job says the source made it on the setup's part alone. False when it doesn't say.
    pub on_setup_part: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RebuildIn {
    kind: RebuildKind,
    #[serde(default)]
    source_type: String,
    top: Option<f64>,
    bottom: Option<f64>,
    clearance: Option<f64>,
    retract: Option<f64>,
    feed_height: Option<f64>,
    #[serde(default)]
    heights_from: HeightsFromIn,
    stepdown: Option<f64>,
    stepover: Option<f64>,
    stepover_at: Option<StepoverAt>,
    optimal_load: Option<f64>,
    #[serde(default)]
    rest: bool,
    wall_stock: Option<f64>,
    floor_stock: Option<f64>,
    /// Degrees from flat.
    ramp_angle: Option<f64>,
    roughing_passes: Option<u32>,
    finish_passes: Option<u32>,
    finish_stepover: Option<f64>,
    #[serde(default)]
    repeat_finish: bool,
    take_stock: Option<bool>,
    #[serde(default)]
    extensions: Vec<ExtensionIn>,
    side: Option<Side>,
    cycle: Option<DrillCycle>,
    #[serde(default)]
    same_diameter: bool,
    chamfer_width: Option<f64>,
    tip_offset: Option<f64>,
    cusp: Option<f64>,
    extension: Option<f64>,
    tolerance: Option<f64>,
    /// Degrees from flat.
    slope_from: Option<f64>,
    slope_to: Option<f64>,
    steep_angle: Option<f64>,
    /// Degrees from X.
    angle: Option<f64>,
    direction: Option<CutDirection>,
    #[serde(default)]
    spiral: bool,
    #[serde(default)]
    layers: bool,
    fine_stepdown: Option<f64>,
    #[serde(default)]
    flats: bool,
    #[serde(default)]
    gaps: Vec<String>,
    #[serde(default)]
    source_settings: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    picks: PicksIn,
    own_model: Option<OwnModelIn>,
}

/// The model the source made this one toolpath on, where that isn't just its setup's part.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnModelIn {
    mode: OwnModelMode,
    #[serde(default)]
    bodies: Vec<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OwnModelMode {
    /// Beside the setup's part.
    Add,
    /// In place of it.
    Replace,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HeightsFromIn {
    top: Option<HeightFromIn>,
    bottom: Option<HeightFromIn>,
    clearance: Option<HeightFromIn>,
    retract: Option<HeightFromIn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeightFromIn {
    from: HeightLevel,
    #[serde(default)]
    offset: f64,
    face: Option<FaceIn>,
    point: Option<Vec3>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PicksIn {
    #[serde(default)]
    edges: Vec<CurveIn>,
    #[serde(default)]
    curves: Vec<Vec<CurveIn>>,
    #[serde(default)]
    faces: Vec<FaceIn>,
    #[serde(default)]
    holes: Vec<HoleIn>,
    #[serde(default)]
    hole_faces: Vec<FaceIn>,
    boundary: Option<BoundaryIn>,
    #[serde(default)]
    surfaces: Vec<SurfaceIn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoundaryIn {
    chains: Vec<Vec<CurveIn>>,
    #[serde(default)]
    tool: BoundaryTool,
    #[serde(default)]
    offset: f64,
    #[serde(default)]
    contact: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SurfaceIn {
    mode: SurfaceMode,
    #[serde(default)]
    whole_model: bool,
    #[serde(default)]
    faces: Vec<FaceIn>,
    #[serde(default)]
    wall_clearance: f64,
    #[serde(default)]
    floor_clearance: f64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CurveIn {
    Line { from: Vec3, to: Vec3 },
    Arc { from: Vec3, to: Vec3, center: Vec3, normal: Vec3 },
    Points { points: Vec<Vec3> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FaceIn {
    samples: Vec<Vec3>,
}

/// How far an open chain was made longer past one of its ends.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtensionIn {
    at: Vec3,
    by: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoleIn {
    at: Vec3,
    axis: Vec3,
    depth: f64,
    diameter: Option<f64>,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn point(what: &str, p: Vec3, k: f64) -> Result<Vec3, String> {
    let p = scaled(p, k);
    if p.iter().all(|c| c.is_finite() && c.abs() <= MAX_LENGTH) { Ok(p) } else { Err(format!("{what} is not a usable point")) }
}

fn unit(what: &str, v: Vec3) -> Result<Vec3, String> {
    let n = norm(&v);
    if n.is_finite() && (n - 1.0).abs() <= UNIT_TOLERANCE { Ok(scaled(v, 1.0 / n)) } else { Err(format!("{what} is not a unit direction")) }
}

/// A length in mm: finite, within the model's reach, and of the sign `sign` asks.
fn length(what: &str, v: Option<f64>, k: f64, sign: Sign) -> Result<Option<f64>, String> {
    let Some(v) = v else { return Ok(None) };
    let v = v * k;
    let ok = v.is_finite()
        && v.abs() <= MAX_LENGTH
        && match sign {
            Sign::Positive => v > 0.0,
            Sign::NotNegative => v >= 0.0,
            Sign::Any => true,
        };
    if ok { Ok(Some(v)) } else { Err(format!("its {what} is not a usable length")) }
}

#[derive(Clone, Copy)]
enum Sign {
    Positive,
    NotNegative,
    Any,
}

fn text(what: &str, s: &str) -> Result<(), String> {
    if s.chars().count() > MAX_SOURCE_CHARS { Err(format!("its {what} is longer than {MAX_SOURCE_CHARS} characters")) } else { Ok(()) }
}

fn curve(c: CurveIn, k: f64) -> Result<PickCurve, String> {
    match c {
        CurveIn::Line { from, to } => {
            let (from, to) = (point("a picked line's start", from, k)?, point("a picked line's end", to, k)?);
            if norm(&sub(to, from)) <= ARC_TOLERANCE {
                return Err("a picked line has no length".into());
            }
            Ok(PickCurve::Line { from, to })
        }
        CurveIn::Arc { from, to, center, normal } => {
            let from = point("a picked arc's start", from, k)?;
            let to = point("a picked arc's end", to, k)?;
            let center = point("a picked arc's center", center, k)?;
            let normal = unit("a picked arc's normal", normal)?;
            let (a, b) = (sub(from, center), sub(to, center));
            let (ra, rb) = (norm(&a), norm(&b));
            if ra <= ARC_TOLERANCE
                || (ra - rb).abs() > ARC_TOLERANCE
                || dot(&a, &normal).abs() > ARC_TOLERANCE
                || dot(&b, &normal).abs() > ARC_TOLERANCE
            {
                return Err("a picked arc's ends are not on one circle about its center, square to its normal".into());
            }
            Ok(PickCurve::Arc { from, to, center, normal })
        }
        CurveIn::Points { points } => {
            if !(2..=MAX_CURVE_POINTS).contains(&points.len()) {
                return Err(format!("a picked curve gives 2 to {MAX_CURVE_POINTS} points"));
            }
            let points = points.into_iter().map(|p| point("a picked curve's point", p, k)).collect::<Result<Vec<_>, _>>()?;
            if points.windows(2).any(|w| norm(&sub(w[1], w[0])) <= ARC_TOLERANCE) {
                return Err("two points in a row on a picked curve are the same".into());
            }
            Ok(PickCurve::Points(points))
        }
    }
}

fn cycle(c: DrillCycle, k: f64) -> Result<DrillCycle, String> {
    let dwell = |s: f64| if s.is_finite() && (0.0..=60.0).contains(&s) { Ok(s) } else { Err("its dwell must be 0 to 60 seconds".to_string()) };
    let peck = |p: f64| length("peck", Some(p), k, Sign::Positive).map(|v| v.unwrap_or(0.0));
    Ok(match c {
        DrillCycle::Drill { dwell_s } => DrillCycle::Drill { dwell_s: dwell(dwell_s)? },
        DrillCycle::Bore { dwell_s } => DrillCycle::Bore { dwell_s: dwell(dwell_s)? },
        DrillCycle::Peck { peck: p } => DrillCycle::Peck { peck: peck(p)? },
        DrillCycle::ChipBreak { peck: p } => DrillCycle::ChipBreak { peck: peck(p)? },
        DrillCycle::Tap { rigid } => DrillCycle::Tap { rigid },
    })
}

fn samples(f: FaceIn, k: f64) -> Result<Vec<Vec3>, String> {
    if f.samples.is_empty() || f.samples.len() > MAX_FACE_SAMPLES {
        return Err(format!("a picked face gives 1 to {MAX_FACE_SAMPLES} sample points"));
    }
    f.samples.into_iter().map(|p| point("a picked face's sample", p, k)).collect()
}

fn boundary(b: BoundaryIn, k: f64) -> Result<Boundary, String> {
    if b.chains.is_empty() || b.chains.iter().any(Vec::is_empty) || b.chains.iter().map(Vec::len).sum::<usize>() > MAX_PICKS {
        return Err(format!("its boundary gives 1 to {MAX_PICKS} curves, and none of its chains is empty"));
    }
    Ok(Boundary {
        chains: b.chains.into_iter().map(|chain| chain.into_iter().map(|c| curve(c, k)).collect()).collect::<Result<_, _>>()?,
        tool: b.tool,
        offset: length("boundary's offset", Some(b.offset), k, Sign::Any)?.unwrap_or(0.0),
        contact: b.contact,
    })
}

fn surface(s: SurfaceIn, k: f64) -> Result<SurfacePick, String> {
    if s.faces.len() > MAX_PICKS || s.whole_model != s.faces.is_empty() {
        return Err(format!("a group of its surfaces is the whole model or 1 to {MAX_PICKS} faces"));
    }
    let clearance = |v: f64| Ok::<_, String>(length("clearance off a group of its surfaces", Some(v), k, Sign::NotNegative)?.unwrap_or(0.0));
    Ok(SurfacePick {
        mode: s.mode,
        whole_model: s.whole_model,
        wall_clearance: clearance(s.wall_clearance)?,
        floor_clearance: clearance(s.floor_clearance)?,
        faces: s.faces.into_iter().map(|f| samples(f, k)).collect::<Result<_, _>>()?,
    })
}

fn height_source(h: Option<HeightFromIn>, k: f64) -> Result<Option<HeightSource>, String> {
    let Some(h) = h else { return Ok(None) };
    if (h.from == HeightLevel::Pick) != (h.face.is_some() != h.point.is_some()) || (h.face.is_some() && h.point.is_some()) {
        return Err("a height measured from a pick gives its face or its point, and no other height gives one".into());
    }
    // A point is checked, and its height stays the number the job gave.
    h.point.map(|p| point("a height's picked point", p, k)).transpose()?;
    let face = h.face.map(|f| samples(f, k)).transpose()?.unwrap_or_default();
    Ok(Some(HeightSource { from: h.from, offset: length("height's offset", Some(h.offset), k, Sign::Any)?.unwrap_or(0.0), face }))
}

/// Why an operation made on a model of its own stays locked: on its setup's part it would cut away
/// what only that model has (a fillet), or drop into a hole that model leaves out.
fn own_model(m: &OwnModelIn) -> Result<String, String> {
    if m.bodies.len() > MAX_PICKS {
        return Err(format!("its own model names more than {MAX_PICKS} bodies"));
    }
    m.bodies.iter().try_for_each(|b| text("own model's name", b))?;
    let named = m.bodies.iter().take(3).map(|b| format!("\"{b}\"")).collect::<Vec<_>>().join(", ");
    let more = if m.bodies.len() > 3 { format!(" and {} more", m.bodies.len() - 3) } else { String::new() };
    let named = if named.is_empty() { named } else { format!(" ({named}{more})") };
    let how = match m.mode {
        OwnModelMode::Add => "as well as",
        OwnModelMode::Replace => "in place of",
    };
    Ok(format!("it was made on a model of its own{named} {how} the setup's part, and Millmold can't give one toolpath its own model yet"))
}

/// Reads an operation's `rebuild` block, `k` mm to the job's unit.
pub(crate) fn read(raw: serde_json::Value, k: f64) -> Result<Rebuild, String> {
    let r: RebuildIn = serde_json::from_value(raw).map_err(|e| {
        let e = e.to_string();
        // A newer exporter's field or kind: safe to leave locked, but not a bad job.
        if e.contains("unknown field") || e.contains("unknown variant") {
            format!("its rebuild block holds something this Millmold doesn't know, so the exporter is newer than this Millmold ({e})")
        } else {
            format!("its rebuild block can't be read ({e})")
        }
    })?;
    if let Some(m) = &r.own_model {
        return Err(own_model(m)?);
    }
    text("source type", &r.source_type)?;
    if r.gaps.len() > MAX_GAPS || r.source_settings.len() > MAX_GAPS {
        return Err(format!("its rebuild block holds more than {MAX_GAPS} gaps or source settings"));
    }
    if r.gaps.iter().any(|g| g.trim().is_empty()) {
        return Err("a gap line in its rebuild block is empty".into());
    }
    for g in &r.gaps {
        text("gap line", g)?;
    }
    let settings_len = serde_json::to_string(&r.source_settings).map_or(usize::MAX, |s| s.len());
    if settings_len > 16 * MAX_SOURCE_CHARS {
        return Err("its source settings are too long".into());
    }
    let heights = RebuildHeights {
        top: length("top", r.top, k, Sign::Any)?,
        bottom: length("bottom", r.bottom, k, Sign::Any)?,
        clearance: length("clearance height", r.clearance, k, Sign::Any)?,
        retract: length("retract height", r.retract, k, Sign::Any)?,
        feed_height: length("feed height", r.feed_height, k, Sign::NotNegative)?,
    };
    if let (Some(t), Some(b)) = (heights.top, heights.bottom)
        && b > t
    {
        return Err("its bottom is above its top".into());
    }
    let ramp_angle = match r.ramp_angle {
        None => None,
        Some(d) if d.is_finite() && d > 0.0 && d <= 90.0 => Some(d.to_radians()),
        Some(_) => return Err("its ramp angle must be above 0 and at most 90 degrees".into()),
    };
    if r.roughing_passes.is_some_and(|n| !(1..=MAX_PASSES).contains(&n)) || r.finish_passes.is_some_and(|n| n > MAX_PASSES) {
        return Err(format!("it takes 1 to {MAX_PASSES} roughing passes and up to {MAX_PASSES} finishing passes"));
    }
    if r.finish_passes.is_some_and(|n| n > 1) && r.finish_stepover.is_none() {
        return Err("it has more than one finishing pass, and not how far apart they are".into());
    }
    let chamfer_width = length("chamfer width", r.chamfer_width, k, Sign::Positive)?;
    let tip_offset = length("tip offset", r.tip_offset, k, Sign::NotNegative)?;
    if r.kind == RebuildKind::Chamfer2d && chamfer_width.is_none() {
        return Err("its chamfer gives no chamfer_width".into());
    }
    for (what, degrees) in [("slope limits", r.slope_from), ("slope limits", r.slope_to), ("steep angle", r.steep_angle)] {
        if degrees.is_some_and(|d| !(0.0..=90.0).contains(&d)) {
            return Err(format!("its {what} must be 0 to 90 degrees"));
        }
    }
    let slope_limits = r.slope_from.is_some_and(|d| d > 0.0) || r.slope_to.is_some_and(|d| d < 90.0);
    let slopes = [r.slope_from.unwrap_or(0.0).to_radians(), r.slope_to.unwrap_or(90.0).to_radians()];
    if slopes[0] >= slopes[1] {
        return Err("its slopes end no steeper than they start".into());
    }
    if r.angle.is_some_and(|a| !(-360.0..=360.0).contains(&a)) {
        return Err("its pass angle must be -360 to 360 degrees".into());
    }
    let picks = r.picks;
    if picks.edges.len() > MAX_PICKS || picks.faces.len() > MAX_PICKS || picks.holes.len() > MAX_PICKS || picks.surfaces.len() > MAX_GAPS {
        return Err(format!("its picks hold more than {MAX_PICKS} curves, faces or holes"));
    }
    if picks.hole_faces.len() > MAX_PICKS || r.extensions.len() > MAX_PICKS {
        return Err(format!("it holds more than {MAX_PICKS} hole faces or extensions"));
    }
    if picks.curves.iter().any(Vec::is_empty) || picks.curves.iter().map(Vec::len).sum::<usize>() > MAX_PICKS {
        return Err(format!("the curves it runs between are up to {MAX_PICKS} picks, and none is empty"));
    }
    // Both are only checked: `holes` and the moves say the same.
    for f in picks.hole_faces {
        samples(f, k)?;
    }
    for e in r.extensions {
        point("a lengthened end", e.at, k)?;
        length("extension", Some(e.by), k, Sign::Any)?;
    }
    let edges = picks.edges.into_iter().map(|c| curve(c, k)).collect::<Result<Vec<_>, _>>()?;
    let curves =
        picks.curves.into_iter().map(|run| run.into_iter().map(|c| curve(c, k)).collect::<Result<Vec<_>, _>>()).collect::<Result<Vec<_>, _>>()?;
    let mut faces = Vec::with_capacity(picks.faces.len());
    for f in picks.faces {
        faces.push(samples(f, k)?);
    }
    let mut holes = Vec::with_capacity(picks.holes.len());
    for h in picks.holes {
        holes.push(PickHole {
            at: point("a picked hole's start", h.at, k)?,
            axis: unit("a picked hole's axis", h.axis)?,
            depth: length("hole depth", Some(h.depth), k, Sign::Positive)?.unwrap_or(0.0),
            diameter: length("hole diameter", h.diameter, k, Sign::Positive)?,
        });
    }
    Ok(Rebuild {
        kind: r.kind,
        source_type: r.source_type,
        heights,
        heights_from: HeightSources {
            top: height_source(r.heights_from.top, k)?,
            bottom: height_source(r.heights_from.bottom, k)?,
            clearance: height_source(r.heights_from.clearance, k)?,
            retract: height_source(r.heights_from.retract, k)?,
        },
        stepdown: length("step-down", r.stepdown, k, Sign::Positive)?,
        stepover: length("step-over", r.stepover, k, Sign::Positive)?,
        stepover_at: r.stepover_at,
        optimal_load: length("optimal load", r.optimal_load, k, Sign::Positive)?,
        rest: r.rest,
        wall_stock: length("wall stock to leave", r.wall_stock, k, Sign::Any)?,
        floor_stock: length("floor stock to leave", r.floor_stock, k, Sign::Any)?,
        ramp_angle,
        roughing_passes: r.roughing_passes,
        finish_passes: r.finish_passes,
        finish_stepover: length("finishing step-over", r.finish_stepover, k, Sign::Positive)?,
        take_stock: r.take_stock,
        repeat_finish: r.repeat_finish,
        same_diameter: r.same_diameter,
        side: r.side,
        cycle: r.cycle.map(|c| cycle(c, k)).transpose()?,
        chamfer_width,
        tip_offset,
        cusp: length("scallop height", r.cusp, k, Sign::Positive)?,
        extension: length("extension", r.extension, k, Sign::NotNegative)?,
        tolerance: length("tolerance", r.tolerance, k, Sign::Positive)?,
        slope_limits,
        slopes,
        steep_angle: r.steep_angle.map(f64::to_radians),
        angle: r.angle.map(f64::to_radians),
        direction: r.direction,
        spiral: r.spiral,
        layers: r.layers,
        fine_stepdown: length("fine step-down", r.fine_stepdown, k, Sign::Positive)?,
        flats: r.flats,
        on_setup_part: false,
        gaps: r.gaps,
        source_settings: r.source_settings,
        edges,
        curves,
        faces,
        holes,
        boundary: picks.boundary.map(|b| boundary(b, k)).transpose()?,
        surfaces: picks.surfaces.into_iter().map(|s| surface(s, k)).collect::<Result<_, _>>()?,
    })
}
