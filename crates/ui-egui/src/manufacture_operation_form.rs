//! The operation form of the Manufacture window: what an operation cuts, with which tool, and its
//! heights, passes, speeds and feeds, typed in the design's unit (feeds per minute). It builds the
//! parameters of `cam.operation.create` and `cam.operation.update`; the window runs them.

use serde_json::{Value, json};
use solidcraft_engine::doc::expr::Kind;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_window::{form_buttons, number, text, tool_line};
use crate::ui_kit;

/// The strategies the operation form offers (cam-model `Strategy` names), in menu order.
pub const STRATEGIES: [(&str, &str); 4] = [
    ("face", "ui.cam.strategy_face"),
    ("contour2d", "ui.cam.strategy_contour"),
    ("pocket2d", "ui.cam.strategy_pocket"),
    ("drill", "ui.cam.strategy_drill"),
];

/// The operation form's fields, as typed.
#[derive(Clone, Debug, Default)]
pub struct OperationForm {
    pub setup: String,
    /// The operation being edited; a new one when `None`.
    pub editing: Option<String>,
    pub name: String,
    pub tool: usize,
    pub strategy: usize,
    pub top: String,
    pub bottom: String,
    pub stepdown: String,
    pub stepover: String,
    pub clearance: String,
    pub retract: String,
    pub rpm: String,
    pub feed: String,
    pub plunge: String,
}

/// Defaults for a new operation, in the design's unit; speeds and feeds left blank, so the command
/// takes the tool's first preset.
pub(crate) fn new_form(app: &SolveApp, setup: &str) -> OperationForm {
    let doc = &app.session.doc;
    OperationForm {
        setup: setup.to_string(),
        editing: None,
        name: String::new(),
        tool: 0,
        strategy: 0,
        top: length_input::shown(doc, 0.0),
        bottom: length_input::shown(doc, -1.0),
        stepdown: length_input::shown(doc, 1.0),
        stepover: length_input::shown(doc, 5.0),
        clearance: length_input::shown(doc, 15.0),
        retract: length_input::shown(doc, 5.0),
        rpm: String::new(),
        feed: String::new(),
        plunge: String::new(),
    }
}

pub(crate) fn edit_form(app: &SolveApp, program: &Value, setup: &Value, op: &Value) -> OperationForm {
    let doc = &app.session.doc;
    let tools = program["tools"].as_array().cloned().unwrap_or_default();
    let kind = &op["kind"];
    let strategy = STRATEGIES.iter().position(|(s, _)| kind["strategy"] == *s).unwrap_or(0);
    let p = &kind["passes"];
    let len = |v: &Value| length_input::shown(doc, number(v));
    OperationForm {
        setup: text(&setup["id"]).to_string(),
        editing: Some(text(&op["id"]).to_string()),
        name: text(&op["name"]).to_string(),
        tool: tools.iter().position(|t| t["id"] == op["tool"]).unwrap_or(0),
        strategy,
        top: len(&p["top"]),
        bottom: len(&p["bottom"]),
        stepdown: len(&p["stepdown"]),
        stepover: len(&p["stepover"]),
        clearance: len(&p["clearance_height"]),
        retract: len(&p["retract_height"]),
        rpm: format!("{}", number(&op["spindle_rpm"])),
        feed: len(&op["cutting_feed"]),
        plunge: len(&op["plunge_feed"]),
    }
}

