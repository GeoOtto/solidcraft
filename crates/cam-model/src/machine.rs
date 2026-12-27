//! Machines: the axis chain, travels and limits used by kinematics, simulation and the post.
//! Values come from the machine builder's published specifications, never from another CAM
//! product's machine files.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// A machine tool. For the shop's Haas UMCs: X, Y, Z linear on the head side and B (tilt) then C
/// (rotary) on the table side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "MachineWire")]
pub struct Machine {
    pub id: String,
    pub name: String,
    /// The post this machine uses, for example `haas-ngc`.
    pub post: String,
    /// Axes from the spindle back to the machine frame, then from the frame out to the table.
    pub head_axes: Vec<Axis>,
    pub table_axes: Vec<Axis>,
    pub max_spindle_rpm: f64,
    pub max_feed: f64,
    pub rapid_feed: f64,
    pub tool_change_position: Option<Vec3>,
    /// Whether the control does tool centre point control (Haas G234) and dynamic work offsets
    /// (Haas G254).
    pub tcpc: bool,
    pub dynamic_work_offset: bool,
    /// The machine's bodies (head, spindle nose, table, trunnion, platter, enclosure...) for machine
    /// simulation. A file written when this was a list of strings still reads: each string becomes
    /// a [`MachineBody`] whose id and name are the string and whose shape is that file, unhashed,
    /// `on` the axis whose old `Axis.model` named it, else [`BodyMount::Unassigned`].
    pub models: Vec<MachineBody>,
    /// How the control runs a rapid (G00). `PerAxis` (the default, the conservative reading): each
    /// axis at its own rapid rate, so any axis may lead and a rapid is checked over every path it
    /// could take. `Linear`: a straight line in joint space (only when the control is set so).
    #[serde(default)]
    pub rapid: RapidMode,
    /// The gauge line: the point on the spindle axis that a tool's length is measured from, in
    /// machine coordinates with every joint at zero; it moves with the head axes. On a Haas,
    /// machine Z is the gauge line, so this is `[0, 0, 0]` (the default).
    #[serde(default)]
    pub spindle_gauge: Vec3,
    /// True once the rotary pivots are the machine's own measured values (on a Haas UMC, the MRZP
    /// in Settings 255-257), set by whoever enters them. While false, every pivot is nominal and
    /// simulation and travel checks must say so.
    #[serde(default)]
    pub pivot_measured: bool,
    /// The post options a new program for this machine starts from; the programmer may change
    /// them per program. Missing from a file: the post's own defaults.
    #[serde(default)]
    pub post_defaults: crate::PostOptions,
    /// Where the table sits under the spindle, as `G53` machine coordinates in mm (X and Y are
    /// posted; Z is ignored, since a program parks with Z home). Measured on the machine by
    /// whoever sets it up. `None` (the default): not known, and parking at the centre is refused.
    #[serde(default)]
    pub home_centre: Option<Vec3>,
    /// The machine's ProShop resource (work cell) names, for example `["VM-05"]` or `["5X-01"]`,
    /// so a Work Order's planned resource can be checked against the setup's machine before
    /// posting. Matched ignoring case and only up to the first `_`. Empty when not set.
    #[serde(default)]
    pub proshop_resources: Vec<String>,
    /// The file name (without `.json`) of this machine's tool library in the shop's shared tool
    /// library folder, for example `_VF2ss` or `500`. `None`: no library is checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_library: Option<String>,
    /// Whether the machine has a tool setter on its table that a program can send a tool to, for
    /// measuring its length or checking it for a break. `Some(false)`: a tool break check is left
    /// out of the program by name. `None` (a machine saved before this was asked): not known, so
    /// the check posts with a warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_setter: Option<bool>,
    /// How long the machine takes for what a program does besides moving at its feeds, for the
    /// time estimate. Each number is published by the builder or timed on the machine; a number
    /// nobody has is left out, and the estimate names what it could not count.
    #[serde(default, skip_serializing_if = "MachineTiming::is_empty")]
    pub timing: MachineTiming,
    /// The top of the table (the platter on a trunnion machine), for standing a fixture on it.
    /// `None` (the default): not known, and whoever places a fixture types machine coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<TableTop>,
}

/// The machine's own times (see [`Machine::timing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineTiming {
    /// One tool change, tool to tool, seconds. Not chip to chip: the program's own moves up to
    /// the change and back down are timed as moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_change_s: Option<f64>,
    /// The rotary axes' top speed, radians per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotary_rate: Option<f64>,
    /// The least time the control takes over one block, seconds: a shorter move is slowed to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_s: Option<f64>,
}

