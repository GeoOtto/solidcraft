//! The Tools window: the design's tools as a list (a picture of each tool's type, its number,
//! diameter and description), and the tool form: a tool typed in by hand, or one edited, sent as
//! `cam.tools.add` (which adds a new id and replaces a tool with the same id). It is its own
//! window, apart from the setups and operations, opened by [`open`] (the Manufacture tab's Manage
//! group). Every change is a command, so it is undone and saved like any other. Lengths are typed
//! in the design's unit, the tip angle in degrees, feeds in the design's unit per minute; the
//! tool is stored in millimetres and radians like every `cam-model` tool.
//!
//! An edited tool keeps every field the form does not show (holder, extra presets, vendor,
//! what an import carried), because the form starts from the tool's own JSON and changes only
//! its own fields.

use serde_json::{Map, Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::model::{Coolant, ToolKind};

use crate::length_input;
use crate::manufacture_feeds::{FeedTexts, Seen};
use crate::manufacture_tool_figure::ToolDim;
use crate::ui_kit;

/// Tool kinds in the Type list's order.
const KINDS: &[ToolKind] = &[
    // One "End mill": its corner radius decides flat (0) or bull nose on save.
    ToolKind::FlatEndMill,
    ToolKind::BallEndMill,
    ToolKind::ChamferMill,
    ToolKind::FaceMill,
    ToolKind::SlotMill,
    ToolKind::LollipopMill,
    ToolKind::TaperedMill,
    ToolKind::DovetailMill,
    ToolKind::ThreadMill,
    ToolKind::Drill,
    ToolKind::SpotDrill,
    ToolKind::CenterDrill,
    ToolKind::CounterSink,
    ToolKind::CounterBore,
    ToolKind::Reamer,
    ToolKind::BoringBar,
    ToolKind::Tap,
    ToolKind::Probe,
    ToolKind::Other,
];

/// Coolants in the Coolant list's order.
const COOLANTS: &[Coolant] = &[Coolant::Off, Coolant::Flood, Coolant::Mist, Coolant::ThroughTool, Coolant::Air];

pub fn kind_label(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::FlatEndMill => tr!("ui.cam_tool_kind_flat_end_mill"),
        ToolKind::BallEndMill => tr!("ui.cam_tool_kind_ball_end_mill"),
        ToolKind::BullNoseEndMill => tr!("ui.cam_tool_kind_flat_end_mill"),
        ToolKind::ChamferMill => tr!("ui.cam_tool_kind_chamfer_mill"),
        ToolKind::FaceMill => tr!("ui.cam_tool_kind_face_mill"),
        ToolKind::SlotMill => tr!("ui.cam_tool_kind_slot_mill"),
        ToolKind::LollipopMill => tr!("ui.cam_tool_kind_lollipop_mill"),
        ToolKind::TaperedMill => tr!("ui.cam_tool_kind_tapered_mill"),
        ToolKind::DovetailMill => tr!("ui.cam_tool_kind_dovetail_mill"),
        ToolKind::ThreadMill => tr!("ui.cam_tool_kind_thread_mill"),
        ToolKind::Drill => tr!("ui.cam_tool_kind_drill"),
        ToolKind::SpotDrill => tr!("ui.cam_tool_kind_spot_drill"),
        ToolKind::CenterDrill => tr!("ui.cam_tool_kind_center_drill"),
        ToolKind::CounterSink => tr!("ui.cam_tool_kind_counter_sink"),
        ToolKind::CounterBore => tr!("ui.cam_tool_kind_counter_bore"),
        ToolKind::Reamer => tr!("ui.cam_tool_kind_reamer"),
        ToolKind::BoringBar => tr!("ui.cam_tool_kind_boring_bar"),
        ToolKind::Tap => tr!("ui.cam_tool_kind_tap"),
        ToolKind::Probe => tr!("ui.cam_tool_kind_probe"),
        ToolKind::Other => tr!("ui.cam_tool_kind_other"),
    }
}

fn coolant_label(c: Coolant) -> &'static str {
    match c {
        Coolant::Off => tr!("ui.cam_op_coolant_off"),
        Coolant::Flood => tr!("ui.cam_op_coolant_flood"),
        Coolant::Mist => tr!("ui.cam_op_coolant_mist"),
        Coolant::ThroughTool => tr!("ui.cam_op_coolant_through"),
        Coolant::Air => tr!("ui.cam_op_coolant_air"),
        Coolant::AirThroughTool => tr!("ui.cam_op_coolant_air_through"),
    }
}

/// Kinds with a point, whose tip angle the form asks for.
/// The sizes the form asks for a kind, in the order its fields stand beside the picture.
fn figure_dims(kind: ToolKind) -> Vec<ToolDim> {
    let mut out = vec![ToolDim::Diameter];
    if !pointed(kind) && kind != ToolKind::BallEndMill {
        out.push(ToolDim::CornerRadius);
    }
    if pointed(kind) {
        out.push(ToolDim::TipAngle);
    }
    if flat_tipped(kind) {
        out.push(ToolDim::TipDiameter);
    }
    if threading(kind) {
        out.push(ToolDim::ThreadPitch);
    }
    out.extend([ToolDim::FluteLength, ToolDim::StickOut, ToolDim::ShankDiameter]);
    out
}

/// What a size means, shown under the picture while its field is pointed at or typed in.
fn dim_help(dim: Option<ToolDim>) -> &'static str {
    match dim {
        None => tr!("ui.cam_tool_help_point"),
        Some(ToolDim::Diameter) => tr!("ui.cam_tool_help_diameter"),
        Some(ToolDim::CornerRadius) => tr!("ui.cam_tool_help_corner_radius"),
        Some(ToolDim::TipAngle) => tr!("ui.cam_tool_help_tip_angle"),
        Some(ToolDim::TipDiameter) => tr!("ui.cam_tool_help_tip_diameter"),
        Some(ToolDim::ThreadPitch) => tr!("ui.cam_tool_help_thread_pitch"),
        Some(ToolDim::FluteLength) => tr!("ui.cam_tool_help_flute_length"),
        Some(ToolDim::StickOut) => tr!("ui.cam_tool_help_stick_out"),
        Some(ToolDim::ShankDiameter) => tr!("ui.cam_tool_help_shank_diameter"),
    }
}

/// The form's choice for a stored kind: a bull nose is an end mill with a corner radius.
fn form_kind(kind: ToolKind) -> ToolKind {
    match kind {
        ToolKind::BullNoseEndMill => ToolKind::FlatEndMill,
        k => k,
    }
}

/// The kind saved for the form's choice: an end mill with a corner radius is a bull nose, and
/// one whose radius is half its diameter a ball end mill.
fn saved_kind(kind: ToolKind, corner: f64, diameter: f64) -> ToolKind {
    match kind {
        ToolKind::FlatEndMill if (corner - diameter / 2.0).abs() <= 1e-6 => ToolKind::BallEndMill,
        ToolKind::FlatEndMill if corner > 0.0 => ToolKind::BullNoseEndMill,
        k => k,
    }
}

fn pointed(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::ChamferMill | ToolKind::CounterSink)
}

