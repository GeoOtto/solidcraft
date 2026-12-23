//! What makes a tool usable: every number finite, lengths not negative, the shape possible
//! (a corner radius no larger than the radius), and the lists bounded. Errors leave a tool out of
//! a read library and stop a library being written; warnings are shown and the tool is kept.

use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI};

use serde_json::Value;
use solidcraft_cam_model::{Tool, ToolKind, ToolLibrary};

/// The longest text field (description, vendor, ids, names), in bytes.
pub const MAX_TEXT: usize = 4096;
/// The most presets one tool may carry.
pub const MAX_PRESETS: usize = 1000;
/// The most segments one holder may have.
pub const MAX_HOLDER_SEGMENTS: usize = 256;
/// The most `extra` fields one tool may keep.
pub const MAX_EXTRA: usize = 256;

/// Lengths closer than this are the same, mm.
const LENGTH_TOLERANCE: f64 = 1e-6;

/// How bad a problem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The tool cannot be used: it is left out of a read library, and a library holding it is
    /// not written.
    Error,
    /// The tool is kept, but something about it looks wrong.
    Warning,
}

/// Which tool a problem is about, as a person finds it: its id, number and place in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRef {
    pub id: Option<String>,
    pub number: Option<u32>,
    /// Its position in the library's tool list, from 0.
    pub index: usize,
}

impl ToolRef {
    pub fn of(index: usize, tool: &Tool) -> Self {
        ToolRef { id: Some(tool.id.clone()), number: Some(tool.number), index }
    }

    /// What can be read of a tool's id and number from JSON that may not be a tool at all.
    pub fn from_json(index: usize, v: &Value) -> Self {
        let id = v.get("id").and_then(Value::as_str).map(|s| s.chars().take(80).collect());
        let number = v.get("number").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
        ToolRef { id, number, index }
    }
}

impl std::fmt::Display for ToolRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.number, &self.id) {
            (Some(n), Some(id)) => write!(f, "T{n} ({id})"),
            (Some(n), None) => write!(f, "T{n}"),
            (None, Some(id)) => write!(f, "tool {id}"),
            (None, None) => write!(f, "tool {} in the list", self.index + 1),
        }
    }
}

/// One thing found wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub severity: Severity,
    /// The tool, or `None` for the library as a whole.
    pub tool: Option<ToolRef>,
    /// The field, as named in the file (`presets[2].spindle_rpm`), or empty for the whole tool.
    pub field: String,
    pub message: String,
}

impl Problem {
    pub fn error(tool: Option<ToolRef>, field: &str, message: impl Into<String>) -> Self {
        Problem { severity: Severity::Error, tool, field: field.into(), message: message.into() }
    }

    pub fn warning(tool: Option<ToolRef>, field: &str, message: impl Into<String>) -> Self {
        Problem { severity: Severity::Warning, tool, field: field.into(), message: message.into() }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(tool) = &self.tool {
            write!(f, "{tool}: ")?;
        }
        if !self.field.is_empty() {
            write!(f, "{} ", self.field)?;
        }
        f.write_str(&self.message)
    }
}

/// Every problem in a library: each tool's ([`check_tool`]), then the library's own (an id used
/// twice, which a re-import could not match, is an error on every use after the first; a number
/// used twice is a warning).
pub fn check(library: &ToolLibrary) -> Vec<Problem> {
    let mut out = Vec::new();
    if library.name.len() > MAX_TEXT {
        out.push(Problem::error(None, "name", format!("is longer than {MAX_TEXT} bytes")));
    }
    if library.source.as_ref().is_some_and(|s| s.len() > MAX_TEXT) {
        out.push(Problem::error(None, "source", format!("is longer than {MAX_TEXT} bytes")));
    }
    for (index, tool) in library.tools.iter().enumerate() {
        out.extend(check_tool(index, tool));
    }
    out.extend(check_together(&library.tools));
    out
}

