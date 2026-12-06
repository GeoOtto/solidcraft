//! The Manufacture window: the design's machining program (`cam.program`) as a tree of setups and
//! their operations, the program's tools, and forms that make and change them through the `cam.*`
//! commands. `ui.start` of `cam.program` (the Manufacture tab's Program button) opens it; every
//! change it makes is a command, so it is undone, saved and scripted like any other.
//!
//! Lengths are typed and shown in the design's unit; feeds in that unit per minute.

use serde_json::{Value, json};
use solidcraft_engine::doc::expr::Kind;

use crate::SolveApp;
use crate::length_input;
use crate::ui_kit;

/// Rows shown before the program list scrolls.
const LIST_ROWS: f32 = 14.0;

/// What is picked in the program tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Setup(String),
    Operation(String),
}

/// The setup form's fields, as typed.
#[derive(Clone, Debug, Default)]
pub struct SetupForm {
    /// The setup being edited; a new one when `None`.
    pub editing: Option<String>,
    pub name: String,
    pub op_number: String,
    pub offset: String,
    pub side: String,
    pub top: String,
    pub bottom: String,
}

#[derive(Clone, Debug)]
pub enum Form {
    Setup(SetupForm),
    Operation(Box<crate::manufacture_operation_form::OperationForm>),
}

/// The open window.
pub struct ManufactureWindow {
    document: String,
    pub pick: Option<Pick>,
    pub form: Option<Form>,
    pub error: Option<String>,
    /// Toolpaths drawn coloured by feed (off until ticked).
    pub feed_colours: bool,
    /// A Generate being made off the window's thread, with its progress and Stop.
    pub(crate) generating: Option<crate::manufacture_generate::Generating>,
    /// How many operations the last Generate's Stop left unmade.
    stopped: usize,
}

impl ManufactureWindow {
    /// Whether the window is on the design `document`.
    pub(crate) fn is_on(&self, document: &str) -> bool {
        self.document == document
    }
}

/// Open the window on the design (or bring it back if it is open).
pub fn open(app: &mut SolveApp) {
    if app.manufacture.as_ref().is_some_and(|w| w.document == app.session.document_id) {
        return;
    }
    app.manufacture = Some(ManufactureWindow {
        document: app.session.document_id.clone(),
        pick: None,
        form: None,
        error: None,
        feed_colours: false,
        generating: None,
        stopped: 0,
    });
}

/// A ribbon button: Program opens the window, New Setup opens it on a new setup's form, Import
/// Tools asks for the file.
pub fn start(app: &mut SolveApp, id: &str) {
    open(app);
    match id {
        "cam.setup.create" => {
            let n = app.session.doc.manufacture.setups.len();
            let form = new_setup_form(app, n);
            if let Some(w) = &mut app.manufacture {
                w.form = Some(Form::Setup(form));
            }
        }
        "cam.tools.import" => import_tools(app),
        _ => {}
    }
}

fn import_tools(app: &mut SolveApp) {
    app.pick_file(tr!("ui.cam.import_tools"), &["json"], |app, path| {
        if let Some(path) = path {
            let result = app.run("cam.tools.import", json!({ "path": path }));
            if let Some(w) = &mut app.manufacture {
                w.error = result.err();
            }
        }
    });
}

fn program(app: &mut SolveApp) -> Value {
    app.session.execute("cam.program", &json!({})).map(|v| v["program"].clone()).unwrap_or(Value::Null)
}

pub(crate) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub(crate) fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}

/// A tool as one line: `T1  Ø10 mm  10 mm 3 flute`.
pub(crate) fn tool_line(app: &SolveApp, t: &Value) -> String {
    format!("T{}  Ø{}  {}", t["number"], length_input::shown(&app.session.doc, number(&t["diameter"])), text(&t["description"]))
}