impl MachineTiming {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == MachineTiming::default()
    }
}

/// The largest table size or distance from home a [`TableTop`] may have, mm.
pub const TABLE_TOP_MAX: f64 = 10_000.0;

/// The top of a machine's table: where its middle is and how big it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableTop {
    /// The middle of the table's top, mm, in machine coordinates with every joint at zero and Z at
    /// the spindle gauge line: the frame of [`crate::OffsetPlace::at`].
    pub middle: Vec3,
    /// Its size along X and Y, mm. The diameter twice when `round`.
    pub size: [f64; 2],
    #[serde(default)]
    pub round: bool,
    /// True only when `middle` was read off this machine. While false it is worked out from
    /// published figures: close enough to draw a fixture and warn, not to set a work offset from.
    #[serde(default)]
    pub measured: bool,
    /// Where the numbers came from: the builder's page or drawing, or the shop's measurement.
    #[serde(default)]
    pub source: String,
}

impl TableTop {
    /// Why this table cannot be used, if it cannot. Nothing checks a table when a design is
    /// opened, so whoever uses one asks this first and takes a bad one as not known.
    #[must_use]
    pub fn problem(&self) -> Option<&'static str> {
        if !self.middle.iter().all(|v| v.is_finite() && v.abs() <= TABLE_TOP_MAX) {
            return Some("the middle of the table must be within 393 in (10 000 mm) of home");
        }
        if !self.size.iter().all(|v| v.is_finite() && *v > 0.0 && *v <= TABLE_TOP_MAX) {
            return Some("the table's size must be more than 0 and at most 393 in (10 000 mm)");
        }
        None
    }
}

/// What a file holds; read into [`Machine`] by assigning old string bodies to the axes that named
/// them. Keep its fields in step with `Machine`'s (a field missing here does not compile).
#[derive(Deserialize)]
struct MachineWire {
    id: String,
    name: String,
    post: String,
    head_axes: Vec<Axis>,
    table_axes: Vec<Axis>,
    max_spindle_rpm: f64,
    max_feed: f64,
    rapid_feed: f64,
    tool_change_position: Option<Vec3>,
    tcpc: bool,
    dynamic_work_offset: bool,
    #[serde(deserialize_with = "bodies_or_strings")]
    models: Vec<MachineBody>,
    #[serde(default)]
    rapid: RapidMode,
    #[serde(default)]
    spindle_gauge: Vec3,
    #[serde(default)]
    pivot_measured: bool,
    #[serde(default)]
    proshop_resources: Vec<String>,
    #[serde(default)]
    tool_library: Option<String>,
    #[serde(default)]
    tool_setter: Option<bool>,
    #[serde(default)]
    timing: MachineTiming,
    #[serde(default)]
    table: Option<TableTop>,
    #[serde(default)]
    post_defaults: crate::PostOptions,
    #[serde(default)]
    home_centre: Option<Vec3>,
}

impl From<MachineWire> for Machine {
    fn from(w: MachineWire) -> Self {
        let mut m = Machine {
            id: w.id,
            name: w.name,
            post: w.post,
            head_axes: w.head_axes,
            table_axes: w.table_axes,
            max_spindle_rpm: w.max_spindle_rpm,
            max_feed: w.max_feed,
            rapid_feed: w.rapid_feed,
            tool_change_position: w.tool_change_position,
            tcpc: w.tcpc,
            dynamic_work_offset: w.dynamic_work_offset,
            models: w.models,
            rapid: w.rapid,
            spindle_gauge: w.spindle_gauge,
            pivot_measured: w.pivot_measured,
            proshop_resources: w.proshop_resources,
            tool_library: w.tool_library,
            tool_setter: w.tool_setter,
            timing: w.timing,
            table: w.table,
            post_defaults: w.post_defaults,
            home_centre: w.home_centre,
        };
        let axes: Vec<(char, Option<String>)> = m.head_axes.iter().chain(&m.table_axes).map(|a| (a.address, a.model.clone())).collect();
        for b in &mut m.models {
            if b.on == BodyMount::Unassigned
                && let Some((address, _)) = axes.iter().find(|(_, model)| model.as_deref().map(str::trim) == Some(b.id.trim()))
            {
                b.on = BodyMount::Axis { address: *address };
            }
        }
        m
    }
}

