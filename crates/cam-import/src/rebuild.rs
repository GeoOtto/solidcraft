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
//! - `edges`: the curves picked (a contour's chain), each a `line` (`from`, `to`) or an `arc`
//!   (`from`, `to`, `center`, unit `normal`, turning anticlockwise about it from `from` to `to`).
//! - `faces`: the surfaces picked (a pocket's floor, a face op's top), each as points the
//!   exporter sampled on it, inside its trim.
//! - `holes`: one per hole drilled: the point on its axis where the cycle starts (`at`), the unit
//!   `axis` pointing out of the hole, the `depth` drilled below `at`, and its `diameter` when
//!   known.
//!
//! A block that can't be read never stops the operation: it imports locked, as a job without
//! the block would, and the report says why.

use serde::Deserialize;
use solidcraft_cam_model::{DrillCycle, Side, Vec3};

use crate::{MAX_LENGTH, MAX_SOURCE_CHARS, dot, norm, scaled};

/// At most this many curves, faces or holes in one operation's picks.
pub const MAX_PICKS: usize = 10_000;
/// At most this many sample points on one face.
pub const MAX_FACE_SAMPLES: usize = 1_000;
/// At most this many gap lines and source settings in one block.
pub const MAX_GAPS: usize = 200;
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
}

/// A picked curve, in model coordinates and millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// An operation's `rebuild` block, read and in millimetres.
#[derive(Clone, Debug, PartialEq)]
pub struct Rebuild {
    pub kind: RebuildKind,
    /// The exporter's name for the source operation's type: shown, never parsed.
    pub source_type: String,
    pub heights: RebuildHeights,
    pub stepdown: Option<f64>,
    pub stepover: Option<f64>,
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
    /// Which side of the picked edges a contour cuts.
    pub side: Option<Side>,
    pub cycle: Option<DrillCycle>,
    /// A chamfer's width on the top face, and how far the tip runs below the chamfer's lower
    /// edge (mm), as `Strategy::Chamfer2d` takes them.
    pub chamfer_width: Option<f64>,
    pub tip_offset: Option<f64>,
    /// The exporter's lines of what it could not map, in shop words.
    pub gaps: Vec<String>,
    /// The source's own setting names and values, shown on the sheet; never decide.
    pub source_settings: serde_json::Map<String, serde_json::Value>,
    pub edges: Vec<PickCurve>,
    /// Each face picked, as the points sampled on it.
    pub faces: Vec<Vec<Vec3>>,
    pub holes: Vec<PickHole>,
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
    stepdown: Option<f64>,
    stepover: Option<f64>,
    optimal_load: Option<f64>,
    #[serde(default)]
    rest: bool,
    wall_stock: Option<f64>,
    floor_stock: Option<f64>,
    /// Degrees from flat.
    ramp_angle: Option<f64>,
    side: Option<Side>,
    cycle: Option<DrillCycle>,
    chamfer_width: Option<f64>,
    tip_offset: Option<f64>,
    #[serde(default)]
    gaps: Vec<String>,
    #[serde(default)]
    source_settings: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    picks: PicksIn,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PicksIn {
    #[serde(default)]
    edges: Vec<CurveIn>,
    #[serde(default)]
    faces: Vec<FaceIn>,
    #[serde(default)]
    holes: Vec<HoleIn>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CurveIn {
    Line { from: Vec3, to: Vec3 },
    Arc { from: Vec3, to: Vec3, center: Vec3, normal: Vec3 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FaceIn {
    samples: Vec<Vec3>,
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
    let chamfer_width = length("chamfer width", r.chamfer_width, k, Sign::Positive)?;
    let tip_offset = length("tip offset", r.tip_offset, k, Sign::NotNegative)?;
    if r.kind == RebuildKind::Chamfer2d && chamfer_width.is_none() {
        return Err("its chamfer gives no chamfer_width".into());
    }
    let picks = r.picks;
    if picks.edges.len() > MAX_PICKS || picks.faces.len() > MAX_PICKS || picks.holes.len() > MAX_PICKS {
        return Err(format!("its picks hold more than {MAX_PICKS} curves, faces or holes"));
    }
    let edges = picks.edges.into_iter().map(|c| curve(c, k)).collect::<Result<Vec<_>, _>>()?;
    let mut faces = Vec::with_capacity(picks.faces.len());
    for f in picks.faces {
        if f.samples.is_empty() || f.samples.len() > MAX_FACE_SAMPLES {
            return Err(format!("a picked face gives 1 to {MAX_FACE_SAMPLES} sample points"));
        }
        faces.push(f.samples.into_iter().map(|p| point("a picked face's sample", p, k)).collect::<Result<Vec<_>, _>>()?);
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
        stepdown: length("step-down", r.stepdown, k, Sign::Positive)?,
        stepover: length("step-over", r.stepover, k, Sign::Positive)?,
        optimal_load: length("optimal load", r.optimal_load, k, Sign::Positive)?,
        rest: r.rest,
        wall_stock: length("wall stock to leave", r.wall_stock, k, Sign::Any)?,
        floor_stock: length("floor stock to leave", r.floor_stock, k, Sign::Any)?,
        ramp_angle,
        side: r.side,
        cycle: r.cycle.map(|c| cycle(c, k)).transpose()?,
        chamfer_width,
        tip_offset,
        gaps: r.gaps,
        source_settings: r.source_settings,
        edges,
        faces,
        holes,
    })
}