/// A work offset as the control's code: `G54`, or `G154 P1` for an extended one.
pub(crate) fn offset_text(v: &Value) -> String {
    match (v["number"].as_u64(), v["p"].as_u64()) {
        (_, Some(p)) => format!("G154 P{p}"),
        (Some(n), _) => format!("G{n}"),
        _ => "G54".into(),
    }
}

/// A typed work offset (`54`, `G55`, `G154 P3`, `P3`) in the CAM model's form, or `None`.
pub(crate) fn parse_offset(text: &str) -> Option<Value> {
    let t = text.trim().to_ascii_uppercase().replace(' ', "");
    let t = t.strip_prefix("G154").unwrap_or(&t);
    if let Some(p) = t.strip_prefix('P') {
        let p: u8 = p.parse().ok()?;
        return (1..=99).contains(&p).then(|| json!({"kind": "extended", "p": p}));
    }
    let n: u8 = t.strip_prefix('G').unwrap_or(t).parse().ok()?;
    (54..=59).contains(&n).then(|| json!({"kind": "standard", "number": n}))
}

fn setup_line(s: &Value) -> String {
    let ops = s["operations"].as_array().map_or(0, Vec::len);
    let offset = offset_text(&s["wcs"]["offset"]);
    tr!("ui.cam.setup_line", name = text(&s["name"]), offset = &offset, count = &ops.to_string()).to_string()
}

fn operation_line(program: &Value, op: &Value) -> String {
    let tool = program["tools"].as_array().and_then(|tools| tools.iter().find(|t| t["id"] == op["tool"]));
    let number = tool.map_or_else(|| "?".to_string(), |t| t["number"].to_string());
    tr!("ui.cam.operation_line", name = text(&op["name"]), tool = &number).to_string()
}

/// Every operation of the program with the setup holding it.
fn operations(program: &Value) -> impl Iterator<Item = (&Value, &Value)> {
    program["setups"].as_array().into_iter().flatten().flat_map(|s| s["operations"].as_array().into_iter().flatten().map(move |o| (s, o)))
}

fn new_setup_form(app: &SolveApp, n: usize) -> SetupForm {
    let doc = &app.session.doc;
    SetupForm {
        editing: None,
        name: String::new(),
        op_number: if n == 0 { "10".into() } else { format!("{}", (n + 1) * 10) },
        offset: "G54".into(),
        side: length_input::shown(doc, 0.0),
        top: length_input::shown(doc, 0.0),
        bottom: length_input::shown(doc, 0.0),
    }
}

/// Stock growth fields start blank, which keeps the setup's stock as it is.
fn edit_setup_form(s: &Value) -> SetupForm {
    SetupForm {
        editing: Some(text(&s["id"]).to_string()),
        name: text(&s["name"]).to_string(),
        op_number: s["op_number"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
        offset: offset_text(&s["wcs"]["offset"]),
        side: String::new(),
        top: String::new(),
        bottom: String::new(),
    }
}

/// The parameters a setup form sends, or why it can't.
pub fn setup_params(doc: &solidcraft_engine::doc::Document, f: &SetupForm) -> Result<Value, String> {
    let mut p = serde_json::Map::new();
    if let Some(id) = &f.editing {
        p.insert("setup".into(), json!(id));
    }
    if !f.name.trim().is_empty() {
        p.insert("name".into(), json!(f.name.trim()));
    }
    if !f.op_number.trim().is_empty() || f.editing.is_some() {
        let op: u32 =
            if f.op_number.trim().is_empty() { 0 } else { f.op_number.trim().parse().map_err(|_| tr!("ui.cam.bad_op_number").to_string())? };
        p.insert("op_number".into(), json!(op));
    }
    let offset = parse_offset(&f.offset).ok_or_else(|| tr!("ui.cam.bad_offset").to_string())?;
    p.insert("wcs".into(), json!({ "offset": offset }));
    let growth = [&f.side, &f.top, &f.bottom];
    if growth.iter().any(|v| !v.trim().is_empty()) {
        let mm = |v: &String| if v.trim().is_empty() { Ok(0.0) } else { length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string()) };
        p.insert("stock_around".into(), json!({ "side": mm(&f.side)?, "top": mm(&f.top)?, "bottom": mm(&f.bottom)? }));
    }
    Ok(Value::Object(p))
}