impl Machine {
    /// How far linear axis `address` (`'X'`, `'Y'` or `'Z'`) travels, end to end, mm; `None` for an
    /// axis it lacks or whose ends nobody has given.
    #[must_use]
    pub fn travel(&self, address: char) -> Option<f64> {
        let axis = self.head_axes.iter().chain(&self.table_axes).find(|a| a.address == address && a.kind == AxisKind::Linear)?;
        Some(axis.limits.max? - axis.limits.min?).filter(|t| t.is_finite() && *t > 0.0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    /// The address posted: X, Y, Z, A, B or C.
    pub address: char,
    pub kind: AxisKind,
    /// Direction (linear) or rotation axis (rotary), unit, in machine coordinates.
    pub direction: Vec3,
    /// A point on a rotary axis, in machine coordinates; ignored for linear axes.
    pub pivot: Vec3,
    pub limits: RotaryLimits,
    /// The id of the [`MachineBody`] this axis moves, if any (a body's `on` must name this axis
    /// too).
    #[serde(default)]
    pub model: Option<String>,
    /// How near a limit counts as near: travel within this of `limits` is shown as a warning (mm
    /// for linear axes, radians for rotary). `None`: no warning band.
    #[serde(default)]
    pub near_limit: Option<f64>,
}

/// How the control runs G00 rapids.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RapidMode {
    #[default]
    PerAxis,
    Linear,
}

/// One body of the machine, for machine simulation. Its frame is machine coordinates with every
/// joint at zero; the axis it is `on` carries it from there. mm throughout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MachineBody {
    pub id: String,
    pub name: String,
    /// Where its size came from: the builder's drawing or page, or the shop's measurement. Empty
    /// only for a body read from an old string list.
    #[serde(default)]
    pub source: String,
    /// Required: a body is never taken as fixed by default, since a moving part checked as fixed
    /// would miss its collisions.
    pub on: BodyMount,
    #[serde(default)]
    pub role: BodyRole,
    pub shape: BodyShape,
    /// Simple shapes that together hold the whole body, for a fast first pass. Empty: none (the
    /// checker builds one from the shape).
    #[serde(default)]
    pub envelope: Vec<Primitive>,
}

/// What a body is fixed to. There is no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BodyMount {
    /// The machine frame: it never moves.
    Frame,
    /// Not known: a body read from an old string list that no axis named. `check_bodies` accepts
    /// it; machine simulation refuses it by name ("not assigned") rather than guess.
    Unassigned,
    /// Moves with the axis of this address (X, Y, Z, A, B or C), and with every axis that axis rides on.
    Axis { address: char },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyRole {
    Head,
    SpindleNose,
    Table,
    Trunnion,
    Platter,
    ToolSetter,
    Enclosure,
    #[default]
    Other,
}

/// A body's exact shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BodyShape {
    /// A model file (a STEP of the machine, from the shop or the builder), relative to the machine
    /// library folder. `sha256` (64 lower-case hex) pins the file when known; `component` names the
    /// part of an assembly this body is.
    File {
        path: String,
        #[serde(default)]
        sha256: Option<String>,
        #[serde(default)]
        component: Option<String>,
    },
    /// Simple exact shapes, sized from published drawings when there is no model.
    Primitives { shapes: Vec<Primitive> },
}