/// A library with every tool that has an error taken out, and every problem found. A library
/// level error (a name too long) is reported and the library still kept, cut to size.
pub(crate) fn keep_valid(mut library: ToolLibrary) -> (ToolLibrary, Vec<Problem>) {
    let problems = check(&library);
    let bad: HashSet<usize> = problems.iter().filter(|p| p.severity == Severity::Error).filter_map(|p| p.tool.as_ref()).map(|t| t.index).collect();
    if !bad.is_empty() {
        let mut index = 0;
        library.tools.retain(|_| {
            let keep = !bad.contains(&index);
            index += 1;
            keep
        });
    }
    truncate(&mut library.name);
    if let Some(source) = library.source.as_mut() {
        truncate(source);
    }
    (library, problems)
}

fn truncate(s: &mut String) {
    if s.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
}

/// Ids used twice (errors, after the first) and numbers used twice (warnings).
fn check_together(tools: &[Tool]) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut ids: HashMap<&str, ToolRef> = HashMap::new();
    let mut numbers: HashMap<u32, ToolRef> = HashMap::new();
    for (index, tool) in tools.iter().enumerate() {
        let me = ToolRef::of(index, tool);
        match ids.get(tool.id.as_str()) {
            Some(first) => out.push(Problem::error(
                Some(me.clone()),
                "id",
                format!("is also the id of {}; ids must be unique so a re-import can match them", first),
            )),
            None => {
                ids.insert(&tool.id, me.clone());
            }
        }
        match numbers.get(&tool.number) {
            Some(first) => out.push(Problem::warning(Some(me), "number", format!("is also the number of {}", first))),
            None => {
                numbers.insert(tool.number, me);
            }
        }
    }
    out
}