/// The parameters an operation form sends, or why it can't.
pub fn operation_params(doc: &solidcraft_engine::doc::Document, program: &Value, f: &OperationForm) -> Result<Value, String> {
    let tool = program["tools"].as_array().and_then(|t| t.get(f.tool)).ok_or_else(|| tr!("ui.cam.no_tools").to_string())?;
    let mm = |v: &String| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let passes = json!({
        "top": mm(&f.top)?, "bottom": mm(&f.bottom)?, "stepdown": mm(&f.stepdown)?, "stepover": mm(&f.stepover)?,
        "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
        "clearance_height": mm(&f.clearance)?, "retract_height": mm(&f.retract)?, "ramp_angle": null, "lead_radius": 0.0
    });
    let strategy = STRATEGIES.get(f.strategy).map_or("face", |(s, _)| s);
    let mut kind = match strategy {
        "contour2d" => json!({"strategy": "contour2d", "edges": [], "passes": passes, "side": "outside"}),
        "pocket2d" => json!({"strategy": "pocket2d", "faces": [], "passes": passes}),
        "drill" => json!({"strategy": "drill", "holes": [], "cycle": {"cycle": "peck", "peck": mm(&f.stepdown)?}}),
        _ => json!({"strategy": "face", "passes": passes}),
    };
    kind["kind"] = json!("three_axis");
    let mut p = serde_json::Map::new();
    match &f.editing {
        Some(id) => p.insert("operation".into(), json!(id)),
        None => p.insert("setup".into(), json!(f.setup)),
    };
    p.insert("tool".into(), tool["id"].clone());
    p.insert("kind".into(), kind);
    if !f.name.trim().is_empty() {
        p.insert("name".into(), json!(f.name.trim()));
    }
    if !f.rpm.trim().is_empty() {
        let rpm: f64 = f.rpm.trim().parse().map_err(|_| tr!("ui.cam.bad_rpm").to_string())?;
        p.insert("spindle_rpm".into(), json!(rpm));
    }
    if !f.feed.trim().is_empty() {
        p.insert("cutting_feed".into(), json!(mm(&f.feed)?));
    }
    if !f.plunge.trim().is_empty() {
        p.insert("plunge_feed".into(), json!(mm(&f.plunge)?));
    }
    Ok(Value::Object(p))
}

/// The operation form. False when it closes.
pub(crate) fn show(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    program: &Value,
    f: &mut OperationForm,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    let tools = program["tools"].as_array().cloned().unwrap_or_default();
    ui_kit::text(
        ui,
        if f.editing.is_some() { tr!("cmd.cam.operation.update") } else { tr!("cmd.cam.operation.create") },
        ui_kit::Text::Heading("cam_op_form"),
    );
    let names: Vec<String> = STRATEGIES.iter().map(|(_, key)| solidcraft_ui_text::tr_by_id(key).to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    ui_kit::choice_row(ui, tr!("ui.cam.strategy"), "cam_strategy", &mut f.strategy, &names);
    let tool_names: Vec<String> = tools.iter().map(|t| tool_line(app, t)).collect();
    let tool_names: Vec<&str> = tool_names.iter().map(String::as_str).collect();
    ui_kit::choice_row(ui, tr!("ui.cam.tool"), "cam_tool", &mut f.tool, &tool_names);
    ui_kit::text_row(ui, tr!("ui.cam.name"), &mut f.name, tr!("ui.cam.name_hint"));
    ui_kit::section(ui, "sc_cam_heights", tr!("ui.cam.heights"), true, |ui| {
        ui_kit::expr_row(ui, tr!("ui.cam.top"), &mut f.top);
        ui_kit::expr_row(ui, tr!("ui.cam.bottom"), &mut f.bottom);
        ui_kit::expr_row(ui, tr!("ui.cam.clearance"), &mut f.clearance);
        ui_kit::expr_row(ui, tr!("ui.cam.retract"), &mut f.retract);
    });
    ui_kit::section(ui, "sc_cam_passes", tr!("ui.cam.passes"), true, |ui| {
        ui_kit::expr_row(ui, tr!("ui.cam.stepdown"), &mut f.stepdown);
        ui_kit::expr_row(ui, tr!("ui.cam.stepover"), &mut f.stepover);
    });
    ui_kit::section(ui, "sc_cam_feeds", tr!("ui.cam.feeds"), true, |ui| {
        ui_kit::text(ui, tr!("ui.cam.feeds_note"), ui_kit::Text::Note("cam_feeds_note"));
        ui_kit::text_row(ui, tr!("ui.cam.rpm"), &mut f.rpm, tr!("ui.cam.from_preset"));
        ui_kit::text_row(ui, tr!("ui.cam.feed"), &mut f.feed, tr!("ui.cam.from_preset"));
        ui_kit::text_row(ui, tr!("ui.cam.plunge"), &mut f.plunge, tr!("ui.cam.from_preset"));
    });
    if STRATEGIES.get(f.strategy).is_some_and(|(s, _)| *s != "face") {
        ui_kit::text(ui, tr!("ui.cam.geometry_coming"), ui_kit::Text::Note("cam_geometry_coming"));
    }
    form_buttons(
        ui,
        || {
            let id = if f.editing.is_some() { "cam.operation.update" } else { "cam.operation.create" };
            operation_params(&app.session.doc, program, f).map(|p| (id, p))
        },
        run,
        error,
    )
}

#[cfg(test)]
#[path = "manufacture_operation_form_tests.rs"]
mod tests;