/// Draw the window when it is open. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut w) = app.manufacture.take() else { return };
    if w.document != app.session.document_id {
        app.manufacture = Some(w);
        return;
    }
    if let Some((params, result, stopped)) = crate::manufacture_generate::tick(&mut w.generating) {
        crate::manufacture_toolpath_view::note_generate(ctx, &params, &result);
        w.stopped = stopped.len();
        w.error = result.err();
    }
    let program = program(app);
    // A pick the program no longer has (undone, deleted) is dropped.
    let known =
        |id: &str| program["setups"].as_array().into_iter().flatten().any(|s| s["id"] == id) || operations(&program).any(|(_, o)| o["id"] == id);
    if let Some(Pick::Setup(id) | Pick::Operation(id)) = &w.pick
        && !known(id)
    {
        w.pick = None;
    }
    let title = tr!("ui.cam.window_title").to_string();
    let mut run: Option<(&'static str, Value)> = None;
    let mut import = false;
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_manufacture"), "list", &title)
        .fields()
        .keep_open_on_escape()
        .actions("", tr!("ui.close"), None)
        .show(ctx, true, |ui| {
            if let Some(e) = &w.error {
                ui_kit::text(ui, e, ui_kit::Text::Error("cam_error"));
            }
            match w.form.take() {
                Some(Form::Setup(mut f)) => w.form = setup_form(app, ui, &mut f, &mut run, &mut w.error).then_some(Form::Setup(f)),
                Some(Form::Operation(mut f)) => {
                    w.form = crate::manufacture_operation_form::show(app, ui, &program, &mut f, &mut run, &mut w.error).then_some(Form::Operation(f))
                }
                None => program_view(app, ui, &program, &mut w, &mut run, &mut import),
            }
        });
    // Generate is made off the window's thread (where a thread can start): its answer is taken up
    // by `tick` above once made.
    let result = match run {
        Some((id, params)) if id == crate::manufacture_toolpath_view::GENERATE_COMMAND => {
            w.stopped = 0;
            match crate::manufacture_generate::start(app, ctx, params.clone()) {
                crate::manufacture_generate::Started::Working(job) => {
                    w.generating = Some(job);
                    w.error = None;
                    None
                }
                crate::manufacture_generate::Started::Done(result) => {
                    crate::manufacture_toolpath_view::note_generate(ctx, &params, &result);
                    Some(result)
                }
            }
        }
        Some((id, params)) => Some(app.run(id, params)),
        None => None,
    };
    if let Some(result) = result {
        match result {
            Ok(v) => {
                w.error = None;
                w.form = None;
                if let Some(op) = v["operation"].as_str() {
                    w.pick = Some(Pick::Operation(op.to_string()));
                } else if let Some(setup) = v["setup"].as_str() {
                    w.pick = Some(Pick::Setup(setup.to_string()));
                }
            }
            Err(e) => w.error = Some(e),
        }
    }
    if closed || action != ui_kit::Action::None {
        return;
    }
    app.manufacture = Some(w);
    if import {
        import_tools(app);
    }
}

/// One clickable row of the tree.
fn tree_row(ui: &mut egui::Ui, key: &str, label: &str, picked: bool, dim: bool, indent: f32) -> bool {
    let style = if picked {
        ui_kit::Text::SelectedNameCell
    } else if dim {
        ui_kit::Text::Hint(key)
    } else {
        ui_kit::Text::NameCell(false)
    };
    let response = ui.horizontal(|ui| {
        ui.add_space(indent);
        ui_kit::text(ui, label, style)
    });
    let rect = response.response.rect.with_max_x(ui.max_rect().right());
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}"), rect.center());
    ui.interact(rect, ui.scope_id().with(key), egui::Sense::click()).clicked()
}