/// Kinds whose point can have a flat, whose tip diameter the form asks for.
fn flat_tipped(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::ChamferMill | ToolKind::CounterSink | ToolKind::SpotDrill)
}

/// Kinds that cut a thread, whose pitch the form asks for.
fn threading(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::Tap | ToolKind::ThreadMill)
}

/// The tool form's fields, as typed.
#[derive(Clone, Debug, Default)]
pub struct ToolForm {
    /// The tool being edited (its id), or `None` for a new tool.
    pub editing: Option<String>,
    /// The edited tool's JSON, so fields the form doesn't show are kept.
    pub base: Option<Value>,
    pub number: String,
    pub kind: usize,
    pub description: String,
    pub diameter: String,
    pub corner_radius: String,
    pub tip_angle: String,
    pub flutes: String,
    pub flute_length: String,
    /// How far the tool sticks out of the holder (the model's `body_length`).
    pub stick_out: String,
    pub shank_diameter: String,
    pub thread_pitch: String,
    /// The flat at the point (chamfer mills, countersinks, spot drills); blank is not known.
    pub tip_diameter: String,
    /// Whether the end cuts to the centre: 0 not known, 1 yes, 2 no.
    pub centre_cutting: usize,
    pub coolant: usize,
    pub manual_tool_change: bool,
    /// Spindle speed and cutting feed (saved), with surface speed and chip loads linked to them.
    pub feeds: FeedTexts,
    pub feeds_seen: Seen,
    pub plunge_feed: String,
}

/// A number without trailing zeros (`0.5`, `12`).
fn trim_number(v: f64) -> String {
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" || text.is_empty() { "0".into() } else { text.into() }
}

/// A feed in mm/min shown in the design's unit per minute, as a bare number.
fn per_min(doc: &Document, mm: f64) -> String {
    let unit = length_input::unit(doc);
    let shown = length_input::shown(doc, mm);
    shown.trim_end_matches(unit).trim().to_string()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}

impl ToolForm {
    /// A blank form for a new tool, numbered after the program's highest tool number.
    pub fn new(doc: &Document, program: &Value) -> ToolForm {
        let next = program["tools"].as_array().into_iter().flatten().filter_map(|t| t["number"].as_u64()).max().unwrap_or(0) + 1;
        let len = |mm: f64| length_input::shown(doc, mm);
        ToolForm {
            number: next.to_string(),
            corner_radius: len(0.0),
            tip_angle: "118 deg".into(),
            flutes: "3".into(),
            coolant: 1,
            ..ToolForm::default()
        }
    }

