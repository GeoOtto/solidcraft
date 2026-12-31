//! The Tools panel: the design's tools as a list ([`list`]), the library picker, and the tool
//! form: a tool typed in by hand, or one edited, sent as `cam.tools.add` (which adds a new id and
//! replaces a tool with the same id). It docks like the Browser and History, apart from the setups
//! and operations, opened by [`open`] (the Manufacture tab's Manage group). Every change is a command, so it is undone and saved like any other. Lengths are typed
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
use crate::manufacture_operation_form::shown_rpm;
use crate::manufacture_tool_figure::ToolDim;
use crate::ui_kit;

#[path = "manufacture_tool_list.rs"]
pub(crate) mod list;
pub use list::ToolColumn;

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

/// Whether it matters for a tool of this kind if it cuts at its middle: not for one made to go down a
/// hole, nor for a probe.
fn asks_centre(kind: ToolKind) -> bool {
    use ToolKind as K;
    !matches!(kind, K::Drill | K::SpotDrill | K::CenterDrill | K::CounterSink | K::CounterBore | K::Reamer | K::BoringBar | K::Tap | K::Probe)
}

/// Coolants in the Coolant list's order.
const COOLANTS: &[Coolant] = &[Coolant::Off, Coolant::Flood, Coolant::Mist, Coolant::ThroughTool, Coolant::Air, Coolant::AirThroughTool];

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
    /// What the shop's speeds and feeds table gives for the tool as typed.
    pub(crate) shop_feeds: crate::manufacture_shop_feeds::Held,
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

    /// The T number with the length and diameter offsets Save gives it. A new tool's offsets follow
    /// its number; an edited one keeps its own unless they still followed the old number.
    pub(crate) fn offsets(&self, number: u32) -> Value {
        let mut t = json!({});
        crate::manufacture_tool_offsets::set_number(&mut t, self.base.as_ref().unwrap_or(&Value::Null), number);
        t
    }

    /// Have the tool's offsets follow the T number, whatever it is typed as from here on.
    pub(crate) fn offsets_follow(&mut self) {
        if let Some(b) = self.base.as_mut() {
            crate::manufacture_tool_offsets::follow(b);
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
                rpm: opt(&preset["spindle_rpm"], &shown_rpm),
                feed: opt(&preset["cutting_feed"], &|f| per_min(doc, f)),
                ..FeedTexts::default()
            },
            feeds_seen: Seen::default(),
            plunge_feed: opt(&preset["plunge_feed"], &|f| per_min(doc, f)),
            shop_feeds: Default::default(),
        }
    }

    /// A new tool that starts as a copy of `tool`, at the next free number and in no library:
    /// nothing is added until it is saved.
    pub fn copy_of(doc: &Document, program: &Value, tool: &Value) -> ToolForm {
        let mut base = tool.clone();
        if let Some(o) = base.as_object_mut() {
            o.remove("id");
            o.remove("source");
        }
        ToolForm { editing: None, number: ToolForm::new(doc, program).number, base: Some(base), ..ToolForm::edit(doc, tool) }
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
        let offsets = self.offsets(number);
        for key in ["length_offset", "diameter_offset"] {
            set(key, offsets[key].clone());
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
        // A stored speed the box still shows rounded is saved as it was, not as shown.
        let stored = self.base.as_ref().and_then(|b| b["presets"][0]["spindle_rpm"].as_f64());
        let rpm = match stored.filter(|v| shown_rpm(*v) == self.feeds.rpm.trim()) {
            Some(v) => Some(v),
            None => optional(&self.feeds.rpm, tr!("ui.cam_op_spindle"), ValueKind::Unitless)?,
        };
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
        let mut tool = Value::Object(t);
        if let Some(base) = &self.base {
            keep_shown(&mut tool, base);
        }
        Ok(("cam.tools.add", json!({ "tools": [tool] })))
    }
}