fn program_view(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    program: &Value,
    w: &mut ManufactureWindow,
    run: &mut Option<(&'static str, Value)>,
    import: &mut bool,
) {
    let setups = program["setups"].as_array().cloned().unwrap_or_default();
    let tools = program["tools"].as_array().cloned().unwrap_or_default();
    let indent = ui_kit::row_height();
    if setups.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.empty"), ui_kit::Text::Note("cam_empty"));
    }
    egui::ScrollArea::vertical().id_salt("cam_program").max_height(ui_kit::row_height() * LIST_ROWS).show(ui, |ui| {
        for s in &setups {
            let id = text(&s["id"]).to_string();
            let picked = w.pick == Some(Pick::Setup(id.clone()));
            if tree_row(ui, &id, &setup_line(s), picked, false, 0.0) {
                w.pick = Some(Pick::Setup(id.clone()));
            }
            for op in s["operations"].as_array().into_iter().flatten() {
                let oid = text(&op["id"]).to_string();
                let picked = w.pick == Some(Pick::Operation(oid.clone()));
                if tree_row(ui, &oid, &operation_line(program, op), picked, op["suppressed"] == true, indent) {
                    w.pick = Some(Pick::Operation(oid.clone()));
                }
                if let Some(state) = w.generating.as_ref().and_then(|job| job.row(&oid)) {
                    let line = match state {
                        Some(done) => tr!("ui.cam.generating_row", percent = &crate::manufacture_generate::percent(done)).to_string(),
                        None => tr!("ui.cam.generate_waiting").to_string(),
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(indent * 2.0);
                        ui_kit::text(ui, &line, ui_kit::Text::Note(&format!("cam_generating_{oid}")));
                    });
                } else if crate::manufacture_toolpath_view::has_badge(app, ui.ctx(), &oid) {
                    ui.horizontal(|ui| {
                        ui.add_space(indent * 2.0);
                        if crate::manufacture_toolpath_view::operation_badge(app, ui, &oid) {
                            w.pick = Some(Pick::Operation(oid.clone()));
                        }
                    });
                }
            }
        }
    });
    let picked_operation = match &w.pick {
        Some(Pick::Operation(id)) => Some(id.clone()),
        _ => None,
    };
    if let Some(op) = &picked_operation {
        crate::manufacture_toolpath_view::findings_list(app, ui, op);
    }
    crate::manufacture_toolpath_view::set_picked(ui.ctx(), picked_operation);
    // The setup a new operation goes in: the picked one, or the picked operation's.
    let target = match &w.pick {
        Some(Pick::Setup(id)) => Some(id.clone()),
        Some(Pick::Operation(id)) => operations(program).find(|(_, o)| o["id"] == id.as_str()).map(|(s, _)| text(&s["id"]).to_string()),
        None => setups.last().map(|s| text(&s["id"]).to_string()),
    };
    ui.horizontal_wrapped(|ui| {
        if ui_kit::icon_label_button(ui, tr!("cmd.cam.setup.create"), "new", true, false).clicked() {
            w.form = Some(Form::Setup(new_setup_form(app, setups.len())));
        }
        let can_add = target.is_some() && !tools.is_empty();
        let add = ui_kit::icon_label_button(ui, tr!("cmd.cam.operation.create"), "new", can_add, false);
        let add = if can_add {
            add
        } else {
            use ui_kit::BackingTooltipExt as _;
            add.backing_on_hover_text(if tools.is_empty() { tr!("ui.cam.no_tools") } else { tr!("ui.cam.no_setup") })
        };
        if add.clicked()
            && let Some(setup) = &target
        {
            let form = crate::manufacture_operation_form::OperationForm::new(
                &app.session.doc,
                program,
                setup,
                crate::manufacture_operation_form::StrategyChoice::Face,
            );
            w.form = Some(Form::Operation(Box::new(form)));
        }
        match w.pick.clone() {
            Some(Pick::Setup(id)) => {
                if ui_kit::icon_label_button(ui, tr!("ui.cam.edit"), "edit", true, false).clicked()
                    && let Some(s) = setups.iter().find(|s| s["id"] == id.as_str())
                {
                    w.form = Some(Form::Setup(edit_setup_form(s)));
                }
                if ui_kit::icon_label_button(ui, tr!("ui.cam.delete"), "delete", true, true).clicked() {
                    *run = Some(("cam.setup.delete", json!({ "setup": id })));
                }
            }
            Some(Pick::Operation(id)) => {
                let found = operations(program).find(|(_, o)| o["id"] == id.as_str()).map(|(s, o)| (s.clone(), o.clone()));
                if let Some((s, o)) = found {
                    if ui_kit::icon_label_button(ui, tr!("ui.cam.edit"), "edit", true, false).clicked() {
                        w.form = crate::manufacture_operation_form::OperationForm::edit(&app.session.doc, program, &id)
                            .map(|f| Form::Operation(Box::new(f)));
                    }
                    let suppressed = o["suppressed"] == true;
                    let label = if suppressed { tr!("ui.cam.unsuppress") } else { tr!("ui.cam.suppress") };
                    if ui_kit::icon_label_button(ui, label, "hide", true, false).clicked() {
                        *run = Some(("cam.operation.update", json!({ "operation": id, "suppressed": !suppressed })));
                    }
                    let ops: Vec<&str> = s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()).collect();
                    let at = ops.iter().position(|o| *o == id).unwrap_or(0);
                    if ui_kit::icon_label_button(ui, ui_kit::MOVE_UP, "", at > 0, false).clicked() {
                        *run = Some(("cam.operation.move", json!({ "operation": id, "before": ops[at.saturating_sub(1)] })));
                    }
                    if ui_kit::icon_label_button(ui, ui_kit::MOVE_DOWN, "", at + 1 < ops.len(), false).clicked() {
                        let params = match ops.get(at + 2) {
                            Some(after) => json!({ "operation": id, "before": after }),
                            None => json!({ "operation": id }),
                        };
                        *run = Some(("cam.operation.move", params));
                    }
                    if ui_kit::icon_label_button(ui, tr!("ui.cam.delete"), "delete", true, true).clicked() {
                        *run = Some(("cam.operation.delete", json!({ "operation": id })));
                    }
                }
            }
            None => {}
        }
        // Generate the picked operation, or every operation of the picked (or last) setup.
        // An operation brings the rest roughing after it, which starts from what it leaves.
        let generate = match &w.pick {
            Some(Pick::Operation(id)) => Some(json!({ "operation": id, "dependents": true })),
            _ => target.as_ref().map(|setup| json!({ "setup": setup })),
        };
        let idle = w.generating.is_none();
        if ui_kit::icon_label_button(ui, tr!("ui.cam.generate"), "play", generate.is_some() && idle, false).clicked()
            && let Some(params) = generate
        {
            *run = Some((crate::manufacture_toolpath_view::GENERATE_COMMAND, params));
        }
        if let Some(job) = &w.generating {
            let stop = crate::ui_kit::button(ui, tr!("ui.cam.stop_generate"), crate::ui_kit::Button::Enabled(!job.stopping()));
            crate::scenario::publish_target("cam:generate-stop", stop.rect);
            if stop.clicked() {
                job.stop();
            }
        }
        let shown = crate::manufacture_toolpath_view::shown(ui.ctx());
        let label = if shown { tr!("ui.cam.hide_toolpaths") } else { tr!("ui.cam.show_toolpaths") };
        if ui_kit::icon_label_button(ui, label, "hide", true, false).clicked() {
            crate::manufacture_toolpath_view::set_shown(ui.ctx(), !shown);
        }
        ui_kit::checkbox(ui, tr!("ui.cam.colour_by_feed"), &mut w.feed_colours);
    });
    if let Some(job) = &w.generating {
        if let Some((op, at, count, done)) = job.now() {
            let name = operations(program).find(|(_, o)| o["id"] == op).map_or(op.to_string(), |(_, o)| text(&o["name"]).to_string());
            let line = tr!(
                "ui.cam.generating",
                operation = &name,
                at = &at.to_string(),
                count = &count.to_string(),
                percent = &crate::manufacture_generate::percent(done)
            );
            ui_kit::text(ui, &line, ui_kit::Text::Note("cam_generating"));
        }
    } else if w.stopped > 0 {
        ui_kit::text(ui, &tr!("ui.cam.generate_stopped", count = &w.stopped.to_string()), ui_kit::Text::Note("cam_generate_stopped"));
    }
    ui_kit::section(ui, "sc_cam_tools", tr!("ui.cam.tools"), true, |ui| {
        if tools.is_empty() {
            ui_kit::text(ui, tr!("ui.cam.no_tools"), ui_kit::Text::Note("cam_no_tools"));
        }
        egui::ScrollArea::vertical().id_salt("cam_tools").max_height(ui_kit::row_height() * 6.0).show(ui, |ui| {
            for t in &tools {
                ui_kit::text(ui, &tool_line(app, t), ui_kit::Text::Cell);
            }
        });
        if ui_kit::icon_label_button(ui, tr!("ui.cam.import_tools"), "import", true, false).clicked() {
            *import = true;
        }
    });
    ui_kit::text(ui, tr!("ui.cam.toolpaths_coming"), ui_kit::Text::Note("cam_toolpaths_coming"));
}