    /// The form on a program tool, from its JSON (`cam.program`'s `tools[i]`).
    pub fn edit(doc: &Document, tool: &Value) -> ToolForm {
        let len = |v: &Value| length_input::shown(doc, num(v));
        let kind = serde_json::from_value::<ToolKind>(tool["kind"].clone()).ok();
        let coolant = serde_json::from_value::<Coolant>(tool["coolant"].clone()).ok();
        let preset = &tool["presets"][0];
        let opt = |v: &Value, f: &dyn Fn(f64) -> String| v.as_f64().map(f).unwrap_or_default();
        ToolForm {
            editing: tool["id"].as_str().map(str::to_string),
            base: Some(tool.clone()),
            number: tool["number"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
            kind: kind.and_then(|k| KINDS.iter().position(|x| *x == form_kind(k))).unwrap_or(0),
            description: tool["description"].as_str().unwrap_or_default().to_string(),
            diameter: len(&tool["diameter"]),
            corner_radius: len(&tool["corner_radius"]),
            tip_angle: opt(&tool["tip_angle"], &|a| format!("{} deg", trim_number(a.to_degrees()))),
            flutes: tool["flutes"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
            flute_length: len(&tool["flute_length"]),
            stick_out: len(&tool["body_length"]),
            shank_diameter: len(&tool["shaft_diameter"]),
            thread_pitch: opt(&tool["thread_pitch"], &|p| length_input::shown(doc, p)),
            tip_diameter: opt(&tool["tip_diameter"], &|d| length_input::shown(doc, d)),
            centre_cutting: match tool["centre_cutting"].as_bool() {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            },
            coolant: coolant.and_then(|c| COOLANTS.iter().position(|x| *x == c)).unwrap_or(0),
            manual_tool_change: tool["manual_tool_change"] == true,
            feeds: FeedTexts {
                rpm: opt(&preset["spindle_rpm"], &trim_number),
                feed: opt(&preset["cutting_feed"], &|f| per_min(doc, f)),
                ..FeedTexts::default()
            },
            feeds_seen: Seen::default(),
            plunge_feed: opt(&preset["plunge_feed"], &|f| per_min(doc, f)),
        }
    }

    fn kind(&self) -> ToolKind {
        KINDS.get(self.kind).copied().unwrap_or(ToolKind::FlatEndMill)
    }

    /// The `cam.tools.add` parameters Save sends, or why it can't.
    pub fn command(&self, doc: &Document, program: &Value) -> Result<(&'static str, Value), String> {
        let bad = |label: &str, reason: &str| tr!("ui.cam_op_bad_value", field = label, reason = reason).to_string();
        let length = |text: &str, label: &str| -> Result<f64, String> {
            if text.trim().is_empty() {
                return Ok(0.0);
            }
            length_input::eval(doc, text, ValueKind::Length).map_err(|e| bad(label, &e.to_string()))
        };
        let optional = |text: &str, label: &str, kind: ValueKind| -> Result<Option<f64>, String> {
            if text.trim().is_empty() {
                return Ok(None);
            }
            length_input::eval(doc, text, kind).map(Some).map_err(|e| bad(label, &e.to_string()))
        };
        let whole = |text: &str, label: &str| -> Result<u32, String> { text.trim().parse::<u32>().map_err(|_| bad(label, text.trim())) };

        let number = whole(&self.number, tr!("ui.cam_tool_number"))?;
        let kind = self.kind();
        let diameter = length(&self.diameter, tr!("ui.cam_tool_diameter"))?;
        if !(diameter > 0.0) {
            return Err(tr!("ui.cam_tool_need_diameter").to_string());
        }
        let mut corner = length(&self.corner_radius, tr!("ui.cam_tool_corner_radius"))?;
        if kind == ToolKind::BallEndMill && corner == 0.0 {
            corner = diameter / 2.0;
        }
        let kind = saved_kind(kind, corner, diameter);
        let flutes = if self.flutes.trim().is_empty() { 0 } else { whole(&self.flutes, tr!("ui.cam_tool_flutes"))? };
        let flute_length = length(&self.flute_length, tr!("ui.cam_tool_flute_length"))?;
        let stick_out = length(&self.stick_out, tr!("ui.cam_tool_stick_out"))?;
        let shank = match length(&self.shank_diameter, tr!("ui.cam_tool_shank_diameter"))? {
            0.0 => diameter,
            v => v,
        };
        let tip = if pointed(kind) { optional(&self.tip_angle, tr!("ui.cam_tool_tip_angle"), ValueKind::Angle)? } else { None };
        let tip_flat = if flat_tipped(kind) { optional(&self.tip_diameter, tr!("ui.cam_tool_tip_diameter"), ValueKind::Length)? } else { None };
        if tip_flat.is_some_and(|d| !(d >= 0.0 && d < diameter)) {
            return Err(tr!("ui.cam_tool_tip_diameter_too_big").to_string());
        }
        let pitch = if threading(kind) { optional(&self.thread_pitch, tr!("ui.cam_tool_thread_pitch"), ValueKind::Length)? } else { None };
        let coolant = serde_json::to_value(COOLANTS.get(self.coolant).copied().unwrap_or(Coolant::Off)).map_err(|e| e.to_string())?;
        let kind_json = serde_json::to_value(kind).map_err(|e| e.to_string())?;
        // A box the form doesn't show for this kind keeps the stored value while the kind is the
        // one the tool had; a change of kind clears it.
        let same_kind = self.base.as_ref().is_some_and(|b| b["kind"] == kind_json);

        let mut t: Map<String, Value> = match &self.base {
            Some(Value::Object(o)) => o.clone(),
            _ => Map::new(),
        };
        let id = match &self.editing {
            Some(id) => id.clone(),
            None => new_id(program, number),
        };
        // An overall length shorter than the new stick-out can't be right: it becomes 0, not known.
        let keep_overall = t.get("overall_length").and_then(Value::as_f64).is_some_and(|o| o == 0.0 || o + 1e-9 >= stick_out);
        let mut set = |k: &str, v: Value| {
            t.insert(k.into(), v);
        };
        set("id", json!(id));
        set("number", json!(number));
        // A new tool's offsets follow its number; an edited one keeps its own unless they still
        // followed the old number.
        let old_number = self.base.as_ref().and_then(|b| b["number"].as_u64());
        for key in ["length_offset", "diameter_offset"] {
            let followed = self.base.as_ref().is_none_or(|b| b[key].as_u64() == old_number || b[key].is_null());
            if followed {
                set(key, json!(number));
            }
        }
        set("kind", kind_json);
        set("description", json!(self.description.trim()));
        set("diameter", json!(diameter));
        set("corner_radius", json!(corner));
        if pointed(kind) || !same_kind {
            set("tip_angle", tip.map_or(Value::Null, |a| json!(a)));
        }
        set("flute_length", json!(flute_length));
        set("body_length", json!(stick_out));
        // The form asks only for the stick-out: an edited tool keeps its overall length unless the
        // stick-out is now longer, and a new one's is 0, not known.
        if !keep_overall {
            set("overall_length", json!(0.0));
        }
        // A side taper the form doesn't show is kept while the kind stays; a change to a pointed
        // kind clears it, since a pointed tool's angle is its tip angle.
        if pointed(kind) && !same_kind {
            set("taper_angle", Value::Null);
        }
        set("shaft_diameter", json!(shank));
        set("flutes", json!(flutes));
        if flat_tipped(kind) || !same_kind {
            set("tip_diameter", tip_flat.map_or(Value::Null, |d| json!(d)));
        }
        set(
            "centre_cutting",
            match self.centre_cutting {
                1 => json!(true),
                2 => json!(false),
                _ => Value::Null,
            },
        );
        if threading(kind) || !same_kind {
            set("thread_pitch", pitch.map_or(Value::Null, |p| json!(p)));
        }
        set("coolant", coolant.clone());
        set("manual_tool_change", json!(self.manual_tool_change));
        if !t.contains_key("shoulder_length") {
            t.insert("shoulder_length".into(), json!(flute_length));
        }

        // The first preset holds the form's speed and feeds; the others are kept as they were.
        // On a preset that exists, a blank box keeps the stored value and the entry, exit and
        // ramp feeds are filled only where missing. A new preset needs a speed and a cutting feed.
        let rpm = optional(&self.feeds.rpm, tr!("ui.cam_op_spindle"), ValueKind::Unitless)?;
        let cutting = optional(&self.feeds.feed, tr!("ui.cam_op_cutting_feed"), ValueKind::Length)?;
        let plunge = optional(&self.plunge_feed, tr!("ui.cam_op_plunge_feed"), ValueKind::Length)?;
        let mut presets = t.get("presets").and_then(Value::as_array).cloned().unwrap_or_default();
        if rpm.is_some() || cutting.is_some() || plunge.is_some() {
            let needed = |label: &str| tr!("ui.cam_tool_need_value", field = label).to_string();
            match presets.first_mut() {
                Some(Value::Object(p)) => {
                    if let Some(v) = rpm {
                        p.insert("spindle_rpm".into(), json!(v));
                    }
                    if let Some(v) = cutting {
                        p.insert("cutting_feed".into(), json!(v));
                    }
                    if let Some(v) = plunge {
                        p.insert("plunge_feed".into(), json!(v));
                    }
                    let cut = p.get("cutting_feed").cloned().unwrap_or(json!(0.0));
                    let plunge_now = p.get("plunge_feed").cloned().unwrap_or_else(|| cut.clone());
                    for (key, value) in [("entry_feed", &cut), ("exit_feed", &cut), ("ramp_feed", &plunge_now), ("plunge_feed", &cut)] {
                        if p.get(key).is_none_or(Value::is_null) {
                            p.insert(key.into(), value.clone());
                        }
                    }
                    p.entry("coolant").or_insert(coolant);
                }
                _ => {
                    let rpm = rpm.ok_or_else(|| needed(tr!("ui.cam_op_spindle")))?;
                    let cutting = cutting.ok_or_else(|| needed(tr!("ui.cam_op_cutting_feed")))?;
                    let plunge = plunge.unwrap_or(cutting);
                    let p = json!({
                        "name": tr!("ui.cam_tool_preset_default"),
                        "material": null,
                        "spindle_rpm": rpm,
                        "ramp_spindle_rpm": null,
                        "cutting_feed": cutting,
                        "entry_feed": cutting,
                        "exit_feed": cutting,
                        "ramp_feed": plunge,
                        "plunge_feed": plunge,
                        "feed_per_tooth": null,
                        "stepdown": null,
                        "stepover": null,
                        "coolant": coolant,
                    });
                    match presets.first_mut() {
                        Some(first) => *first = p,
                        None => presets.push(p),
                    }
                }
            }
        }
        t.insert("presets".into(), Value::Array(presets));
        Ok(("cam.tools.add", json!({ "tools": [Value::Object(t)] })))
    }
}

/// An id for a new tool no program tool has: `tool-<number>`, then `-2`, `-3`, ...
fn new_id(program: &Value, number: u32) -> String {
    let taken = |id: &str| program["tools"].as_array().into_iter().flatten().any(|t| t["id"] == id);
    let first = format!("tool-{number}");
    if !taken(&first) {
        return first;
    }
    (2..).map(|n| format!("tool-{number}-{n}")).find(|id| !taken(id)).unwrap_or(first)
}

/// The open Tools window.
pub struct ToolsWindow {
    document: String,
    /// Drawn as its own window (opened from the button); otherwise only where a panel docks it.
    pub floating: bool,
    /// The picked tool's id.
    pub pick: Option<String>,
    pub form: Option<Box<ToolForm>>,
    /// "Add from library", open over the list.
    pub picker: Option<Box<crate::manufacture_tool_picker::LibraryPicker>>,
    pub error: Option<String>,
    /// How each linked tool stands against its library (`cam.tools.drift`, by tool id), and what
    /// it was read for (the folder and the job's tools), so it is read again only when they change.
    pub drift: Option<(u64, std::collections::BTreeMap<String, Value>)>,
    /// The shared libraries' names, read with `drift`, and the one a job tool is saved into.
    pub libraries: Vec<String>,
    pub save_to: usize,
}

impl ToolsWindow {
    fn new(app: &crate::SolveApp, floating: bool) -> Self {
        ToolsWindow { document: app.session.document_id.clone(), floating, pick: None, form: None, picker: None, error: None, drift: None, libraries: Vec::new(), save_to: 0 }
    }
}

/// Open the Tools window on the design (or keep it open).
pub fn open(app: &mut crate::SolveApp) {
    if let Some(w) = app.manufacture_tools.as_mut().filter(|w| w.document == app.session.document_id) {
        w.floating = true;
        return;
    }
    app.manufacture_tools = Some(ToolsWindow::new(app, true));
}

/// Open the Tools window on `tool`'s form, as its Edit button does, with the tool picked (a
/// double-click on a tool in the Manufacture tree's TOOLS list).
/// A form with typed but unsaved changes is never thrown away: the window stays on it and says
/// why (Verify Vera on #520).
pub fn edit(app: &mut crate::SolveApp, tool: &Value) {
    let form = ToolForm::edit(&app.session.doc, tool);
    let open_form = app.manufacture_tools.as_ref().filter(|w| w.document == app.session.document_id).and_then(|w| w.form.clone());
    let typed = match open_form {
        None => false,
        Some(f) if f.editing.is_some() && f.editing == form.editing => false,
        Some(f) => !untouched(app, &f),
    };
    open(app);
    if let Some(w) = app.manufacture_tools.as_mut() {
        if typed {
            w.error = Some(tr!("ui.cam_tool_edit_unsaved").to_string());
            return;
        }
        if w.form.as_ref().is_some_and(|f| f.editing.is_some() && f.editing == form.editing) {
            return;
        }
        w.pick = tool["id"].as_str().map(str::to_string);
        w.picker = None;
        w.error = None;
        w.form = Some(Box::new(form));
    }
}

/// Whether the open tool form still shows what it opened with (a saved tool's values, or a new
/// tool's starting ones), so switching away loses nothing.
fn untouched(app: &mut crate::SolveApp, f: &ToolForm) -> bool {
    let program = app.session.execute("cam.program", &json!({})).map(|v| v["program"].clone()).unwrap_or(Value::Null);
    let fresh = match &f.editing {
        Some(id) => match program["tools"].as_array().and_then(|tools| tools.iter().find(|t| t["id"] == id.as_str())) {
            Some(t) => ToolForm::edit(&app.session.doc, t),
            None => return false,
        },
        None => ToolForm::new(&app.session.doc, &program),
    };
    format!("{fresh:?}") == format!("{f:?}")
}

/// The icon for a tool type in the list: the tool-type drawings (a side view of each shape).
pub fn kind_icon(kind: ToolKind) -> &'static str {
    crate::manufacture_window::tool_kind_icon(kind)
}

/// Rows shown before the tool list scrolls.
const LIST_ROWS: f32 = 14.0;

/// A column of the job's tool list, laid out like the setup sheet's tool table. Each one sorts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ToolColumn {
    #[default]
    Number,
    Description,
    Kind,
    Diameter,
    CornerRadius,
    FluteLength,
    StickOut,
    Holder,
    /// How many of the program's operations use the tool.
    Uses,
}