/// Every problem with one tool. `index` is its place in its library, for the report.
pub fn check_tool(index: usize, tool: &Tool) -> Vec<Problem> {
    let me = ToolRef::of(index, tool);
    let mut c = Checker { tool: me, out: Vec::new() };
    c.text("id", &tool.id);
    if tool.id.trim().is_empty() {
        c.error("id", "is empty");
    }
    c.text("description", &tool.description);
    c.opt_text("vendor", tool.vendor.as_deref());
    c.opt_text("product_id", tool.product_id.as_deref());
    c.opt_text("material", tool.material.as_deref());
    if tool.number == 0 {
        c.warning("number", "is 0, which most controls read as no tool");
    }

    // The shape.
    let diameter_ok = c.positive("diameter", tool.diameter);
    let corner_ok = c.length("corner_radius", tool.corner_radius);
    c.length("flute_length", tool.flute_length);
    c.length("shoulder_length", tool.shoulder_length);
    c.length("body_length", tool.body_length);
    c.length("overall_length", tool.overall_length);
    c.length("shaft_diameter", tool.shaft_diameter);
    if let Some(neck) = tool.neck_diameter
        && c.positive("neck_diameter", neck)
        && diameter_ok
        && neck > tool.diameter + LENGTH_TOLERANCE
    {
        c.warning("neck_diameter", "is larger than the cutting diameter");
    }
    if let Some(tip) = tool.tip_diameter
        && c.length("tip_diameter", tip)
        && diameter_ok
        && tip >= tool.diameter
    {
        c.error("tip_diameter", format!("{tip} mm is not less than the diameter, {} mm", tool.diameter));
    }
    match tool.taper_angle {
        Some(angle) if !(angle.is_finite() && (0.0..FRAC_PI_2).contains(&angle)) => {
            c.error("taper_angle", format!("{} is not from 0 up to 90 degrees", degrees(angle)))
        }
        // A pointed tool's angle is its point (tip_angle, the included angle), never a side
        // taper: a chamfer mill's 90 degrees put here reads as a tapered tool, which every
        // strategy refuses.
        Some(angle) if angle != 0.0 && needs_tip_angle(tool.kind) => {
            c.error("taper_angle", format!("{} on a pointed tool; its point angle goes in tip_angle (the included angle)", degrees(angle)))
        }
        None if tool.kind == ToolKind::TaperedMill => c.warning("taper_angle", "is missing on a tapered mill"),
        _ => {}
    }
    if diameter_ok && corner_ok && tool.corner_radius > tool.diameter / 2.0 + LENGTH_TOLERANCE {
        c.error("corner_radius", format!("{} mm is more than half the diameter, {} mm", tool.corner_radius, tool.diameter));
    }
    if let Some(angle) = tool.tip_angle {
        if !(angle.is_finite() && angle > 0.0 && angle <= PI) {
            c.error("tip_angle", format!("{} is not between 0 and 180 degrees", degrees(angle)));
        }
    } else if needs_tip_angle(tool.kind) {
        c.warning("tip_angle", "is missing; this kind of tool has a point");
    }
    match tool.thread_pitch {
        Some(pitch) => {
            c.positive("thread_pitch", pitch);
        }
        None if matches!(tool.kind, ToolKind::Tap | ToolKind::ThreadMill) => c.warning("thread_pitch", "is missing on a threading tool"),
        None => {}
    }
    if diameter_ok && corner_ok {
        match tool.kind {
            ToolKind::BallEndMill if (tool.corner_radius - tool.diameter / 2.0).abs() > LENGTH_TOLERANCE => {
                c.warning("corner_radius", "of a ball end mill is not half its diameter")
            }
            ToolKind::FlatEndMill if tool.corner_radius > LENGTH_TOLERANCE => c.warning("corner_radius", "of a flat end mill is not 0"),
            ToolKind::BullNoseEndMill if tool.corner_radius <= LENGTH_TOLERANCE => c.warning("corner_radius", "of a bull nose end mill is 0"),
            _ => {}
        }
    }
    let longer = |a: f64, b: f64| a.is_finite() && b.is_finite() && b > 0.0 && a > b + LENGTH_TOLERANCE;
    if longer(tool.flute_length, tool.body_length) {
        c.warning("flute_length", "is longer than the body length");
    }
    if longer(tool.body_length, tool.overall_length) {
        c.warning("body_length", "is longer than the overall length");
    }
    if tool.flutes == 0 && !matches!(tool.kind, ToolKind::Probe | ToolKind::Other) {
        c.warning("flutes", "is 0");
    }

    // The shaft above the neck.
    if tool.shaft.len() > MAX_HOLDER_SEGMENTS {
        c.error("shaft", format!("has {} segments, the limit is {MAX_HOLDER_SEGMENTS}", tool.shaft.len()));
    } else {
        for (i, s) in tool.shaft.iter().enumerate() {
            c.length(&format!("shaft[{i}].height"), s.height);
            c.length(&format!("shaft[{i}].lower_diameter"), s.lower_diameter);
            c.length(&format!("shaft[{i}].upper_diameter"), s.upper_diameter);
        }
        // The sections sit above the shoulder; reaching past the stick-out puts them in the holder.
        let top = tool.shoulder_length + tool.shaft.iter().map(|s| s.height).sum::<f64>();
        if !tool.shaft.is_empty() && longer(top, tool.body_length) {
            c.warning("shaft", format!("runs to {top:.3} mm, past the stick-out ({:.3} mm), into the holder", tool.body_length));
        }
    }

    // The holder.
    if let Some(holder) = &tool.holder {
        c.text("holder.description", &holder.description);
        c.opt_text("holder.product_id", holder.product_id.as_deref());
        if holder.segments.len() > MAX_HOLDER_SEGMENTS {
            c.error("holder.segments", format!("has {} segments, the limit is {MAX_HOLDER_SEGMENTS}", holder.segments.len()));
        } else {
            for (i, s) in holder.segments.iter().enumerate() {
                c.length(&format!("holder.segments[{i}].height"), s.height);
                c.length(&format!("holder.segments[{i}].lower_diameter"), s.lower_diameter);
                c.length(&format!("holder.segments[{i}].upper_diameter"), s.upper_diameter);
            }
        }
    }

    // The presets.
    if tool.presets.len() > MAX_PRESETS {
        c.error("presets", format!("has {} presets, the limit is {MAX_PRESETS}", tool.presets.len()));
    } else {
        for (i, p) in tool.presets.iter().enumerate() {
            let at = |field: &str| format!("presets[{i}].{field}");
            c.text(&at("name"), &p.name);
            c.opt_text(&at("material"), p.material.as_deref());
            c.length(&at("spindle_rpm"), p.spindle_rpm);
            c.length(&at("cutting_feed"), p.cutting_feed);
            c.length(&at("entry_feed"), p.entry_feed);
            c.length(&at("exit_feed"), p.exit_feed);
            c.length(&at("ramp_feed"), p.ramp_feed);
            c.length(&at("plunge_feed"), p.plunge_feed);
            for (field, value) in
                [("ramp_spindle_rpm", p.ramp_spindle_rpm), ("feed_per_tooth", p.feed_per_tooth), ("stepdown", p.stepdown), ("stepover", p.stepover)]
            {
                if let Some(v) = value {
                    c.length(&at(field), v);
                }
            }
            if p.spindle_rpm == 0.0 && tool.kind != ToolKind::Probe {
                c.warning(&at("spindle_rpm"), "is 0");
            }
        }
    }

    // What the exporter kept for a round trip.
    if tool.extra.len() > MAX_EXTRA {
        c.error("extra", format!("has {} fields, the limit is {MAX_EXTRA}", tool.extra.len()));
    } else {
        for (key, value) in &tool.extra {
            if key.len() > MAX_TEXT || value.len() > MAX_TEXT {
                c.error("extra", format!("field `{}` is longer than {MAX_TEXT} bytes", key.chars().take(40).collect::<String>()));
            }
        }
    }
    c.out
}