/// Put `base`'s own number back wherever `tool`'s differs from it only by the rounding of the text
/// the form showed, so saving a tool as it was does not make it differ from its library. The form
/// shows lengths to a millionth of an inch (`2e-5` mm).
fn keep_shown(tool: &mut Value, base: &Value) {
    match (tool, base) {
        (Value::Object(t), Value::Object(b)) => t.iter_mut().for_each(|(k, v)| {
            if let Some(b) = b.get(k) {
                keep_shown(v, b);
            }
        }),
        (Value::Array(t), Value::Array(b)) => t.iter_mut().zip(b).for_each(|(v, b)| keep_shown(v, b)),
        (tool, base) => {
            if let (Some(now), Some(was)) = (tool.as_f64(), base.as_f64())
                && (now - was).abs() <= 2e-5 + was.abs() * 1e-7
            {
                *tool = base.clone();
            }
        }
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

/// A tool opened from a toolpath's form.
#[derive(Clone, Debug)]
pub(crate) struct BackToToolpath {
    /// The tool as it was then.
    tool: solidcraft_engine::doc::manufacture::model::Tool,
    /// The panel was closed, and closes again.
    close: bool,
}

/// The Tools panel's state.
pub struct ToolsWindow {
    document: String,
    /// Whether the docked panel shows; closed, it keeps its state.
    pub open: bool,
    /// The tool whose line is open in the list, by id.
    pub pick: Option<String>,
    /// Which tools the list shows, and what is typed in its find box.
    pub filter: list::Filter,
    pub find: String,
    pub form: Option<Box<ToolForm>>,
    /// "Add from library", open over the list.
    pub picker: Option<Box<crate::manufacture_tool_picker::LibraryPicker>>,
    /// The picker as it was left, with what it had read and ticked: it shows at once when it comes
    /// back, and the libraries are read again behind it.
    pub(crate) parked: Option<Box<crate::manufacture_tool_picker::LibraryPicker>>,
    /// The Tools button was pressed: show the library picker (George, 2026-12-23).
    pub(crate) to_library: bool,
    pub error: Option<String>,
    /// How each linked tool stands against its library (`cam.tools.drift`, by tool id), and what
    /// it was read for (the folder and the job's tools), so it is read again only when they change,
    /// when the panel opens and when asked.
    pub drift: Option<(u64, std::collections::BTreeMap<String, Value>)>,
    /// The next `drift`, being read.
    pub(crate) drift_wait: Option<DriftWait>,
    /// The toolpath form's pencil opened the tool: what its form goes back to.
    pub(crate) back: Option<BackToToolpath>,
    /// The shared libraries' names, read with `drift`: a job tool can be saved into one.
    pub libraries: Vec<String>,
}

impl ToolsWindow {
    fn new(app: &crate::SolveApp) -> Self {
        ToolsWindow {
            document: app.session.document_id.clone(),
            open: true,
            pick: None,
            filter: list::Filter::default(),
            find: String::new(),
            form: None,
            picker: None,
            parked: None,
            to_library: false,
            error: None,
            drift: None,
            drift_wait: None,
            back: None,
            libraries: Vec::new(),
        }
    }

    /// Compare the job's tools with their libraries again.
    pub(crate) fn check_libraries(&mut self) {
        self.drift = None;
        if let Some(wait) = &mut self.drift_wait {
            wait.again = true;
        }
    }

    /// Show the library picker, as it was left or on the library picked last time. It reads the
    /// libraries again either way.
    fn show_picker(&mut self, ctx: &egui::Context) {
        if self.picker.is_none() {
            let mut p = self.parked.take().unwrap_or_else(|| Box::new(crate::manufacture_tool_picker::LibraryPicker::open(ctx)));
            p.reload = true;
            self.picker = Some(p);
        }
    }

    /// Back to the job's tools; the picker keeps what it has read and ticked.
    fn park_picker(&mut self) {
        if let Some(p) = self.picker.take() {
            self.parked = Some(p);
        }
    }
}

/// Open the Tools panel on the design (or keep it open).
pub fn open(app: &mut crate::SolveApp) {
    if let Some(w) = app.manufacture_tools.as_mut().filter(|w| w.document == app.session.document_id) {
        // A library may have changed while the panel was closed.
        if !w.open {
            w.check_libraries();
        }
        w.open = true;
        crate::panel_runtime::bring_to_front(app, "manufacture-tools");
        return;
    }
    app.manufacture_tools = Some(ToolsWindow::new(app));
}

/// The Tools button: the panel straight on the library picker, with the job's own tools above it
/// (George, 2026-12-23). A tool form with typed but unsaved changes stays, and says why.
pub fn open_library(app: &mut crate::SolveApp) {
    open(app);
    let form = app.manufacture_tools.as_ref().and_then(|w| w.form.clone());
    let typed = form.is_some_and(|f| !untouched(app, &f));
    if let Some(w) = app.manufacture_tools.as_mut() {
        if typed {
            w.error = Some(tr!("ui.cam_tool_edit_unsaved").to_string());
            return;
        }
        w.form = None;
        w.error = None;
        w.to_library = true;
    }
}

/// Open the Tools panel on `tool`'s form, as its Edit button does, with the tool picked (a
/// double-click on a tool in the Manufacture tree's TOOLS list).
/// A form with typed but unsaved changes is never thrown away: the panel stays on it and says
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
        w.park_picker();
        w.to_library = false;
        w.error = None;
        w.form = Some(Box::new(form));
    }
}