/// The list's columns left to right, with their widths in row heights.
const COLUMNS: [(ToolColumn, f32); 9] = [
    (ToolColumn::Number, 3.0),
    (ToolColumn::Description, 8.0),
    (ToolColumn::Kind, 5.6),
    (ToolColumn::Diameter, 3.6),
    (ToolColumn::CornerRadius, 3.2),
    (ToolColumn::FluteLength, 3.6),
    (ToolColumn::StickOut, 3.6),
    (ToolColumn::Holder, 5.0),
    (ToolColumn::Uses, 2.4),
];

/// How the tool list is ordered: one column, and its direction. `Sort::Listed` (the start)
/// is tool number order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolOrder {
    pub column: ToolColumn,
    pub sort: ui_kit::Sort,
}

/// Where the list's order is kept between sessions.
fn order_id() -> egui::Id {
    egui::Id::unique("sc_cam_tools_order")
}

/// The ids of the tools the program's operations use, with how many operations use each.
pub fn uses(program: &Value) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    for op in program["operations"].as_array().into_iter().flatten() {
        if let Some(id) = op["tool"].as_str() {
            *out.entry(id.to_string()).or_insert(0) += 1;
        }
    }
    out
}

fn holder_name(t: &Value) -> &str {
    t["holder"]["description"].as_str().unwrap_or_default()
}

/// Put `tools` in `order`; `used` counts each tool's operations. Ties, and the start, go by
/// tool number, then description.
pub fn sort_tools(tools: &mut [Value], order: ToolOrder, used: &std::collections::BTreeMap<String, usize>) {
    use std::cmp::Ordering;
    let text = |t: &Value| t["description"].as_str().unwrap_or_default().to_string();
    let by_number = |a: &Value, b: &Value| num(&a["number"]).total_cmp(&num(&b["number"])).then_with(|| ui_kit::natural_cmp(&text(a), &text(b)));
    let kind = |t: &Value| kind_label(serde_json::from_value::<ToolKind>(t["kind"].clone()).unwrap_or(ToolKind::Other));
    let count = |t: &Value| t["id"].as_str().and_then(|id| used.get(id)).copied().unwrap_or(0);
    let by_column = |a: &Value, b: &Value| -> Ordering {
        match order.column {
            ToolColumn::Number => by_number(a, b),
            ToolColumn::Description => ui_kit::natural_cmp(&text(a), &text(b)),
            ToolColumn::Kind => ui_kit::natural_cmp(kind(a), kind(b)),
            ToolColumn::Diameter => num(&a["diameter"]).total_cmp(&num(&b["diameter"])),
            ToolColumn::CornerRadius => num(&a["corner_radius"]).total_cmp(&num(&b["corner_radius"])),
            ToolColumn::FluteLength => num(&a["flute_length"]).total_cmp(&num(&b["flute_length"])),
            ToolColumn::StickOut => num(&a["body_length"]).total_cmp(&num(&b["body_length"])),
            ToolColumn::Holder => ui_kit::natural_cmp(holder_name(a), holder_name(b)),
            ToolColumn::Uses => count(a).cmp(&count(b)),
        }
    };
    match order.sort {
        ui_kit::Sort::Listed => tools.sort_by(by_number),
        ui_kit::Sort::Ascending => tools.sort_by(|a, b| by_column(a, b).then_with(|| by_number(a, b))),
        ui_kit::Sort::Descending => tools.sort_by(|a, b| by_column(b, a).then_with(|| by_number(a, b))),
    }
}