/// An angle stored in radians, as a person reads it in a problem message.
fn degrees(angle: f64) -> String {
    let d = angle.to_degrees();
    if d.is_finite() { format!("{} degrees", (d * 1000.0).round() / 1000.0) } else { format!("{angle} rad") }
}

/// A chamfer mill's point as another program states it: Fusion gives the angle of one side from
/// the tool's axis, where [`Tool::tip_angle`] is the angle across the point. A chamfer mill with
/// only the side angle gets its point from it (45 degrees a side is a 90 degree point), and the
/// side angle is cleared, which every strategy would refuse on a pointed tool. When both are given
/// and disagree, the point is kept as given and a warning names both numbers.
pub fn point_from_side_angle(index: usize, tool: &mut Tool) -> Option<Problem> {
    if tool.kind != ToolKind::ChamferMill {
        return None;
    }
    // Anything that isn't a side angle stays for `check_tool` to refuse.
    let side = tool.taper_angle.filter(|a| a.is_finite() && *a > 0.0 && *a < FRAC_PI_2)?;
    tool.taper_angle = None;
    let point = *tool.tip_angle.get_or_insert(2.0 * side);
    if (point - 2.0 * side).abs() <= crate::lookup::ANGLE_TOLERANCE {
        return None;
    }
    let message = format!(
        "is {} across the point, but its side angle of {} makes {}; {} is used, check the tool",
        degrees(point),
        degrees(side),
        degrees(2.0 * side),
        degrees(point)
    );
    Some(Problem::warning(Some(ToolRef::of(index, tool)), "tip_angle", message))
}

/// Tools with a point, whose tip angle matters to a toolpath.
fn needs_tip_angle(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::ChamferMill | ToolKind::CounterSink)
}

struct Checker {
    tool: ToolRef,
    out: Vec<Problem>,
}

impl Checker {
    fn error(&mut self, field: &str, message: impl Into<String>) {
        self.out.push(Problem::error(Some(self.tool.clone()), field, message));
    }

    fn warning(&mut self, field: &str, message: impl Into<String>) {
        self.out.push(Problem::warning(Some(self.tool.clone()), field, message));
    }

    fn text(&mut self, field: &str, value: &str) {
        if value.len() > MAX_TEXT {
            self.error(field, format!("is longer than {MAX_TEXT} bytes"));
        }
    }

    fn opt_text(&mut self, field: &str, value: Option<&str>) {
        if let Some(v) = value {
            self.text(field, v);
        }
    }

    /// A finite value of at least 0; says whether it is one.
    fn length(&mut self, field: &str, value: f64) -> bool {
        if !value.is_finite() {
            self.error(field, "is not a number");
            false
        } else if value < 0.0 {
            self.error(field, format!("is negative ({value})"));
            false
        } else {
            true
        }
    }

    /// A finite value above 0; says whether it is one.
    fn positive(&mut self, field: &str, value: f64) -> bool {
        if !self.length(field, value) {
            return false;
        }
        if value == 0.0 {
            self.error(field, "is 0");
            return false;
        }
        true
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