/// A simple exact shape in a body's frame. `axis` is a unit direction from `base`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Primitive {
    Box {
        min: Vec3,
        max: Vec3,
    },
    Cylinder {
        base: Vec3,
        axis: Vec3,
        radius: f64,
        height: f64,
    },
    /// A cone frustum: radius `r0` at `base`, `r1` at `base + axis * height`.
    Frustum {
        base: Vec3,
        axis: Vec3,
        r0: f64,
        r1: f64,
        height: f64,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum BodyOrString {
    Body(MachineBody),
    Path(String),
}

fn bodies_or_strings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<MachineBody>, D::Error> {
    let items = Vec::<BodyOrString>::deserialize(d)?;
    Ok(items
        .into_iter()
        .map(|item| match item {
            BodyOrString::Body(b) => b,
            BodyOrString::Path(path) => MachineBody {
                id: path.clone(),
                name: path.clone(),
                source: String::new(),
                on: BodyMount::Unassigned,
                role: BodyRole::Other,
                shape: BodyShape::File { path, sha256: None, component: None },
                envelope: Vec::new(),
            },
        })
        .collect())
}

/// Checks a machine's bodies and their links to its axes: unique non-empty ids, every number
/// finite, sizes above zero, unit directions, file paths relative and inside the library, hashes
/// 64 lower-case hex, every `Axis.model` naming a body that is `on` that axis, every `on` naming
/// one of the machine's axes, and `near_limit` finite and not negative.
///
/// # Errors
/// The first problem, naming the body or axis.
pub fn check_bodies(m: &Machine) -> Result<(), String> {
    let axes: Vec<&Axis> = m.head_axes.iter().chain(&m.table_axes).collect();
    let finite3 = |v: &Vec3| v.iter().all(|x| x.is_finite());
    let unit = |v: &Vec3| finite3(v) && ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.0).abs() <= 1e-6;
    if !finite3(&m.spindle_gauge) {
        return Err("`spindle_gauge` must be finite".into());
    }
    if let Some(why) = m.table.as_ref().and_then(TableTop::problem) {
        return Err(why.into());
    }
    for a in &axes {
        if let Some(n) = a.near_limit
            && !(n.is_finite() && n >= 0.0)
        {
            return Err(format!("axis {}: `near_limit` must be finite and not negative", a.address));
        }
    }
    let mut ids: Vec<&str> = Vec::new();
    for b in &m.models {
        let id = b.id.trim();
        if id.is_empty() || id.chars().count() > 200 {
            return Err("a machine body needs an `id` of 1 to 200 characters".into());
        }
        if ids.contains(&id) {
            return Err(format!("machine body `{id}` appears twice"));
        }
        ids.push(id);
        if let BodyMount::Axis { address } = b.on
            && !axes.iter().any(|a| a.address == address)
        {
            return Err(format!("machine body `{id}` is on axis {address}, which the machine does not have"));
        }
        match &b.shape {
            BodyShape::File { path, sha256, component: _ } => {
                let ok = !path.is_empty()
                    && path.len() <= 1000
                    && !path.starts_with('/')
                    && !path.contains('\\')
                    && !path.contains(':')
                    && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..");
                if !ok {
                    return Err(format!("machine body `{id}`: the file path must be relative, inside the machine library"));
                }
                if let Some(h) = sha256
                    && !(h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
                {
                    return Err(format!("machine body `{id}`: `sha256` must be 64 lower-case hex digits"));
                }
            }
            BodyShape::Primitives { shapes } => {
                if shapes.is_empty() {
                    return Err(format!("machine body `{id}` has no shapes"));
                }
            }
        }
        let shapes = match &b.shape {
            BodyShape::Primitives { shapes } => shapes.iter().chain(&b.envelope).collect::<Vec<_>>(),
            BodyShape::File { .. } => b.envelope.iter().collect(),
        };
        for p in shapes {
            let ok = match p {
                Primitive::Box { min, max } => finite3(min) && finite3(max) && (0..3).all(|i| max[i] > min[i]),
                Primitive::Cylinder { base, axis, radius, height } => {
                    finite3(base) && unit(axis) && radius.is_finite() && *radius > 0.0 && height.is_finite() && *height > 0.0
                }
                Primitive::Frustum { base, axis, r0, r1, height } => {
                    finite3(base)
                        && unit(axis)
                        && r0.is_finite()
                        && r1.is_finite()
                        && *r0 >= 0.0
                        && *r1 >= 0.0
                        && (*r0 > 0.0 || *r1 > 0.0)
                        && height.is_finite()
                        && *height > 0.0
                }
            };
            if !ok {
                return Err(format!(
                    "machine body `{id}`: a shape has a size of zero or less, a direction that is not unit length, or a number that is not finite"
                ));
            }
        }
    }
    for a in &axes {
        if let Some(model) = &a.model {
            match m.models.iter().find(|b| b.id.trim() == model.trim()) {
                None => return Err(format!("axis {} moves body `{model}`, which the machine does not have", a.address)),
                Some(b) if b.on != (BodyMount::Axis { address: a.address }) => {
                    return Err(format!("axis {} moves body `{model}`, but that body is not on axis {}", a.address, a.address));
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisKind {
    Linear,
    Rotary,
}

/// Travel limits: mm for linear axes, radians for rotary. `None` on both ends means continuous.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotaryLimits {
    pub min: Option<f64>,
    pub max: Option<f64>,
}