/// The list's full width.
fn list_width() -> f32 {
    COLUMNS.iter().map(|(_, w)| w).sum::<f32>() * ui_kit::row_height()
}

/// The cells of one list line, left to right, in `rect`.
fn cells(rect: egui::Rect) -> [egui::Rect; 9] {
    let unit = ui_kit::row_height();
    let mut x = rect.left();
    let mut out = [rect; 9];
    for (i, (_, w)) in COLUMNS.iter().enumerate() {
        let right = x + w * unit;
        out[i] = egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(right, rect.bottom()));
        x = right;
    }
    out
}

fn column_label(column: ToolColumn) -> &'static str {
    match column {
        ToolColumn::Number => tr!("ui.cam_tools_column_number"),
        ToolColumn::Description => tr!("ui.cam_tool_description"),
        ToolColumn::Kind => tr!("ui.cam_tool_kind"),
        ToolColumn::Diameter => tr!("ui.cam_tools_column_diameter"),
        ToolColumn::CornerRadius => tr!("ui.cam_tools_column_corner"),
        ToolColumn::FluteLength => tr!("ui.cam_tools_column_flutes"),
        ToolColumn::StickOut => tr!("ui.cam_tools_column_stick_out"),
        ToolColumn::Holder => tr!("ui.cam_tools_column_holder"),
        ToolColumn::Uses => tr!("ui.cam_tools_column_uses"),
    }
}

/// The list's headers; a click sorts by that column (again: the other way, then back to tool
/// number order).
fn headers(ui: &mut egui::Ui, order: &mut ToolOrder) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(list_width(), ui_kit::row_height()), egui::Sense::hover());
    for ((column, _), cell) in COLUMNS.into_iter().zip(cells(rect)) {
        let mut sort = if order.column == column { order.sort } else { ui_kit::Sort::Listed };
        let before = sort;
        let response = ui.scope_builder(egui::UiBuilder::new().max_rect(cell.shrink2(egui::vec2(2.0, 0.0))), |ui| {
            ui_kit::sort_header(ui, column_label(column), &mut sort)
        });
        solidcraft_ui_registry::publish_handle(&format!("cam:tools:sort:{column:?}"), response.inner.rect.center());
        if sort != before {
            *order = ToolOrder { column, sort };
        }
    }
}

/// A length for the list: blank when not known (0).
fn length_cell(doc: &Document, v: &Value) -> String {
    let mm = num(v);
    if mm > 0.0 { crate::manufacture_window::tool_size(doc, mm) } else { String::new() }
}

/// One tool row, its cells as the setup sheet's tool table. Returns whether it was clicked.
fn tool_row(app: &crate::SolveApp, ui: &mut egui::Ui, t: &Value, used: usize, picked: bool, mark: Option<(String, bool)>) -> bool {
    let id = t["id"].as_str().unwrap_or_default();
    let kind = serde_json::from_value::<ToolKind>(t["kind"].clone()).unwrap_or(ToolKind::Other);
    let style = || if picked { ui_kit::Text::SelectedNameCell } else { ui_kit::Text::NameCell(false) };
    let size = ui_kit::row_height();
    let doc = &app.session.doc;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(list_width(), size), egui::Sense::hover());
    let row = cells(rect);
    let icon = egui::Rect::from_min_size(row[0].min, egui::vec2(size, size));
    solidcraft_ui_kit::tint::icon(ui.painter(), icon.shrink(size * 0.15), kind_icon(kind), 1.0);
    let warn = mark.as_ref().is_some_and(|(_, w)| *w);
    let texts = [
        format!("T{}", t["number"]),
        match mark {
            Some((m, _)) => format!("{}  ({m})", t["description"].as_str().unwrap_or_default()),
            None => t["description"].as_str().unwrap_or_default().to_string(),
        },
        kind_label(kind).to_string(),
        length_cell(doc, &t["diameter"]),
        length_cell(doc, &t["corner_radius"]),
        length_cell(doc, &t["flute_length"]),
        length_cell(doc, &t["body_length"]),
        holder_name(t).to_string(),
        if used > 0 { used.to_string() } else { String::new() },
    ];
    for (i, (cell, text)) in row.into_iter().zip(texts).enumerate() {
        let cell = if i == 0 { cell.with_min_x(icon.right()) } else { cell };
        ui.scope_builder(egui::UiBuilder::new().max_rect(cell.shrink2(egui::vec2(2.0, 0.0))), |ui| {
            ui.set_clip_rect(cell.intersect(ui.clip_rect()));
            // A tool whose library copy is missing or unreadable says so in the warning colour.
            if i == 1 && warn {
                ui.colored_label(solidcraft_theme::Tokens::get().warning, &text);
            } else {
                ui_kit::text(ui, &text, style());
            }
        });
    }
    solidcraft_ui_registry::publish_handle(&format!("cam:tool:{id}"), rect.center());
    let hover =
        t["description"].as_str().filter(|d| !d.is_empty()).map_or_else(|| kind_label(kind).to_string(), |d| format!("{d} ({})", kind_label(kind)));
    ui.interact(rect, ui.scope_id().with(("cam_tool_row", id)), egui::Sense::click()).on_hover_text(hover).clicked()
}

/// A tool the operation form offers: one of the job's, or one from the machine's library that
/// picking adds to the job.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolChoice {
    pub tool: Value,
    pub in_job: bool,
}

/// The operation form's tool list: the job's tools in T order, then the library's tools not
/// already in the job (same id), in T order. No document reads.
pub fn job_then_library(program_tools: &[Value], library_tools: &[Value]) -> Vec<ToolChoice> {
    let by_number = |a: &Value, b: &Value| num(&a["number"]).total_cmp(&num(&b["number"]));
    let mut job: Vec<Value> = program_tools.to_vec();
    job.sort_by(by_number);
    let ids: std::collections::BTreeSet<&str> = program_tools.iter().filter_map(|t| t["id"].as_str()).collect();
    let mut library: Vec<Value> = library_tools.iter().filter(|t| t["id"].as_str().is_some_and(|id| !ids.contains(id))).cloned().collect();
    library.sort_by(by_number);
    job.into_iter().map(|tool| ToolChoice { tool, in_job: true }).chain(library.into_iter().map(|tool| ToolChoice { tool, in_job: false })).collect()
}

/// The pocket number a library tool takes in the job: `wanted` (its library number) unless a job
/// tool holds it, else the lowest free number above.
pub fn free_number(program: &Value, wanted: u32) -> u32 {
    let used: std::collections::BTreeSet<u32> =
        program["tools"].as_array().into_iter().flatten().filter_map(|t| t["number"].as_u64().and_then(|n| u32::try_from(n).ok())).collect();
    crate::manufacture_tool_picker::free_number(&used, wanted)
}