/// [`edit`] from a toolpath's form: saved or canceled, the panel goes back to how it was, and the
/// toolpath has the tool as it is then.
pub(crate) fn edit_for_toolpath(app: &mut crate::SolveApp, tool: solidcraft_engine::doc::manufacture::model::Tool) {
    let close = !panel_open(app);
    let Ok(value) = serde_json::to_value(&tool) else { return };
    edit(app, &value);
    if let Some(w) = app.manufacture_tools.as_mut()
        && w.form.as_ref().is_some_and(|f| f.editing.as_deref() == Some(tool.id.as_str()))
    {
        w.back = Some(BackToToolpath { tool, close });
    }
}

/// The tool's form that a toolpath's pencil opened is gone.
fn back_to_toolpath(app: &mut crate::SolveApp, back: BackToToolpath) {
    let doc = app.session.doc.clone();
    if let (Some(now), Some(w)) = (doc.manufacture.tool(&back.tool.id), app.manufacture.as_mut())
        && *now != back.tool
    {
        for form in w.form.iter_mut().chain(w.open_forms.forms_mut()) {
            if let crate::manufacture_window::Form::Operation(f) = form
                && f.tool == now.id
            {
                f.follow_tool(&doc, &back.tool, now);
            }
        }
    }
    if back.close {
        close(app);
    }
    crate::panel_runtime::bring_to_front(app, "manufacture-form");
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
    // The shop's speeds and feeds are looked up, not typed.
    let typed = |f: &ToolForm| {
        let mut f = f.clone();
        f.shop_feeds = Default::default();
        format!("{f:?}")
    };
    typed(&fresh) == typed(f)
}

/// The icon for a tool type in the list: the tool-type drawings (a side view of each shape).
pub fn kind_icon(kind: ToolKind) -> &'static str {
    crate::manufacture_window::tool_kind_icon(kind)
}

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

/// The tools the program's operations use, by tool id: the names of the operations that use each,
/// in program order.
pub fn uses(program: &Value) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    let setups = program["setups"].as_array().into_iter().flatten();
    for op in setups.flat_map(|s| s["operations"].as_array().into_iter().flatten()) {
        if let Some(id) = op["tool"].as_str() {
            out.entry(id.to_string()).or_default().push(op["name"].as_str().unwrap_or_default().to_string());
        }
    }
    out
}

fn holder_name(t: &Value) -> &str {
    t["holder"]["description"].as_str().unwrap_or_default()
}