/// The setup form. False when it closes (Cancel, or OK sent its command).
fn setup_form(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, run: &mut Option<(&'static str, Value)>, error: &mut Option<String>) -> bool {
    ui_kit::text(
        ui,
        if f.editing.is_some() { tr!("cmd.cam.setup.update") } else { tr!("cmd.cam.setup.create") },
        ui_kit::Text::Heading("cam_setup_form"),
    );
    ui_kit::text_row(ui, tr!("ui.cam.name"), &mut f.name, tr!("ui.cam.name_hint"));
    ui_kit::text_row(ui, tr!("ui.cam.op_number"), &mut f.op_number, "");
    ui_kit::text_row(ui, tr!("ui.cam.work_offset"), &mut f.offset, "");
    ui_kit::text(ui, tr!("ui.cam.stock_note"), ui_kit::Text::Note("cam_stock_note"));
    ui_kit::expr_row(ui, tr!("ui.cam.stock_side"), &mut f.side);
    ui_kit::expr_row(ui, tr!("ui.cam.stock_top"), &mut f.top);
    ui_kit::expr_row(ui, tr!("ui.cam.stock_bottom"), &mut f.bottom);
    form_buttons(
        ui,
        || {
            let id = if f.editing.is_some() { "cam.setup.update" } else { "cam.setup.create" };
            setup_params(&app.session.doc, f).map(|p| (id, p))
        },
        run,
        error,
    )
}

/// OK and Cancel under a form. False when the form closes; OK leaves the command in `run`, and
/// an unusable value stays in the form with its reason.
pub(crate) fn form_buttons(
    ui: &mut egui::Ui,
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    let mut open = true;
    ui.horizontal(|ui| {
        if ui_kit::icon_label_button(ui, tr!("ui.cam.save"), "check", true, false).clicked() {
            match params() {
                Ok(call) => *run = Some(call),
                Err(e) => *error = Some(e),
            }
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.cancel"), "close", true, false).clicked() {
            open = false;
            *error = None;
        }
    });
    // The form stays until its command succeeds (`show` clears it then), so a refusal keeps
    // what was typed.
    open
}

#[cfg(test)]
#[path = "manufacture_window_tests.rs"]
mod tests;