/// A tool setting's name for people, by its field name in the tool record.
pub fn setting_label(field: &str) -> String {
    let label = match field {
        "kind" => tr!("ui.cam_tool_kind"),
        "description" => tr!("ui.cam_tool_description"),
        "diameter" => tr!("ui.cam_tool_diameter"),
        "corner_radius" => tr!("ui.cam_tool_corner_radius"),
        "tip_angle" => tr!("ui.cam_tool_tip_angle"),
        "flute_length" => tr!("ui.cam_tool_flute_length"),
        "body_length" => tr!("ui.cam_tool_stick_out"),
        "shaft_diameter" => tr!("ui.cam_tool_shank_diameter"),
        "flutes" => tr!("ui.cam_tool_flutes"),
        "centre_cutting" => tr!("ui.cam_tool_centre_cutting"),
        "thread_pitch" => tr!("ui.cam_tool_thread_pitch"),
        "tip_diameter" => tr!("ui.cam_tool_tip_diameter"),
        "coolant" => tr!("ui.cam_op_coolant"),
        "manual_tool_change" => tr!("ui.cam_tool_manual_change"),
        "holder" => tr!("ui.cam_tools_column_holder"),
        "presets" => tr!("ui.cam_tools_link_field_presets"),
        other => return other.replace('_', " "),
    };
    label.to_string()
}

fn settings(fields: &Value) -> String {
    fields.as_array().into_iter().flatten().filter_map(Value::as_str).map(setting_label).collect::<Vec<_>>().join(", ")
}

/// The short mark beside a linked tool in the list, and whether it is a warning (the library's
/// copy is missing or unreadable), or `None` when it matches its library.
pub fn drift_mark(entry: &Value) -> Option<(String, bool)> {
    let mark = match entry["status"].as_str()? {
        "job_changed" => tr!("ui.cam_tools_link_mark_here"),
        "master_changed" => tr!("ui.cam_tools_link_mark_library"),
        "both_changed" | "conflict" => tr!("ui.cam_tools_link_mark_both"),
        "master_gone" => tr!("ui.cam_tools_link_mark_gone"),
        "unread" => tr!("ui.cam_tools_link_mark_unread"),
        _ => return None,
    };
    Some((mark.to_string(), library_unreadable(entry)))
}

/// Whether a linked tool's library copy is missing or could not be read: shown as a warning,
/// and nothing can be taken from or sent to it.
pub fn library_unreadable(entry: &Value) -> bool {
    matches!(entry["status"].as_str(), Some("master_gone" | "unread"))
}

/// The lines saying what differs between a linked tool and its library, and whether its
/// library's changes can be taken and its own sent.
pub fn drift_lines(entry: &Value) -> (Vec<String>, bool, bool) {
    let library = entry["library"].as_str().unwrap_or_default();
    let mut lines = Vec::new();
    let has = |k: &str| entry[k].as_array().is_some_and(|a| !a.is_empty());
    match entry["status"].as_str().unwrap_or_default() {
        "master_gone" => lines.push(tr!("ui.cam_tools_link_gone", library = library).to_string()),
        "unread" => {
            lines.push(tr!("ui.cam_tools_link_unread", library = library, reason = entry["reason"].as_str().unwrap_or_default()).to_string())
        }
        _ => {
            if has("job") {
                lines.push(tr!("ui.cam_tools_link_here", library = library, fields = &settings(&entry["job"])).to_string());
            }
            if has("master_changed") {
                lines.push(tr!("ui.cam_tools_link_library", library = library, fields = &settings(&entry["master_changed"])).to_string());
            }
            if has("conflict") {
                lines.push(tr!("ui.cam_tools_link_both", library = library, fields = &settings(&entry["conflict"])).to_string());
            }
        }
    }
    let readable = !library_unreadable(entry);
    let take = readable && (has("master_changed") || has("conflict"));
    let send = readable && has("job") && !has("conflict");
    (lines, take, send)
}