/// Put `tools` in `order`; `used` counts each tool's operations. Ties, and the start, go by
/// tool number, then description.
pub(crate) fn sort_tools(
    tools: &mut [Value],
    order: ToolOrder,
    used: &std::collections::BTreeMap<String, Vec<String>>,
    stick_outs: &std::collections::BTreeMap<String, crate::manufacture_stick_out::OfTool>,
) {
    use std::cmp::Ordering;
    let text = |t: &Value| t["description"].as_str().unwrap_or_default().to_string();
    let by_number = |a: &Value, b: &Value| num(&a["number"]).total_cmp(&num(&b["number"])).then_with(|| ui_kit::natural_cmp(&text(a), &text(b)));
    let kind = |t: &Value| kind_label(serde_json::from_value::<ToolKind>(t["kind"].clone()).unwrap_or(ToolKind::Other));
    let count = |t: &Value| t["id"].as_str().and_then(|id| used.get(id)).map_or(0, Vec::len);
    // One not told yet comes first, as 0.
    let shortest = |t: &Value| t["id"].as_str().and_then(|id| stick_outs.get(id)?.shortest()).unwrap_or(0.0);
    let by_column = |a: &Value, b: &Value| -> Ordering {
        match order.column {
            ToolColumn::Number => by_number(a, b),
            ToolColumn::Description => ui_kit::natural_cmp(&text(a), &text(b)),
            ToolColumn::Kind => ui_kit::natural_cmp(kind(a), kind(b)),
            ToolColumn::Diameter => num(&a["diameter"]).total_cmp(&num(&b["diameter"])),
            ToolColumn::CornerRadius => num(&a["corner_radius"]).total_cmp(&num(&b["corner_radius"])),
            ToolColumn::FluteLength => num(&a["flute_length"]).total_cmp(&num(&b["flute_length"])),
            ToolColumn::StickOut => num(&a["body_length"]).total_cmp(&num(&b["body_length"])),
            ToolColumn::Shortest => shortest(a).total_cmp(&shortest(b)),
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

/// Settings' names for people, in one line.
pub(crate) fn settings(fields: &Value) -> String {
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
        "unread" => lines.push(tr!("ui.cam_tools_link_unread", library = library, reason = entry["reason"].as_str().unwrap_or_default()).to_string()),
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

/// How the job's linked tools stand against their libraries, as a thread read it.
#[derive(Clone, Debug, Default)]
struct DriftRead {
    libraries: Vec<String>,
    by_tool: std::collections::BTreeMap<String, Value>,
}

/// A read on its way.
#[derive(Clone, Debug)]
pub(crate) struct DriftWait {
    /// What it reads for, as [`ToolsWindow::drift`] keeps it.
    key: u64,
    /// The folder it reads. One stuck on a drive that doesn't answer never holds up another folder's.
    folder: String,
    slot: std::sync::Arc<std::sync::OnceLock<DriftRead>>,
    /// Asked again since it started (a library file was written): its answer may be old.
    again: bool,
}

/// Compare `tools` with their libraries. Needs no design, only where the open one is.
fn compare(folder: &str, design: Option<String>, tools: Vec<solidcraft_engine::doc::manufacture::model::Tool>) -> DriftRead {
    let mut session = solidcraft_engine::Session::default();
    session.path = design;
    let mut out = DriftRead::default();
    if !folder.is_empty() {
        // Only the files changed since the copy on this PC are opened.
        let mut files =
            solidcraft_engine::cmd::manufacture_tool_files::ToolFiles::kept(folder, crate::manufacture_tool_shelf::kept_path().as_deref());
        if files.look().is_ok() {
            out.libraries = files.names();
        }
    }
    if tools.is_empty() {
        return out;
    }
    let doc = std::sync::Arc::make_mut(&mut session.doc);
    std::sync::Arc::make_mut(&mut doc.manufacture).tools = tools;
    if let Ok(v) = session.execute("cam.tools.drift", &json!({ "folder": folder })) {
        for e in v["tools"].as_array().into_iter().flatten() {
            if let Some(id) = e["tool"].as_str() {
                out.by_tool.insert(id.to_string(), e.clone());
            }
        }
    }
    out
}

/// How each linked tool stands against its library, by the tool's id.
#[cfg(test)]
pub(crate) fn library_states(
    folder: &str,
    tools: Vec<solidcraft_engine::doc::manufacture::model::Tool>,
) -> std::collections::BTreeMap<String, String> {
    let read = compare(folder, None, tools);
    read.by_tool.into_iter().map(|(id, e)| (id, e["status"].as_str().unwrap_or_default().to_string())).collect()
}

/// Read how the linked tools stand against their libraries, when the folder or the job's tools
/// changed since the last read. Libraries are files on the shop's shared drive, which may not
/// answer (a laptop away from the shop): a thread reads them, one at a time, and the panel shows
/// what it knows meanwhile.
fn read_drift(app: &crate::SolveApp, ctx: &egui::Context, w: &mut ToolsWindow) {
    use std::hash::{Hash, Hasher};
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let linked: Vec<_> = app.session.doc.manufacture.tools.iter().filter(|t| t.source.is_some()).cloned().collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    folder.hash(&mut h);
    app.session.path.hash(&mut h);
    for t in &linked {
        serde_json::to_string(t).unwrap_or_default().hash(&mut h);
    }
    let key = h.finish();
    if let Some(wait) = w.drift_wait.as_ref().filter(|wait| wait.folder == folder) {
        let Some(read) = wait.slot.get().cloned() else { return };
        if !wait.again && wait.key == key {
            w.libraries = read.libraries;
            w.drift = Some((key, read.by_tool));
        }
    }
    // Read, or for a folder no longer picked: let go of it.
    w.drift_wait = None;
    if w.drift.as_ref().is_some_and(|(k, _)| *k == key) {
        return;
    }
    let slot = std::sync::Arc::new(std::sync::OnceLock::new());
    let (put, wake) = (std::sync::Arc::clone(&slot), ctx.clone());
    let (from, design, tools) = (folder.clone(), app.session.path.clone(), linked.clone());
    let started = crate::worker::spawn("tool library check", move || {
        // A panic is an answer with nothing in it, never a check that is waited for for ever.
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compare(&from, design, tools)));
        let _ = put.set(read.unwrap_or_default());
        wake.request_repaint();
    });
    if started.is_err() {
        // No threads (the browser): read here.
        let _ = slot.set(compare(&folder, app.session.path.clone(), linked));
        ctx.request_repaint();
    }
    w.drift_wait = Some(DriftWait { key, folder, slot, again: false });
}

/// What one frame of the list works from, and what its clicks asked for.
struct Pass {
    program: Value,
    tools: Vec<Value>,
    used: std::collections::BTreeMap<String, Vec<String>>,
    /// The shortest each tool can stick out.
    stick_outs: std::collections::BTreeMap<String, crate::manufacture_stick_out::OfTool>,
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
    let of = |t: &Value| t["id"].as_str().map(|id| (id.to_owned(), crate::manufacture_stick_out::of_tool(app, id)));
    let stick_outs = tools.iter().filter_map(of).collect();
    sort_tools(&mut tools, order, &used, &stick_outs);
    if let Some(id) = &w.pick
        && !tools.iter().any(|t| t["id"] == id.as_str())
    {
        w.pick = None;
    }
    read_drift(app, ctx, w);
    Pass { program, tools, used, stick_outs, order, order_before: order, run: None, import: false, open_picker: false }
}

/// The list (or the tool form, or the library picker, when one is open) in `ui`.
fn body(app: &mut crate::SolveApp, ui: &mut egui::Ui, w: &mut ToolsWindow, pass: &mut Pass) {
    // The tool form's labels carry their pictures, as the other Manufacture forms do.
    ui_kit::with_label_icons(ui, crate::manufacture_label_icons::for_label, |ui| body_rows(app, ui, w, pass));
}

fn body_rows(app: &mut crate::SolveApp, ui: &mut egui::Ui, w: &mut ToolsWindow, pass: &mut Pass) {
    if let Some(mut f) = w.form.take() {
        let mut open = true;
        // The form's error sits with its Save button, which stays in view.
        let error = w.error.clone();
        crate::manufacture_window::with_pinned_buttons(ui, "cam_tool_form", error.as_deref().map(crate::manufacture_window::shop_error), |ui| {
            open = show(app, ui, &pass.program, &mut f, &mut pass.run, &mut w.error);
        });
        if open {
            w.form = Some(f);
        }
        return;
    }
    if let Some(e) = &w.error {
        ui_kit::text(ui, crate::manufacture_window::shop_error(e), ui_kit::Text::Error("cam_tools_error"));
    }
    if let Some(mut p) = w.picker.take() {
        let job = list::strip(app, ui, w, pass);
        if crate::manufacture_tool_picker::show(app, ui, &pass.tools, &mut p, &mut pass.run) {
            w.picker = Some(p);
        } else {
            // Cancel: nothing ticked is kept, only what was read.
            p.untick();
            w.parked = Some(p);
        }
        if let Some(pick) = job {
            w.pick = pick.or(w.pick.take());
            w.park_picker();
        }
        return;
    }
    list::body(app, ui, w, pass);
}

/// After drawing: open the picker, read the library, keep the order, run the command asked
/// for. Returns whether the import was asked for (started once the state is put back).
fn finish(app: &mut crate::SolveApp, ctx: &egui::Context, w: &mut ToolsWindow, pass: Pass) -> bool {
    if pass.open_picker {
        w.show_picker(ctx);
    }
    if let Some(p) = w.picker.as_mut() {
        p.machine = crate::manufacture_window::setup_machine(app);
        p.refresh(app, ctx);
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
                w.check_libraries();
                if let Some(p) = w.picker.as_mut() {
                    p.untick();
                    p.reload = true;
                }
            }
            Ok(_) => {
                w.error = None;
                w.form = None;
                if id == "cam.tools.add"
                    && let Some(p) = w.picker.as_mut()
                {
                    p.untick();
                }
                w.park_picker();
                // A library file may have changed with the job (a send): read them again.
                w.check_libraries();
                if id == "cam.tools.add" {
                    w.pick = params["tools"][0]["id"].as_str().map(str::to_string);
                }
            }
            Err(e) => w.error = Some(e),
        }
    }
    pass.import
}