/// Read how the linked tools stand against their libraries, when the folder or the job's tools
/// changed since the last read. Libraries are files on the shop's shared drive, so never every
/// frame.
fn read_drift(app: &mut crate::SolveApp, w: &mut ToolsWindow, tools: &[Value]) {
    use std::hash::{Hash, Hasher};
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let linked: Vec<&Value> = tools.iter().filter(|t| t.get("source").is_some_and(|s| !s.is_null())).collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    folder.hash(&mut h);
    for t in &linked {
        t.to_string().hash(&mut h);
    }
    let key = h.finish();
    if w.drift.as_ref().is_some_and(|(k, _)| *k == key) {
        return;
    }
    let mut by_tool = std::collections::BTreeMap::new();
    w.libraries = if folder.is_empty() {
        Vec::new()
    } else {
        app.session
            .execute("cam.tools.library", &json!({ "folder": folder }))
            .map(|v| v["libraries"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    if !linked.is_empty()
        && let Ok(v) = app.session.execute("cam.tools.drift", &json!({ "folder": folder }))
    {
        for e in v["tools"].as_array().into_iter().flatten() {
            if let Some(id) = e["tool"].as_str() {
                by_tool.insert(id.to_string(), e.clone());
            }
        }
    }
    w.drift = Some((key, by_tool));
}

/// What one frame of the list works from, and what its clicks asked for.
struct Pass {
    program: Value,
    tools: Vec<Value>,
    used: std::collections::BTreeMap<String, usize>,
    order: ToolOrder,
    order_before: ToolOrder,
    run: Option<(&'static str, Value)>,
    import: bool,
    open_picker: bool,
}

fn prepare(app: &mut crate::SolveApp, ctx: &egui::Context, w: &mut ToolsWindow) -> Pass {
    let program = app.session.execute("cam.program", &json!({})).map(|v| v["program"].clone()).unwrap_or(Value::Null);
    let mut tools = program["tools"].as_array().cloned().unwrap_or_default();
    let order: ToolOrder = ctx.data_mut(|m| m.get_persisted(order_id())).unwrap_or_default();
    let used = uses(&program);
    sort_tools(&mut tools, order, &used);
    if let Some(id) = &w.pick
        && !tools.iter().any(|t| t["id"] == id.as_str())
    {
        w.pick = None;
    }
    read_drift(app, w, &tools);
    Pass { program, tools, used, order, order_before: order, run: None, import: false, open_picker: false }
}

/// The list (or the tool form, or the library picker, when one is open) in `ui`.
fn body(app: &mut crate::SolveApp, ui: &mut egui::Ui, w: &mut ToolsWindow, pass: &mut Pass) {
    // The tool form's labels carry their pictures, as the other Manufacture forms do.
    ui_kit::with_label_icons(ui, crate::manufacture_label_icons::for_label, |ui| body_rows(app, ui, w, pass));
}

fn body_rows(app: &mut crate::SolveApp, ui: &mut egui::Ui, w: &mut ToolsWindow, pass: &mut Pass) {
    if let Some(e) = &w.error {
        ui_kit::text(ui, e, ui_kit::Text::Error("cam_tools_error"));
    }
    if let Some(mut f) = w.form.take() {
        if show(app, ui, &pass.program, &mut f, &mut pass.run, &mut w.error) {
            w.form = Some(f);
        }
        return;
    }
    if let Some(mut p) = w.picker.take() {
        if crate::manufacture_tool_picker::show(app, ui, &pass.tools, &mut p, &mut pass.run) {
            w.picker = Some(p);
        }
        return;
    }
    let tools = &pass.tools;
    if tools.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.no_tools"), ui_kit::Text::Note("cam_tools_none"));
    }
    ui_kit::text(ui, tr!("ui.cam_tools_job_note"), ui_kit::Text::Note("cam_tools_job_note"));
    egui::ScrollArea::horizontal().id_salt("cam_tools_list_across").show(ui, |ui| {
        ui.vertical(|ui| {
            if !tools.is_empty() {
                headers(ui, &mut pass.order);
            }
            egui::ScrollArea::vertical().id_salt("cam_tools_list").max_height(ui_kit::row_height() * LIST_ROWS).show(ui, |ui| {
                for t in tools {
                    let id = t["id"].as_str().unwrap_or_default().to_string();
                    let picked = w.pick.as_deref() == Some(id.as_str());
                    let mark = w.drift.as_ref().and_then(|(_, d)| d.get(&id)).and_then(drift_mark);
                    if tool_row(app, ui, t, pass.used.get(&id).copied().unwrap_or(0), picked, mark) {
                        w.pick = Some(id);
                    }
                }
            });
        });
    });
    ui.horizontal_wrapped(|ui| {
        if ui_kit::icon_label_button(ui, tr!("ui.cam_tool_new"), "new", true, false).on_hover_text(tr!("ui.cam_tool_new_help")).clicked() {
            w.form = Some(Box::new(ToolForm::new(&app.session.doc, &pass.program)));
        }
        let picked = w.pick.as_ref().and_then(|id| tools.iter().find(|t| t["id"] == id.as_str()));
        if ui_kit::icon_label_button(ui, tr!("ui.cam.edit"), "edit", picked.is_some(), false).clicked()
            && let Some(t) = picked
        {
            w.form = Some(Box::new(ToolForm::edit(&app.session.doc, t)));
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.delete"), "delete", picked.is_some(), true).clicked()
            && let Some(id) = &w.pick
        {
            pass.run = Some(("cam.tool.remove", json!({ "tool": id })));
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_pick_open"), "list", true, false)
            .on_hover_text(tr!("ui.cam_tools_pick_open_help"))
            .clicked()
        {
            pass.open_picker = true;
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.import_tools"), "import", true, false).clicked() {
            pass.import = true;
        }
    });
    // A job tool not linked to a library can be saved into one, and is then linked to it.
    let unlinked = w.pick.as_ref().and_then(|id| tools.iter().find(|t| t["id"] == id.as_str())).filter(|t| t.get("source").is_none_or(Value::is_null));
    if let (Some(t), false) = (unlinked, w.libraries.is_empty()) {
        let names: Vec<&str> = w.libraries.iter().map(String::as_str).collect();
        ui_kit::choice_row(ui, tr!("ui.cam_tools_save_to"), "cam_tools_save_to", &mut w.save_to, &names);
        if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_save"), "export", true, false).on_hover_text(tr!("ui.cam_tools_save_help")).clicked()
            && let Some(to) = w.libraries.get(w.save_to)
        {
            let folder = app.preferences.cam_tool_library.trim().to_string();
            pass.run = Some(("cam.tools.library_copy", json!({ "folder": folder, "to": to, "tools": [t["id"].clone()] })));
        }
    }
    // The picked tool against its library: what differs, and the user's pick of which way.
    let entry = w.pick.as_ref().and_then(|id| w.drift.as_ref().and_then(|(_, d)| d.get(id)));
    if let (Some(id), Some(entry)) = (w.pick.clone(), entry) {
        let (lines, take, send) = drift_lines(entry);
        for line in &lines {
            if library_unreadable(entry) {
                ui.add(egui::Label::new(egui::RichText::new(line).color(solidcraft_theme::Tokens::get().warning)).wrap());
            } else {
                ui_kit::text(ui, line, ui_kit::Text::Note("cam_tools_link_line"));
            }
        }
        let folder = app.preferences.cam_tool_library.trim().to_string();
        ui.horizontal_wrapped(|ui| {
            // A setting changed on both sides takes the library's: say whose change goes before
            // the press.
            let replaces = entry["conflict"].as_array().is_some_and(|a| !a.is_empty());
            let take_help = if replaces {
                tr!("ui.cam_tools_link_take_replaces", fields = &settings(&entry["conflict"])).to_string()
            } else {
                tr!("ui.cam_tools_link_take_help").to_string()
            };
            if take
                && ui_kit::icon_label_button(ui, tr!("ui.cam_tools_link_take"), "import", true, false)
                    .on_hover_text(take_help)
                    .clicked()
            {
                pass.run = Some(("cam.tools.take_master", json!({ "folder": folder, "tool": id })));
            }
            let can_send = send;
            let has_job = entry["job"].as_array().is_some_and(|a| !a.is_empty());
            if has_job {
                let help = if can_send { tr!("ui.cam_tools_link_send_help") } else { tr!("ui.cam_tools_link_send_clash") };
                if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_link_send"), "export", can_send, false).on_hover_text(help).clicked() && can_send {
                    pass.run = Some(("cam.tools.send_master", json!({ "folder": folder, "tool": id })));
                }
            }
        });
    }
}

/// After drawing: open the picker, read the library, keep the order, run the command asked
/// for. Returns whether the import was asked for (started once the state is put back).
fn finish(app: &mut crate::SolveApp, ctx: &egui::Context, w: &mut ToolsWindow, pass: Pass) -> bool {
    if pass.open_picker {
        w.picker = Some(Box::new(crate::manufacture_tool_picker::LibraryPicker::open(ctx)));
    }
    if let Some(p) = w.picker.as_mut() {
        p.refresh(app);
    }
    if pass.order != pass.order_before {
        let order = pass.order;
        ctx.data_mut(|m| m.insert_persisted(order_id(), order));
    }
    if let Some((id, params)) = pass.run {
        match app.run(id, params.clone()) {
            Ok(_) if id == "cam.tools.library_copy" => {
                // The picker stays open on the libraries as they are now.
                w.error = None;
                w.drift = None;
                if let Some(p) = w.picker.as_mut() {
                    p.ticked.clear();
                    p.reload = true;
                }
            }
            Ok(_) => {
                w.error = None;
                w.form = None;
                w.picker = None;
                // A library file may have changed with the job (a send): read them again.
                w.drift = None;
                if id == "cam.tools.add" {
                    w.pick = params["tools"][0]["id"].as_str().map(str::to_string);
                }
            }
            Err(e) => w.error = Some(e),
        }
    }
    pass.import
}

/// The job's tool list drawn into `ui`, for a docked panel (the Manufacture tree). Shares its
/// state with the Tools window.
pub fn show_list(app: &mut crate::SolveApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut w = match app.manufacture_tools.take() {
        Some(w) if w.document == app.session.document_id => w,
        _ => ToolsWindow::new(app, false),
    };
    let mut pass = prepare(app, &ctx, &mut w);
    body(app, ui, &mut w, &mut pass);
    let import = finish(app, &ctx, &mut w, pass);
    app.manufacture_tools = Some(w);
    if import {
        crate::manufacture_window::start(app, "cam.tools.import");
    }
}

/// Draw the Tools window when it is open. Called once per frame.
pub fn show_window(app: &mut crate::SolveApp, ctx: &egui::Context) {
    let Some(mut w) = app.manufacture_tools.take() else { return };
    if w.document != app.session.document_id || !w.floating {
        app.manufacture_tools = Some(w);
        return;
    }
    let mut pass = prepare(app, ctx, &mut w);
    let title = tr!("ui.cam_tools_window").to_string();
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_cam_tools_window"), "list", &title)
        .fields()
        .keep_open_on_escape()
        .actions("", tr!("ui.close"), None)
        .show(ctx, true, |ui| body(app, ui, &mut w, &mut pass));
    let import = finish(app, ctx, &mut w, pass);
    if closed || action != ui_kit::Action::None {
        // Closed: a docked list keeps the state.
        w.floating = false;
    }
    app.manufacture_tools = Some(w);
    if import {
        crate::manufacture_window::start(app, "cam.tools.import");
    }
}

/// Draw the tool form. False when it closes (Cancel, or Save sent its command).
pub fn show(
    app: &mut crate::SolveApp,
    ui: &mut egui::Ui,
    program: &Value,
    f: &mut ToolForm,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    let heading = if f.editing.is_some() { tr!("ui.cam_tool_edit") } else { tr!("ui.cam_tool_new") };
    ui_kit::text(ui, heading, ui_kit::Text::Heading("cam_tool_form"));
    let unit = length_input::unit(&app.session.doc).to_string();
    ui_kit::text_row(ui, tr!("ui.cam_tool_number"), &mut f.number, "");
    let kinds: Vec<&str> = KINDS.iter().map(|k| kind_label(*k)).collect();
    ui_kit::choice_row(ui, tr!("ui.cam_tool_kind"), "cam_tool_kind", &mut f.kind, &kinds);
    ui_kit::text_row(ui, tr!("ui.cam_tool_description"), &mut f.description, tr!("ui.cam_tool_description_hint"));
    let kind = f.kind();
    let shown = figure_dims(kind);
    // The tool's sizes beside its picture; the one under the pointer or with the keyboard lights
    // up on the picture and its explanation shows under it.
    {
        let ToolForm { diameter, corner_radius, tip_angle, tip_diameter, thread_pitch, flute_length, stick_out, shank_diameter, .. } = f;
        // The picture is drawn to the sizes as typed so far, so it changes as they are typed.
        let doc = &app.session.doc;
        let mm = |text: &String| length_input::eval(doc, text, ValueKind::Length).unwrap_or(0.0);
        let size = crate::manufacture_tool_figure::ToolSize {
            diameter: mm(diameter),
            corner_radius: mm(corner_radius),
            tip_angle: length_input::eval(doc, tip_angle, ValueKind::Angle).unwrap_or(0.0),
            tip_diameter: mm(tip_diameter),
            flute_length: mm(flute_length),
            stick_out: mm(stick_out),
            shank_diameter: mm(shank_diameter),
        };
        let mut by_dim: Vec<(ToolDim, &str, &mut String)> = vec![
            (ToolDim::Diameter, tr!("ui.cam_tool_diameter"), diameter),
            (ToolDim::CornerRadius, tr!("ui.cam_tool_corner_radius"), corner_radius),
            (ToolDim::TipAngle, tr!("ui.cam_tool_tip_angle"), tip_angle),
            (ToolDim::TipDiameter, tr!("ui.cam_tool_tip_diameter"), tip_diameter),
            (ToolDim::ThreadPitch, tr!("ui.cam_tool_thread_pitch"), thread_pitch),
            (ToolDim::FluteLength, tr!("ui.cam_tool_flute_length"), flute_length),
            (ToolDim::StickOut, tr!("ui.cam_tool_stick_out"), stick_out),
            (ToolDim::ShankDiameter, tr!("ui.cam_tool_shank_diameter"), shank_diameter),
        ];
        by_dim.retain(|(d, ..)| shown.contains(d));
        let keys: Vec<ToolDim> = by_dim.iter().map(|(d, ..)| *d).collect();
        let mut fields: Vec<(&str, &mut String)> = by_dim.into_iter().map(|(_, label, value)| (label, value)).collect();
        let end = crate::manufacture_tool_figure::end_of(kind);
        let mut hot = None;
        ui_kit::figure_rows(ui, "cam tool", &mut fields, |painter, pic, slots| {
            let slots: Vec<_> = keys.iter().zip(slots).map(|(d, s)| (*d, s.rect, s.hot)).collect();
            hot = slots.iter().find(|s| s.2).map(|s| s.0);
            crate::manufacture_tool_figure::paint(painter, pic, end, &size, &slots);
        });
        ui_kit::status_line(ui, dim_help(hot), ui_kit::StatusTone::Dim);
    }
    ui_kit::text_row(ui, tr!("ui.cam_tool_flutes"), &mut f.flutes, "");
    let coolants: Vec<&str> = COOLANTS.iter().map(|c| coolant_label(*c)).collect();
    ui_kit::choice_row(ui, tr!("ui.cam_op_coolant"), "cam_tool_coolant", &mut f.coolant, &coolants);
    let centre = [tr!("ui.cam_tool_centre_cutting_unknown"), tr!("ui.cam_tool_centre_cutting_yes"), tr!("ui.cam_tool_centre_cutting_no")];
    ui_kit::choice_row(ui, tr!("ui.cam_tool_centre_cutting"), "cam_tool_centre_cutting", &mut f.centre_cutting, &centre);
    ui_kit::checkbox(ui, tr!("ui.cam_tool_manual_change"), &mut f.manual_tool_change);
    ui_kit::text(ui, tr!("ui.cam_tool_feeds_note"), ui_kit::Text::Note("cam_tool_feeds_note"));
    // The tool's size, as the boxes above hold it now, for the surface speed and chip load.
    let doc = &app.session.doc;
    let diameter = length_input::eval(doc, &f.diameter, ValueKind::Length).ok().filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0);
    let flutes = f.flutes.trim().parse::<u32>().unwrap_or(0);
    let per_rev = solidcraft_cam_library::linked::per_rev_kind(f.kind());
    let tap_pitch = if f.kind() == ToolKind::Tap { length_input::eval(doc, &f.thread_pitch, ValueKind::Length).ok() } else { None };
    let tool = crate::manufacture_feeds::FeedTool { diameter, flutes, tap_pitch };
    crate::manufacture_feeds::rows(ui, doc, &mut f.feeds, &mut f.feeds_seen, tool, per_rev);
    ui_kit::expr_row(ui, &tr!("ui.cam_op_plunge_feed_unit", unit = &unit), &mut f.plunge_feed);
    let doc = &app.session.doc;
    crate::manufacture_window::form_buttons(ui, || f.command(doc, program), run, error)
}

#[cfg(test)]
#[path = "manufacture_tools_tests.rs"]
mod tests;