/// Whether the docked Tools panel shows for the open design.
pub(crate) fn panel_open(app: &crate::SolveApp) -> bool {
    app.manufacture_tools.as_ref().is_some_and(|w| w.open && w.document == app.session.document_id)
}

/// Close the docked panel; it comes back as it was left.
pub(crate) fn close(app: &mut crate::SolveApp) {
    if let Some(w) = app.manufacture_tools.as_mut() {
        w.open = false;
    }
}

/// The docked panel's body: the job's tools, the tool form or the library picker. It docks,
/// resizes and folds like the Browser and History.
pub(crate) fn panel_content(app: &mut crate::SolveApp, ui: &mut egui::Ui) {
    crate::manufacture_window::side_room(ui, |ui| crate::manufacture_window::in_shop_unit(app, |app| panel_content_in_unit(app, ui)));
}

fn panel_content_in_unit(app: &mut crate::SolveApp, ui: &mut egui::Ui) {
    let Some(mut w) = app.manufacture_tools.take() else { return };
    if w.document != app.session.document_id {
        app.manufacture_tools = Some(w);
        return;
    }
    let ctx = ui.ctx().clone();
    if std::mem::take(&mut w.to_library) {
        w.show_picker(&ctx);
    }
    let mut pass = prepare(app, &ctx, &mut w);
    body(app, ui, &mut w, &mut pass);
    let import = finish(app, &ctx, &mut w, pass);
    let back = if w.form.is_none() { w.back.take() } else { None };
    app.manufacture_tools = Some(w);
    if let Some(back) = back {
        back_to_toolpath(app, back);
    }
    if import {
        crate::manufacture_window::start(app, "cam.tools.import");
    }
}

/// A group's heading in the form, set off from the rows above it.
fn heading_row(ui: &mut egui::Ui, words: &str) {
    ui.add_space(solidcraft_theme::Tokens::get().space_8);
    ui_kit::section_heading(ui, words);
}

/// Ask the shop's speeds and feeds table for the tool as typed, in the material of the first setup
/// that names one. Boxes that don't make a tool yet, or a job with no material, ask nothing.
fn read_shop_feeds(app: &crate::SolveApp, ctx: &egui::Context, program: &Value, f: &mut ToolForm) {
    let doc = &app.session.doc;
    let setup = doc.manufacture.setups.iter().find(|s| s.material.is_some() || s.material_text.is_some()).map(|s| s.id.clone());
    let tool = f.command(doc, program).ok().and_then(|(_, p)| serde_json::from_value(p["tools"][0].clone()).ok());
    let (Some(setup), Some(tool)) = (setup, tool) else {
        f.shop_feeds = Default::default();
        return;
    };
    crate::manufacture_shop_feeds::read_once(app, Some(ctx), &mut f.shop_feeds, &setup, None, &tool);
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
    if let Ok(number) = f.number.trim().parse::<u32>()
        && crate::manufacture_tool_offsets::note(ui, &f.offsets(number))
    {
        f.offsets_follow();
    }
    let kinds: Vec<&str> = KINDS.iter().map(|k| kind_label(*k)).collect();
    ui_kit::choice_row(ui, tr!("ui.cam_tool_kind"), "cam_tool_kind", &mut f.kind, &kinds);
    ui_kit::text_row(ui, tr!("ui.cam_tool_description"), &mut f.description, tr!("ui.cam_tool_description_hint"));
    heading_row(ui, tr!("ui.cam_tools_group_sizes"));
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
    heading_row(ui, tr!("ui.cam_tools_link_field_presets"));
    ui_kit::text(ui, tr!("ui.cam_tool_feeds_note"), ui_kit::Text::Note("cam_tool_feeds_note"));
    // The tool's size, as the boxes above hold it now, for the surface speed and chip load.
    let doc = &app.session.doc;
    let diameter = length_input::eval(doc, &f.diameter, ValueKind::Length).ok().filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0);
    let flutes = f.flutes.trim().parse::<u32>().unwrap_or(0);
    let per_rev = solidcraft_cam_library::linked::per_rev_kind(f.kind());
    let tap_pitch = if f.kind() == ToolKind::Tap { length_input::eval(doc, &f.thread_pitch, ValueKind::Length).ok() } else { None };
    let tool = crate::manufacture_feeds::FeedTool { diameter, flutes, tap_pitch };
    crate::manufacture_feeds::rows(ui, doc, &mut f.feeds, &mut f.feeds_seen, tool, per_rev);
    read_shop_feeds(app, ui.ctx(), program, f);
    let doc = &app.session.doc;
    if let Some(feeds) = f.shop_feeds.answer() {
        crate::manufacture_shop_feeds::tool_rows(ui, doc, feeds, flutes, per_rev);
    }
    heading_row(ui, tr!("ui.cam_tools_group_holder"));
    if let Some(holder) = f.base.as_ref().map(holder_name).filter(|h| !h.is_empty()) {
        ui_kit::value_row(ui, tr!("ui.cam_tools_column_holder"), holder);
    }
    let coolants: Vec<&str> = COOLANTS.iter().map(|c| coolant_label(*c)).collect();
    ui_kit::choice_row(ui, tr!("ui.cam_op_coolant"), "cam_tool_coolant", &mut f.coolant, &coolants);
    // The settings a tool seldom needs.
    ui_kit::section(ui, "cam_tool_form_more", tr!("ui.cam_tools_group_more"), false, |ui| {
        ui_kit::expr_row(ui, &tr!("ui.cam_op_plunge_feed_unit", unit = &unit), &mut f.plunge_feed);
        // Said of a tool it means nothing for, it stays to be seen.
        if asks_centre(f.kind()) || f.centre_cutting != 0 {
            let centre = [tr!("ui.cam_tool_centre_cutting_unknown"), tr!("ui.cam_tool_centre_cutting_yes"), tr!("ui.cam_tool_centre_cutting_no")];
            ui_kit::choice_row(ui, tr!("ui.cam_tool_centre_cutting"), "cam_tool_centre_cutting", &mut f.centre_cutting, &centre);
        }
        ui_kit::checkbox(ui, tr!("ui.cam_tool_manual_change"), &mut f.manual_tool_change);
    });
    crate::manufacture_window::form_buttons(ui, || f.command(doc, program), run, error)
}

#[cfg(test)]
#[path = "manufacture_tools_tests.rs"]
mod tests;
