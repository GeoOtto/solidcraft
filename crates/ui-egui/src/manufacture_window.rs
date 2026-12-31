//! The Manufacture panel: the design's machining program (`cam.program`) as a tree of setups and
//! their operations, docked on the left like the Browser, and the setup and operation forms, which
//! open as a card at the right of the viewport like every command dialog. Entering the MANUFACTURE
//! tab, or its Program button, opens the panel; every change is a command, so it is undone, saved
//! and scripted like any other.
//!
//! Lengths are typed and shown in the shop's unit (Preferences), whatever the model's; feeds in
//! that unit per minute.

use serde_json::{Value, json};

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_setup::PickFor;
use crate::ui_kit;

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
    /// Whether the shop's speeds and feeds can be read on Save.
    pub(crate) shop_reach: crate::manufacture_shop_feeds::Reach,
    pub name: String,
    pub op_number: String,
    pub offset: String,
    /// Where the work offset sits on the machine, "X Y Z" in the shop's unit; blank when not
    /// known (the travel check then gives the window it must sit in).
    pub offset_place: String,
    /// `offset_place` as the form opened, so an unchanged row sends nothing (the shown text is
    /// rounded, the saved value is not).
    pub offset_place_was: String,
    /// The part bodies, which way the part sits, and where zero is.
    pub place: crate::manufacture_setup::Placement,
    pub stock: crate::manufacture_stock::StockFields,
    /// The fixtures that hold the stock (the Fixture section).
    pub workholding: crate::manufacture_workholding::WorkholdingFields,
    /// The setup's stock was sized around the part, so Update Stock can size it again.
    pub refit: bool,
    /// The machine a setup is made on (its template's, else the last setup's, else the program's or
    /// the shop's first); `Some("")` for none. `None` until the Machine row has shown: the engine
    /// then picks the same default.
    pub machine: Option<String>,
    /// The Machine row's choices, `(id, name)`: the program's machines, then the shop's.
    pub machines: Vec<(String, String)>,
    /// A new setup's Template row.
    pub template: crate::manufacture_templates::TemplateChoice,
    /// The work material: picked from the shop's materials file, or typed.
    pub material: crate::manufacture_material::MaterialFields,
    /// What the view draws for the form now: the parameters it was made from, and the setup they
    /// make (`None` when the engine refuses them).
    pub preview: Option<(Value, Option<solidcraft_engine::cmd::manufacture_pick::Preview>)>,
    /// What the engine makes of the zero picks as they stand: the setup parameters and picks it
    /// read, and its reading (`None` when the parameters make no setup).
    pub zero_read: Option<(Value, Vec<Value>, Option<solidcraft_engine::cmd::manufacture_zero::ZeroRead>)>,
    /// Whether the edited setup's zero still holds on its picks, by the design it was checked on
    /// (session, revision, setup): checked again only when one of them changes, never each frame.
    pub zero_moved: Option<((u64, u64, String), Option<String>)>,
}

#[derive(Clone, Debug)]
pub enum Form {
    Setup(Box<SetupForm>),
    Operation(Box<crate::manufacture_operation_form::OperationForm>),
    SaveTemplate(Box<crate::manufacture_templates::SaveTemplateForm>),
    /// The fixture library: its list, and one fixture being edited.
    Fixtures(Box<crate::manufacture_fixture_library::LibraryForm>),
    /// A Manual NC entry: a stop, dwell, note, typed lines or tool break check (plan "Manual NC
    /// finish").
    Manual(Box<crate::manufacture_manual_form::ManualForm>),
    /// An NC program: its name, number, machine, folder and toolpaths.
    Program(Box<crate::manufacture_nc_program::ProgramForm>),
}

/// The open window.
pub struct ManufactureWindow {
    document: String,
    pub pick: Option<Pick>,
    pub form: Option<Form>,
    /// The NC program picked in the list; its setup is then the [`Self::pick`].
    pub(crate) nc: Option<String>,
    /// The NC program form was pressed: what its program posts as, and whether it is posted once
    /// it is saved.
    pub(crate) nc_pressed: Option<(usize, bool)>,
    pub error: Option<String>,
    /// Something the last command did that is worth knowing; nothing failed.
    pub(crate) note: Option<String>,
    /// Toolpaths drawn coloured by feed (off until ticked).
    pub feed_colours: bool,
    /// The Generates asked from a menu, for the work list in the next frame.
    pub(crate) asked: Vec<Value>,
    /// The open operation form's toolpath, made while it is open.
    pub(crate) live: crate::manufacture_live::Live,
    /// Toolpaths made again after an edit to the design ("Live toolpath updates"; on unless
    /// switched off).
    pub live_on: bool,
    /// When the saved operations were last made again live.
    pub(crate) live_saved: crate::manufacture_live::Saved,
    /// The fixture library's files, read beside the window.
    pub(crate) fixture_files: crate::manufacture_fixture_read::FixtureFiles,
    /// The toolpaths kept in the job file, being taken in hand.
    pub(crate) saved_toolpaths: crate::manufacture_saved_toolpaths::Taking,
    /// The look at whether the posted programs are still what the design makes.
    pub(crate) posted_looks: crate::manufacture_out_of_date::Looks,
    /// More operations picked with Ctrl+click or Shift+click, besides `pick`; dragged together.
    pub also: Vec<String>,
    /// The operations being dragged in the tree, in the program's order (George, 2026-12-07:
    /// "moving an operation up in the setup should just be dragging").
    pub drag: Option<Vec<String>>,
    /// The drag that picks several operations in the tree, while the button is held (George,
    /// 2026-12-23: "i cant drag select toolpaths").
    pub(crate) sweep: Option<Sweep>,
    /// Setups folded shut in the tree, their operations hidden (George, 2026-12-09).
    pub folded: Vec<String>,
    /// Whether `form` was opened since it was last drawn: it then starts at its top.
    opened: bool,
}

/// A drag over the tree that picks every operation it crosses.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sweep {
    /// Where it started, from the tree's top left corner, so the tree can scroll under it.
    from: egui::Vec2,
    /// What was picked before it: added to with Ctrl or Shift held, and put back by Esc.
    before: (Option<Pick>, Vec<String>),
    adding: bool,
}

impl ManufactureWindow {
    /// Whether the window is on the design `document`.
    pub(crate) fn is_on(&self, document: &str) -> bool {
        self.document == document
    }

    /// Open `form`. What was said before it opened (no tools yet, no setup) is not about it.
    fn open_form(&mut self, form: Form) {
        self.error = None;
        self.form = Some(form);
        self.opened = true;
    }
}

/// The unit Manufacture reads and shows lengths in: the shop's (Preferences, units for new
/// designs), not the model's, so a metric customer model is still programmed in inches. A unit
/// typed with a value ("6 mm") still counts.
pub(crate) fn shop_unit(app: &SolveApp) -> String {
    app.preferences.default_units.clone()
}

/// Run `f` with every length field in [`shop_unit`]. Each Manufacture surface (the panel, the
/// form card, the tools window, the toolpath readouts) draws inside this.
pub(crate) fn in_shop_unit<R>(app: &mut SolveApp, f: impl FnOnce(&mut SolveApp) -> R) -> R {
    let unit = shop_unit(app);
    length_input::with_unit(&unit, || f(app))
}

/// Whether a drag in the view is moving something of the open form: an engraving's text, a saw
/// cut's plane, a fixture on the table or a height. The drag is that thing's alone, so the view
/// draws no selection box for it.
pub(crate) fn dragging_in_view(app: &SolveApp) -> bool {
    let of_form = match app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Operation(f)) => f.drag_grab.is_some(),
        Some(Form::Setup(f)) => f.stock.drag.is_some() || f.workholding.table_drag.is_some(),
        _ => false,
    };
    of_form || crate::manufacture_height_view::dragging()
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
        note: None,
        feed_colours: false,
        sweep: None,
        opened: false,
        live: crate::manufacture_live::Live::default(),
        live_on: app.preferences.cam_live_toolpaths,
        live_saved: crate::manufacture_live::Saved::default(),
        fixture_files: Default::default(),
        saved_toolpaths: Default::default(),
        posted_looks: Default::default(),
        nc: None,
        nc_pressed: None,
        also: Vec::new(),
        drag: None,
        folded: Vec::new(),
        asked: Vec::new(),
    });
}

/// Asks the MANUFACTURE window (opened when there is none for this design) to make `params`'
/// Generate on its worker (with its progress and Stop), after any being made. `false` only when no
/// window could be had: the caller then runs it itself.
pub(crate) fn queue_generate(app: &mut SolveApp, params: &Value) -> bool {
    // With no window for this design yet (another design's, or none), it is opened first: the
    // generate is still made on its worker.
    open(app);
    let document = app.session.document_id.clone();
    match app.manufacture.as_mut().filter(|w| w.document == document) {
        Some(w) => {
            w.asked.push(params.clone());
            true
        }
        None => false,
    }
}

/// A ribbon button: Program shows or hides the setups and operations panel, New Setup opens it on
/// a new setup's form, Import Tools asks for the file.
pub fn start(app: &mut SolveApp, id: &str) {
    in_shop_unit(app, |app| start_in_unit(app, id))
}

fn start_in_unit(app: &mut SolveApp, id: &str) {
    // Program shows and hides the setups and operations panel, as the Browser's button does: with
    // the panel already open it used to do nothing (George, 2026-12-07).
    if id == "cam.program" && panel_available(app) {
        set_panel_visible(app, false);
        return;
    }
    open(app);
    match id {
        "cam.setup.create" | "cam.setup.from_template" => {
            let p = program(app);
            let shop = shop_defaults(app);
            let op_number = new_op_number(app, shop.as_ref());
            let mut form = SetupForm { op_number, ..new_setup_form(app, &p).seeded(&app.session.doc, shop) };
            if id == "cam.setup.from_template" {
                form.template = crate::manufacture_templates::TemplateChoice::starting(crate::manufacture_templates::Start::First);
            }
            if let Some(w) = &mut app.manufacture {
                w.open_form(Form::Setup(Box::new(form)));
            }
        }
        // A Manual NC entry goes right after the picked operation (plan "Manual NC finish").
        "cam.operation.manual_nc" => {
            let p = program(app);
            let form = new_manual_form(app, &p);
            if let Some(w) = &mut app.manufacture {
                match form {
                    Ok(f) => w.open_form(Form::Manual(Box::new(f))),
                    Err(e) => w.error = Some(e),
                }
            }
        }
        _ if id == "cam.operation.create" || operation_type(id).is_some() => {
            let p = program(app);
            let form = new_operation_form(app, &p, operation_type(id));
            if let Some(w) = &mut app.manufacture {
                match form {
                    Ok(f) => w.open_form(Form::Operation(Box::new(f))),
                    Err(e) => w.error = Some(e),
                }
            }
        }
        "cam.tools.import" => import_tools(app),
        "cam.fixtures.library" => {
            if let Some(w) = &mut app.manufacture {
                w.form = Some(Form::Fixtures(Box::default()));
            }
        }
        _ => {}
    }
}

/// The operation type a ribbon command starts (`cam.operation.face`, ...): its form opens on that
/// type, which can still be changed in the form.
pub(crate) fn operation_type(id: &str) -> Option<crate::manufacture_operation_form::StrategyChoice> {
    use crate::manufacture_operation_form::StrategyChoice as S;
    Some(match id {
        "cam.operation.face" => S::Face,
        "cam.operation.contour" => S::Contour,
        "cam.operation.pocket" => S::Pocket,
        "cam.operation.slot" => S::Slot,
        "cam.operation.chamfer" => S::Chamfer,
        "cam.operation.drill" => S::Drill,
        "cam.operation.engrave" => S::Engrave,
        _ => return None,
    })
}

/// A new operation's form from the ribbon: in the picked setup (or the picked operation's, or the
/// last one), of `strategy` (Face when `None`). The reason when there is no setup or no tool yet.
pub(crate) fn new_operation_form(
    app: &mut SolveApp,
    program: &Value,
    strategy: Option<crate::manufacture_operation_form::StrategyChoice>,
) -> Result<crate::manufacture_operation_form::OperationForm, String> {
    let setups = program["setups"].as_array().cloned().unwrap_or_default();
    let pick = app.manufacture.as_ref().and_then(|w| w.pick.clone());
    let target = match &pick {
        Some(Pick::Setup(id)) => Some(id.clone()),
        Some(Pick::Operation(id)) => operations(program).find(|(_, o)| o["id"] == id.as_str()).map(|(s, _)| text(&s["id"]).to_string()),
        None => None,
    }
    .or_else(|| setups.last().map(|s| text(&s["id"]).to_string()))
    .ok_or_else(|| tr!("ui.cam.no_setup").to_string())?;
    if program["tools"].as_array().is_none_or(Vec::is_empty) {
        return Err(tr!("ui.cam.no_tools").to_string());
    }
    let shop = shop_defaults(app);
    let start = strategy.unwrap_or(crate::manufacture_operation_form::StrategyChoice::Face);
    let form = crate::manufacture_operation_form::OperationForm::new(&app.session.doc, program, &target, start);
    let mut form = form.seeded(&app.session.doc, program, shop);
    if strategy.is_none() {
        form.choosing = crate::manufacture_operation_layout::Choosing::First;
    }
    Ok(form)
}

/// A new Manual NC entry's form: right after the picked operation, or at the end of the picked
/// setup (or the last one). Why not when there is no setup yet.
pub(crate) fn new_manual_form(app: &SolveApp, program: &Value) -> Result<crate::manufacture_manual_form::ManualForm, String> {
    let pick = app.manufacture.as_ref().and_then(|w| w.pick.clone());
    let (setup, after) = match &pick {
        Some(Pick::Setup(id)) => (Some(id.clone()), None),
        Some(Pick::Operation(id)) => {
            (operations(program).find(|(_, o)| o["id"] == id.as_str()).map(|(s, _)| text(&s["id"]).to_string()), Some(id.clone()))
        }
        None => (None, None),
    };
    let setup = setup
        .or_else(|| program["setups"].as_array().and_then(|s| s.last()).map(|s| text(&s["id"]).to_string()))
        .ok_or_else(|| tr!("ui.cam.no_setup").to_string())?;
    Ok(crate::manufacture_manual_form::ManualForm::new(&app.session.doc, program, &setup, after.as_deref()))
}

/// How long a read of the shop's file serves the forms before it is read again: the file sits on
/// the shared drive, which can be slow to answer on the window thread (Bench Ben, #459).
const SHOP_DEFAULTS_FRESH: std::time::Duration = std::time::Duration::from_secs(60);

type ShopRead = (String, web_time::Instant, Option<solidcraft_cam_library::shop_defaults::ShopDefaults>);

thread_local! {
    /// The last read of the shop's file: the folder, when, and what it gave.
    static SHOP_DEFAULTS: std::cell::RefCell<Option<ShopRead>> = const { std::cell::RefCell::new(None) };
}

/// Forget the last read of the shop's file, so the next form reads it again (after a save on
/// Preferences > Manufacture).
pub(crate) fn forget_shop_defaults() {
    SHOP_DEFAULTS.with(|c| *c.borrow_mut() = None);
}

/// The shop's starting values for a new operation or setup (`shop-defaults.json` in the tool
/// library folder), read at most once a minute for the same folder; `None` when there is no
/// folder, no file, or a file that can't be read (the forms' built-in values are then the same
/// numbers).
pub(crate) fn shop_defaults(app: &mut SolveApp) -> Option<solidcraft_cam_library::shop_defaults::ShopDefaults> {
    let folder = app.preferences.cam_tool_library.trim().to_string();
    if folder.is_empty() {
        return None;
    }
    let cached = SHOP_DEFAULTS
        .with(|c| c.borrow().as_ref().filter(|(f, at, _)| *f == folder && at.elapsed() < SHOP_DEFAULTS_FRESH).map(|(_, _, d)| d.clone()));
    if let Some(d) = cached {
        return d;
    }
    let read = (|| {
        let answer = app.session.execute("cam.shop_defaults", &json!({ "folder": folder })).ok()?;
        let broken = answer["bad"].as_array().is_some_and(|b| b.iter().any(|x| x["field"] == "file"));
        if answer["found"] != true || broken {
            return None;
        }
        serde_json::from_value(answer["defaults"].clone()).ok()
    })();
    SHOP_DEFAULTS.with(|c| *c.borrow_mut() = Some((folder, web_time::Instant::now(), read.clone())));
    read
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

/// A setup's row in the tree: its name, work offset, operations and the machine it runs on.
fn setup_line(program: &Value, s: &Value) -> String {
    let ops = s["operations"].as_array().map_or(0, Vec::len);
    let offset = offset_text(&s["wcs"]["offset"]);
    let line = tr!("ui.cam.setup_line", name = text(&s["name"]), offset = &offset, count = &ops.to_string()).to_string();
    match machine_name(program, &s["machine"]) {
        Some(m) => format!("{line} · {m}"),
        None => line,
    }
}

/// The name of machine `id` in the program, else the id itself; `None` for no machine.
fn machine_name(program: &Value, id: &Value) -> Option<String> {
    let id = id.as_str().filter(|m| !m.is_empty())?;
    let named = program["machines"].as_array().into_iter().flatten().find(|m| m["id"] == id).and_then(|m| m["name"].as_str());
    Some(named.unwrap_or(id).to_string())
}

/// The Machine row's choices, read once. A new setup with no machine yet starts on the one the
/// engine would give it: the last setup's, else the program's first. A program with no machine
/// leaves it unset, and Save asks for a pick (never a silent default: the integrator, 2026-12-06).
fn load_machines(app: &mut SolveApp, f: &mut SetupForm) {
    if !f.machines.is_empty() {
        return;
    }
    if let Ok(answer) = app.session.execute("cam.machines.shop", &json!({})) {
        f.machines = answer["machines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["id"].as_str()?.to_string();
                Some((id.clone(), m["name"].as_str().unwrap_or(&id).to_string()))
            })
            .collect();
    }
    if f.machine.is_none() && f.editing.is_none() {
        let m = &app.session.doc.manufacture;
        f.machine = m.setups.iter().rev().find_map(|x| x.machine.clone()).or_else(|| m.machines.first().map(|x| x.id.clone()));
    }
}

/// The Machine row: the program's machines, then the shop's (picking one of those adds it to the
/// program on Save), then No machine. A new setup shows the machine it will get, or "Pick a
/// machine" when there is none to start from.
fn machine_row(ui: &mut egui::Ui, f: &mut SetupForm) {
    if f.machines.is_empty() {
        return;
    }
    // A machine the list lacks (a file from elsewhere) still shows.
    let current = f.machine.clone().unwrap_or_default();
    if !current.is_empty() && !f.machines.iter().any(|(id, _)| *id == current) {
        f.machines.push((current.clone(), current.clone()));
    }
    let asking = f.machine.is_none();
    let mut names: Vec<String> = Vec::new();
    if asking {
        names.push(tr!("ui.cam.machine_pick").to_string());
    }
    names.extend(f.machines.iter().map(|(_, name)| name.clone()));
    names.push(tr!("ui.cam.machine_none").to_string());
    let skip = usize::from(asking);
    let mut pick = if asking { 0 } else { skip + f.machines.iter().position(|(id, _)| *id == current).unwrap_or(f.machines.len()) };
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machine_tip"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.machine"), "cam_setup_machine", &mut pick, &names);
    });
    if asking {
        ui_kit::text(ui, tr!("ui.cam.machine_pick_note"), ui_kit::Text::Note("cam_machine_pick_note"));
    }
    if !(asking && pick == 0) {
        f.machine = Some(f.machines.get(pick.saturating_sub(skip)).map(|(id, _)| id.clone()).unwrap_or_default());
    }
}

pub(crate) fn operation_line(program: &Value, op: &Value) -> String {
    // A Manual NC entry has no tool of its own: its row says what it is, never "T?".
    if op["kind"]["strategy"] == "manual_nc" {
        return tr!("ui.cam.operation_line_manual", name = text(&op["name"])).to_string();
    }
    let tool = program["tools"].as_array().and_then(|tools| tools.iter().find(|t| t["id"] == op["tool"]));
    let number = tool.map_or_else(|| "?".to_string(), |t| t["number"].to_string());
    tr!("ui.cam.operation_line", name = text(&op["name"]), tool = &number).to_string()
}

/// The icon of an operation, by its strategy (a 3+2 operation's own strategy); one the program
/// doesn't name shows the plain toolpath picture.
pub(crate) fn operation_icon(op: &Value) -> &'static str {
    let kind = &op["kind"];
    let strategy = match &kind["strategy"] {
        Value::Object(inner) => inner.get("strategy").and_then(Value::as_str),
        other => other.as_str(),
    };
    // A probe that checks a size or corrects a tool is Probe Geometry; setting the zero is left out
    // of the saved operation.
    let update = kind.get("update").or_else(|| kind["strategy"].get("update"));
    if strategy == Some("probe") && update.is_some_and(|u| u["set"] != "work_offset") {
        return "cam_probe_geometry";
    }
    strategy_icon(strategy.unwrap_or(""))
}

/// The icon of a strategy tag (`face`, `pocket2d`, ...).
pub(crate) fn strategy_icon(tag: &str) -> &'static str {
    match tag {
        "face" => "cam_face",
        "contour2d" => "cam_contour",
        "pocket2d" => "cam_pocket",
        "adaptive2d" => "cam_adaptive",
        "slot" => "cam_slot",
        "chamfer2d" => "cam_chamfer",
        "drill" => "cam_drill",
        "thread_mill" => "cam_thread_mill",
        "bore" => "cam_bore",
        "trace" => "cam_trace",
        "adaptive3d" => "cam_adaptive_3d",
        "parallel3d" => "cam_parallel",
        "flow3d" => "cam_flow",
        "blend3d" => "cam_blend",
        "scallop3d" => "cam_scallop",
        "pencil3d" => "cam_pencil",
        "contour3d" => "cam_contour_3d",
        "steep_shallow3d" => "cam_steep_shallow",
        "engrave" => "cam_engrave",
        "probe" => "cam_probe",
        "scribe" => "cam_scribe",
        "dovetail_flanks" => "cam_dovetail",
        "locked" => "cam_locked",
        "manual_nc" => "cam_manual_nc",
        _ => "cam_generate",
    }
}

/// Every operation of the program with the setup holding it.
fn operations(program: &Value) -> impl Iterator<Item = (&Value, &Value)> {
    program["setups"].as_array().into_iter().flatten().flat_map(|s| s["operations"].as_array().into_iter().flatten().map(move |o| (s, o)))
}

/// The setups before `this` in the program (every setup, for a new one), as `(id, words)`: "OP
/// 50" by its op number, else its name, as the engine names them.
pub(crate) fn earlier_setups(program: &Value, this: Option<&str>) -> Vec<(String, String)> {
    program["setups"]
        .as_array()
        .into_iter()
        .flatten()
        .take_while(|s| this.is_none_or(|id| s["id"] != id))
        .map(|s| {
            let words = match s["op_number"].as_u64() {
                Some(n) => tr!("ui.cam.setup_op", n = &n.to_string()).to_string(),
                None => text(&s["name"]).to_string(),
            };
            (text(&s["id"]).to_string(), words)
        })
        .collect()
}

/// The design's body names, and the program's setups other than `except` as `(id, name)`, for
/// the stock pickers.
fn stock_choices(app: &SolveApp, program: &Value, except: Option<&str>) -> (Vec<String>, Vec<(String, String)>) {
    let bodies = app.session.world_state().map(|st| st.bodies.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
    let setups = program["setups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| Some(text(&s["id"])) != except)
        .map(|s| (text(&s["id"]).to_string(), text(&s["name"]).to_string()))
        .collect();
    (bodies, setups)
}

/// The op number a new setup starts with. The first setup's comes from the shop defaults, the
/// built-in one when the shop has no file.
fn new_op_number(app: &SolveApp, shop: Option<&solidcraft_cam_library::shop_defaults::ShopDefaults>) -> String {
    let first = shop.map_or_else(|| solidcraft_cam_library::shop_defaults::ShopDefaults::default().first_op, |d| d.first_op);
    solidcraft_engine::cmd::manufacture_output::next_op_number(&app.session, first).to_string()
}

fn new_setup_form(app: &SolveApp, program: &Value) -> SetupForm {
    let (bodies, setups) = stock_choices(app, program, None);
    let mut place = crate::manufacture_setup::Placement::new(bodies.clone(), |b| app.session.body_visible(b));
    place.earlier = earlier_setups(program, None);
    SetupForm {
        editing: None,
        shop_reach: Default::default(),
        name: String::new(),
        op_number: new_op_number(app, None),
        offset: "G54".into(),
        offset_place: String::new(),
        offset_place_was: String::new(),
        material: crate::manufacture_material::new_fields(&app.session.doc, &place.part),
        preview: None,
        zero_read: None,
        zero_moved: None,
        place,
        stock: crate::manufacture_stock::new_fields(&app.session.doc, bodies, setups).after_earlier_setups(),
        workholding: crate::manufacture_workholding::new_fields(),
        refit: false,
        // A plain New Setup on a machine that has templates starts from its first (George's card,
        // 2026-12-06): the machine is the last setup's.
        machine: program["setups"].as_array().and_then(|s| s.last()).and_then(|s| s["machine"].as_str()).map(str::to_string),
        machines: Vec::new(),
        template: crate::manufacture_templates::TemplateChoice::starting(crate::manufacture_templates::Start::MachineFirst),
    }
    .with_origin_on_the_part_after_earlier_setups()
}

impl SetupForm {
    /// The shop's starting values (`shop-defaults.json`, Preferences > Manufacture): a new
    /// setup's stock round-to and dovetail tenon height, and on any setup the parallels height
    /// filled in when parallels are ticked. `None`: the shop has no file, and the form keeps its
    /// built-in values (the same numbers). The form sends what it shows, so a saved setup never
    /// depends on the file.
    pub(crate) fn seeded(
        mut self,
        doc: &solidcraft_engine::doc::Document,
        shop: Option<solidcraft_cam_library::shop_defaults::ShopDefaults>,
    ) -> Self {
        let Some(d) = shop else { return self };
        let len = |mm: f64| crate::length_input::shown(doc, mm);
        if self.editing.is_none() {
            if d.stock_round_to > 0.0 {
                self.stock.round_to = len(d.stock_round_to);
            }
            // Never 0: the file's limits refuse it (a bad value stands back to 0.080 in).
            if d.tenon_height > 0.0 {
                self.stock.tenon_height = len(d.tenon_height);
            }
        }
        self.workholding.parallels_height = if d.parallels_height > 0.0 { len(d.parallels_height) } else { String::new() };
        self
    }

    /// A setup whose stock is what an earlier one left puts zero on the part's box (the same
    /// corner), since that stock has no box yet.
    fn with_origin_on_the_part_after_earlier_setups(mut self) -> Self {
        if self.stock.stock_type() == crate::manufacture_stock::StockType::FromSetup
            && let crate::manufacture_setup::Origin::Stock(sides) = self.place.origin
        {
            self.place.origin = crate::manufacture_setup::Origin::Model(sides);
        }
        self
    }
}

/// What Make Setups starts its setups with, as New Setup would start each: the part's first setup
/// (none when it has some already: `part`, their ids, without the setups that cut a fixture), and
/// any later one, whose stock the command points at the setup before. No machine is picked for
/// either; the list has its own.
pub(crate) fn job_setup_starts(app: &mut SolveApp, part: &[&str]) -> (Option<SetupForm>, SetupForm) {
    let mut p = program(app);
    if let Some(setups) = p["setups"].as_array_mut() {
        setups.retain(|s| part.contains(&text(&s["id"])));
    }
    let shop = shop_defaults(app);
    let fresh = |app: &mut SolveApp, program: &Value| {
        let mut form = new_setup_form(app, program).seeded(&app.session.doc, shop.clone());
        load_machines(app, &mut form);
        form.machine = Some(String::new());
        form
    };
    if p["setups"].as_array().is_some_and(|s| !s.is_empty()) {
        return (None, fresh(app, &p));
    }
    let first = fresh(app, &p);
    // A setup before it, so it starts as a later one does.
    let next = fresh(app, &json!({ "setups": [{ "id": "", "name": "" }] }));
    (Some(first), next)
}

/// The setup form that is open, for tests that compare with it.
#[cfg(test)]
pub(crate) fn open_setup_form(app: &SolveApp) -> Option<SetupForm> {
    match &app.manufacture.as_ref()?.form {
        Some(Form::Setup(f)) => Some((**f).clone()),
        _ => None,
    }
}

/// What an open setup form fills in by itself while it is drawn: the shop's material the part's
/// text names, and for the design's first setup ProShop's stock, when it has one sure size.
pub(crate) fn settle_start(app: &SolveApp, ctx: &egui::Context, f: &mut SetupForm) {
    settle_piece_start(app, ctx, f);
    if !f.place.earlier.is_empty() {
        return;
    }
    f.stock.proshop.start(app, ctx);
    if let Some(t) = f.stock.proshop.only_type() {
        f.stock.kind = crate::manufacture_stock::index_of(t);
    }
    follow_stock_sizes(app, f);
}

/// The same for the first setup of a separate piece of the job (OP50.a): ProShop's stock size is
/// the part's own, so its stock is the size around it.
pub(crate) fn settle_piece_start(app: &SolveApp, ctx: &egui::Context, f: &mut SetupForm) {
    crate::manufacture_material::refresh(app, Some(ctx), &mut f.material);
    f.material.follow_text();
}

/// The stock a new setup's form starts with (`params`, its [`setup_params`]), in a few words, and
/// what the size comes from. It reads the part's size, so keep the answer.
pub(crate) fn start_stock_words(app: &SolveApp, f: &SetupForm, params: &Value) -> (String, String) {
    if f.stock.proshop.reading() {
        return (tr!("manufacture.job.stock_reading").to_string(), String::new());
    }
    let stock = solidcraft_engine::cmd::manufacture_pick::stock_of(&app.session, params).ok().and_then(|s| serde_json::to_value(s).ok());
    let size = stock.as_ref().and_then(|s| crate::manufacture_stock::size_words(&app.session.doc, s)).unwrap_or_default();
    match f.stock.proshop.source(f.stock.stock_type()) {
        Some(source) => (tr!("manufacture.job.stock_proshop", size = &size).to_string(), source),
        None => {
            let why = match f.stock.proshop.error() {
                Some(why) => tr!("ui.cam.stock_proshop_error", why = why).to_string(),
                None if f.stock.proshop.has_rows() => tr!("manufacture.job.stock_not_sure").to_string(),
                None => String::new(),
            };
            (tr!("manufacture.job.stock_around", size = &size).to_string(), why)
        }
    }
}

/// The stock shows as it was made, and is sent only when it is changed.
fn edit_setup_form(app: &SolveApp, program: &Value, s: &Value) -> SetupForm {
    let (bodies, setups) = stock_choices(app, program, Some(text(&s["id"])));
    SetupForm {
        editing: Some(text(&s["id"]).to_string()),
        shop_reach: Default::default(),
        name: text(&s["name"]).to_string(),
        op_number: s["op_number"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
        offset: offset_text(&s["wcs"]["offset"]),
        offset_place: offset_place_text(&app.session.doc, &s["offset_place"]),
        offset_place_was: offset_place_text(&app.session.doc, &s["offset_place"]),
        place: crate::manufacture_setup::Placement {
            earlier: earlier_setups(program, Some(text(&s["id"]))),
            ..crate::manufacture_setup::Placement::edit(bodies.clone(), s)
        },
        stock: crate::manufacture_stock::edit_fields(&app.session.doc, s, bodies, setups),
        workholding: crate::manufacture_workholding::edit_fields(&app.session.doc, s),
        refit: s["stock_rule"].is_object(),
        machine: Some(s["machine"].as_str().unwrap_or_default().to_string()),
        machines: Vec::new(),
        template: Default::default(),
        material: crate::manufacture_material::edit_fields(s),
        preview: None,
        zero_read: None,
        zero_moved: None,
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
    // "" is no machine. A new setup whose Machine row still asks is refused: no silent default.
    match &f.machine {
        Some(m) => {
            p.insert("machine".into(), json!(m));
        }
        None if f.editing.is_none() && !f.machines.is_empty() => return Err(tr!("ui.cam.machine_pick_first").to_string()),
        None => {}
    }
    if !f.op_number.trim().is_empty() || f.editing.is_some() {
        let op: u32 =
            if f.op_number.trim().is_empty() { 0 } else { f.op_number.trim().parse().map_err(|_| tr!("ui.cam.bad_op_number").to_string())? };
        p.insert("op_number".into(), json!(op));
    }
    let offset = parse_offset(&f.offset).ok_or_else(|| tr!("ui.cam.bad_offset").to_string())?;
    let mut wcs = serde_json::Map::new();
    wcs.insert("offset".into(), offset);
    f.place.params(&mut wcs, &mut p)?;
    p.insert("wcs".into(), Value::Object(wcs));
    if let Some((key, stock)) = crate::manufacture_stock::stock_param(doc, &f.stock)? {
        p.insert(key, stock);
    }
    if let Some(workholding) = crate::manufacture_workholding::workholding_param(doc, &f.workholding)? {
        p.insert("workholding".into(), workholding);
    }
    if let Some(bodies) = crate::manufacture_workholding::design_param(&f.workholding) {
        p.insert("fixture_bodies".into(), bodies);
    }
    f.material.params(&mut p);
    if f.offset_place.trim() != f.offset_place_was.trim() {
        p.insert("offset_place".into(), json!({ "at": offset_place_at(doc, &f.offset_place)? }));
    }
    Ok(Value::Object(p))
}

/// A setup's `offset_place` as the form shows it: "X, Y, Z" in the design's unit (the unit
/// left off), blank when not known.
pub(crate) fn offset_place_text(doc: &solidcraft_engine::doc::Document, place: &Value) -> String {
    let Some(at) = place["at"].as_array().filter(|a| a.len() == 3) else { return String::new() };
    let number = |v: &Value| {
        let shown = length_input::shown(doc, v.as_f64().unwrap_or(0.0));
        shown.split_once(' ').map(|(n, _)| n.to_string()).unwrap_or(shown)
    };
    at.iter().map(number).collect::<Vec<_>>().join(", ")
}

/// The machine X Y Z (mm) typed in the offset place row, `null` when it is blank: three lengths
/// split by commas (or by spaces when there is no comma), each in the design's unit unless it
/// names its own.
pub(crate) fn offset_place_at(doc: &solidcraft_engine::doc::Document, text: &str) -> Result<Value, String> {
    let parts: Vec<String> = if text.contains([',', ';']) {
        text.split([',', ';']).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
    } else {
        // Spaces only: a unit word ("-15 in -8 in -12 in") belongs to the number before it (Bench
        // Ben, #445).
        let mut parts: Vec<String> = Vec::new();
        for t in text.split_whitespace() {
            let unit_word = t.starts_with(|c: char| c.is_alphabetic() || c == '"');
            match parts.last_mut() {
                Some(last) if unit_word => {
                    last.push(' ');
                    last.push_str(t);
                }
                _ => parts.push(t.to_string()),
            }
        }
        parts
    };
    if parts.is_empty() {
        return Ok(Value::Null);
    }
    if parts.len() != 3 {
        return Err(tr!("ui.cam.offset_place_bad").to_string());
    }
    let mut at = Vec::with_capacity(3);
    for t in &parts {
        at.push(length_input::eval(doc, t, solidcraft_engine::doc::expr::Kind::Length).map_err(|_| tr!("ui.cam.offset_place_bad").to_string())?);
    }
    Ok(json!(at))
}

/// Once per frame: open the tree when the MANUFACTURE tab is entered, and drop a pick the program
/// no longer has. The tree ([`panel_content`]) and the open form ([`form_content`]) are docked
/// panels, like the Browser and History (George, 2026-12-06: no floating window).
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    in_shop_unit(app, |app| show_in_unit(app, ctx))
}

fn show_in_unit(app: &mut SolveApp, ctx: &egui::Context) {
    let tab_key = egui::Id::unique("sc_manufacture_last_tab");
    let last: Option<String> = ctx.data(|d| d.get_temp(tab_key));
    if last.as_deref() != Some(app.ui.tab.as_str()) {
        ctx.data_mut(|d| d.insert_temp(tab_key, app.ui.tab.clone()));
        if app.ui.tab == TAB {
            open(app);
        }
    }
    // A design opened (or switched to) while the MANUFACTURE tab is up gets the workspace at once,
    // so its toolpaths are generated on open as when the tab is entered (Bill 2026-12-19: a job
    // opened with none drawn until Generate was pressed).
    if app.ui.tab == TAB && app.manufacture.as_ref().is_some_and(|w| w.document != app.session.document_id) {
        open(app);
    }
    let Some(mut w) = crate::manufacture_making::take_window(app) else {
        // What is being made goes on with the panel hidden, and ends.
        if let Some(refused) = crate::manufacture_making::tick(app, ctx) {
            log::warn!("Generate refused with the Manufacture panel hidden: {refused}");
        }
        return;
    };
    if w.document != app.session.document_id {
        app.manufacture = Some(w);
        return;
    }
    if let Some(refused) = crate::manufacture_making::tick(app, ctx) {
        w.error = Some(refused);
    }
    for params in std::mem::take(&mut w.asked) {
        apply(app, ctx, &mut w, Some((crate::manufacture_toolpath_view::GENERATE_COMMAND, params)), AskedBy::List);
    }
    // A vise's model file found changed makes toolpaths out of date without an edit: looked at again.
    if w.fixture_files.tick(app, ctx) {
        w.live_saved = crate::manufacture_live::Saved::default();
    }
    if !w.live_on {
        w.saved_toolpaths.tick(app, ctx);
    }
    w.posted_looks.tick(app, ctx);
    let program = program(app);
    // The open operation form's toolpath, made while it is open.
    let draft = match (&w.form, w.live_on) {
        (Some(Form::Operation(f)), true) => {
            w.live.wait = f.wait_for_heights();
            w.live.type_is(&app.session.doc, f.editing.as_deref(), f.strategy, f.nothing_picked());
            Some(f.draft(&app.session.doc, &program))
        }
        _ => None,
    };
    match draft {
        Some(draft) => {
            let now = ctx.input(|i| i.time);
            crate::manufacture_live::tick(app, ctx, &mut w.live, draft, now);
            if let Some(op) = w.live.took_over.clone().filter(|op| crate::manufacture_making::making(app, op)) {
                crate::manufacture_making::taken_over(app, ctx, &op);
            }
        }
        None => {
            // The form stopped a Generate's work on its operation and is closed: looked at again.
            // With live updates off nothing would, so that Generate's share of it is asked again
            // (Verify Vera): one a person asked for is never left out with nothing said.
            if let Some(op) = w.live.took_over.take() {
                w.live_saved = crate::manufacture_live::Saved::default();
                if !w.live_on && app.session.doc.manufacture.find_operation(&op).is_some() {
                    w.asked.push(json!({"operation": op}));
                    ctx.request_repaint();
                }
            }
            // Saved as it stood: the toolpath made for the form, or still being made, is the
            // operation's, beside whatever else is being made.
            if w.form.is_none()
                && w.live.has_work()
                && let Some(job) = w.live.hand_over(app)
            {
                crate::manufacture_making::hand_over(app, ctx, job);
            }
            w.live.clear();
        }
    }
    let in_use = w.live.generating() || w.live.shown().is_some_and(|(_, current)| current);
    if let Some(Form::Operation(f)) = &mut w.form {
        f.clear.in_use = in_use;
    }
    // The saved operations: after an edit (and the pause), those it made out of date are made again.
    // The operation whose form is open waits for its OK.
    // Nothing is made by itself while the fixture folder can't be reached: it would keep clear of
    // no vise and replace a toolpath that does (Verify Vera).
    use solidcraft_engine::cmd::manufacture_fixture_files::{fixture_files_ready, fixture_folder_away};
    let revision = app.session.work_revision();
    if fixture_folder_away(&app.session) {
        crate::manufacture_making::live_off(app, ctx);
    }
    if w.live_on
        // The open form's own toolpath first: the two made at once are both slower.
        && !w.live.generating()
        && !w.live.about_to(ctx, ctx.input(|i| i.time))
        && fixture_files_ready(&app.session)
        && crate::manufacture_live::saved_due(ctx, &mut w.live_saved, revision, ctx.input(|i| i.time))
    {
        let open = match &w.form {
            Some(Form::Operation(f)) => f.editing.clone(),
            _ => None,
        };
        let ops: Vec<String> = solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&app.session)
            .into_iter()
            .filter(|o| open.as_deref() != Some(o.as_str()))
            .collect();
        if !ops.is_empty() {
            crate::manufacture_making::ask_live(app, ctx, &ops, picked_id(&w));
        }
    }
    // A pick the program no longer has (undone, deleted) is dropped.
    let known =
        |id: &str| program["setups"].as_array().into_iter().flatten().any(|s| s["id"] == id) || operations(&program).any(|(_, o)| o["id"] == id);
    if let Some(Pick::Setup(id) | Pick::Operation(id)) = &w.pick
        && !known(id)
    {
        w.pick = None;
    }
    app.manufacture = Some(w);
}

/// The setup Simulate, Post and the part checks act on: the picked setup, or the setup of the
/// picked operation; with one setup and nothing picked, that one; else none. `setups` is the
/// program's `setups` list.
pub(crate) fn target_setup(w: &ManufactureWindow, setups: &[Value]) -> Option<String> {
    match &w.pick {
        Some(Pick::Setup(id)) => Some(id.clone()),
        Some(Pick::Operation(op)) => setups
            .iter()
            .find(|s| s["operations"].as_array().into_iter().flatten().any(|o| o["id"].as_str() == Some(op.as_str())))
            .map(|s| text(&s["id"]).to_string()),
        None if setups.len() == 1 => setups.first().map(|s| text(&s["id"]).to_string()),
        None => None,
    }
}

/// The ribbon tab the workspace's commands are on.
pub const TAB: &str = "MANUFACTURE";

/// Whether a setup or operation form is open, in its docked panel (right of the view by default,
/// moved and closed like the drawing settings panel), for the open design.
pub(crate) fn form_open(app: &SolveApp) -> bool {
    app.manufacture.as_ref().is_some_and(|w| w.document == app.session.document_id && w.form.is_some())
}

/// Close the open form, as Cancel does.
pub(crate) fn close_form(app: &mut SolveApp) {
    if let Some(w) = app.manufacture.as_mut() {
        w.form = None;
        w.error = None;
    }
}

/// The form panel's title: what the form makes or edits.
pub(crate) fn form_title(app: &SolveApp) -> String {
    match app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Setup(f)) if f.editing.is_some() => tr!("cmd.cam.setup.update").to_string(),
        Some(Form::Setup(_)) => tr!("cmd.cam.setup.create").to_string(),
        Some(Form::SaveTemplate(_)) => tr!("cmd.cam.setup.save_template").to_string(),
        Some(Form::Fixtures(_)) => tr!("ui.cam.fixlib_heading").to_string(),
        Some(Form::Manual(_)) => tr!("cmd.cam.operation.manual_nc").to_string(),
        Some(Form::Program(_)) => tr!("ui.cam.nc.title").to_string(),
        _ => tr!("ui.cam.operation_title").to_string(),
    }
}

/// Whether the program tree stands in the Browser's place: on the MANUFACTURE tab with the tree
/// open. Leaving the tab gives the Browser back as it was.
pub(crate) fn replaces_browser(app: &SolveApp) -> bool {
    app.ui.tab == TAB && panel_available(app)
}

/// The form panel's body: the open setup or operation form.
pub(crate) fn form_content(app: &mut SolveApp, ui: &mut egui::Ui) {
    crate::manufacture_warnings::escape(ui.ctx());
    side_room(ui, |ui| in_shop_unit(app, |app| form_content_in_unit(app, ui)));
    crate::frame_watch::step(app, "Manufacture form");
}

/// A refusal as the Manufacture panels show it: what went wrong, without the engine's
/// "invalid parameters for `command`: " in front (George, 2026-12-07: errors in shop words,
/// never command text).
pub(crate) fn shop_error(error: &str) -> &str {
    error.strip_prefix("invalid parameters for `").and_then(|rest| rest.split_once("`: ")).map_or(error, |(_, text)| text)
}

/// Room left and right of a Manufacture panel's content, so labels and boxes don't run to the
/// panel's edges (George, 2026-12-07: "a bit more space on the left and right").
pub(crate) fn side_room(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let side = solidcraft_theme::Tokens::get().space_8 as i8;
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(side, 0)).show(ui, add);
}

fn form_content_in_unit(app: &mut SolveApp, ui: &mut egui::Ui) {
    let Some(mut w) = app.manufacture.take() else { return };
    if w.document != app.session.document_id || w.form.is_none() {
        app.manufacture = Some(w);
        return;
    }
    let program = program(app);
    let mut run: Option<(&'static str, Value)> = None;
    let error = w.error.clone();
    // How far an operation's toolpath has got, why it could not be made, or what to check on it.
    // Between a typed value and its toolpath there is nothing to say, and the line keeps its room:
    // the form's rows moved under the pointer as it came and went (2026-12-23).
    let checks = if let Some(Form::Operation(f)) = &mut w.form {
        let saved = f.editing.as_deref().filter(|_| w.live.shown().is_none());
        let saved = saved
            .and_then(|op| solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&app.session).into_iter().find(|t| t.operation == op));
        if !f.probe_depth_typed {
            f.probe_depth_made = w.live.shown().filter(|(_, now)| *now).map(|(t, _)| t).or(saved.as_ref()).and_then(|t| t.probe_depth);
        }
        let saved = saved.map(|t| t.cut_time);
        let checks = if f.save_waits() {
            Checks { line: tr!("ui.cam_op_save_waits").to_string(), ..Checks::default() }
        } else {
            w.live.checks(ui.ctx(), &app.session.doc).unwrap_or_default()
        };
        Some(Checks { cut_time: Some(w.live.cut_time(saved)), ..checks })
    } else {
        None
    };
    // Every form scrolls in the same place: another one opens at its top, not where the last was left.
    let top = std::mem::take(&mut w.opened);
    let stop = with_pinned_checks(ui, "cam_form", top, error.as_deref().map(shop_error), checks.as_ref(), |ui| {
        // Every form's headings and field labels carry their picture.
        let icons = crate::manufacture_label_icons::for_label;
        // A box keeps the cursor and what is typed in it until the person leaves it, whatever
        // comes and goes above it (George, 2026-12-23: "i keep getting kicked out of the text boxes").
        ui_kit::with_label_icons(ui, icons, |ui| {
            ui_kit::with_steady_rows(ui, |ui| match w.form.take() {
                Some(Form::Setup(mut f)) => w.form = setup_form(app, ui, &mut f, &mut run, &mut w.error).then_some(Form::Setup(f)),
                Some(Form::Operation(mut f)) => {
                    w.form = crate::manufacture_operation_form::show(app, ui, &program, &mut f, &mut run, &mut w.error).then_some(Form::Operation(f))
                }
                Some(Form::SaveTemplate(mut f)) => {
                    w.form = crate::manufacture_templates::save_form(app, ui, &mut f, &mut run, &mut w.error).then_some(Form::SaveTemplate(f))
                }
                Some(Form::Fixtures(mut f)) => w.form = crate::manufacture_fixture_library::show(app, ui, &mut f).then_some(Form::Fixtures(f)),
                Some(Form::Manual(mut f)) => {
                    w.form = crate::manufacture_manual_form::show(app, ui, &program, &mut f, &mut run, &mut w.error).then_some(Form::Manual(f))
                }
                Some(Form::Program(mut f)) => {
                    let mut pressed = None;
                    w.form = crate::manufacture_nc_program::show_form(app, ui, &program, &mut f, &mut pressed, &mut w.error).then_some(Form::Program(f));
                    if let Some(p) = pressed {
                        (run, w.nc_pressed) = (Some(p.run), Some((p.post_as, p.post)));
                    }
                }
                None => {}
            });
        });
    });
    // A slow toolpath need not be waited for.
    if stop {
        w.live.stop();
    }
    if w.form.is_none() {
        w.error = None;
    }
    let ctx = ui.ctx().clone();
    apply(app, &ctx, &mut w, run, AskedBy::Form);
    let post = w.nc_pressed.take().filter(|_| w.error.is_none()).and_then(|(post_as, post)| Some((w.nc.clone()?, post_as, post)));
    app.manufacture = Some(w);
    if let Some((id, post_as, post)) = post {
        crate::manufacture_post_as::pick(&mut app.manufacture_actions.post_as, &id, post_as);
        if post {
            crate::manufacture_actions::post_program(app, &id, None);
        }
    }
}

/// Whether the docked Manufacture panel has content: the program of the open design.
pub(crate) fn panel_available(app: &SolveApp) -> bool {
    app.manufacture.as_ref().is_some_and(|w| w.document == app.session.document_id)
}

/// Show or hide the docked panel.
pub(crate) fn set_panel_visible(app: &mut SolveApp, visible: bool) {
    if visible {
        open(app);
    } else {
        app.manufacture = None;
        crate::manufacture_making::window_closed(app);
    }
}

/// The docked panel's body: the program tree, its buttons and the tools.
pub(crate) fn panel_content(app: &mut SolveApp, ui: &mut egui::Ui) {
    crate::manufacture_warnings::escape(ui.ctx());
    in_shop_unit(app, |app| panel_content_in_unit(app, ui));
}

/// Simulate and Post, above the part of the panel that scrolls: always in sight and always in one
/// place, however many toolpaths and red lines there are (George's laptop, 2026-12-23).
fn pinned(app: &mut SolveApp, ui: &mut egui::Ui, program: &Value, w: &mut ManufactureWindow) {
    let setups = program["setups"].as_array().map(Vec::as_slice).unwrap_or_default();
    // They act on the picked setup, or the setup of the picked operation; with one setup and
    // nothing picked, on that one. With several setups and none picked they still show, greyed
    // with the reason.
    if !setups.is_empty() || app.manufacture_actions.running.is_some() {
        let target = target_setup(w, setups);
        if let Some((form, why)) = crate::manufacture_actions::buttons(app, ui, target.as_deref(), w.nc.as_deref()) {
            w.open_form(Form::Program(Box::new(form)));
            w.error = why;
        }
    }
}

fn panel_content_in_unit(app: &mut SolveApp, ui: &mut egui::Ui) {
    let Some(mut w) = crate::manufacture_making::take_window(app) else { return };
    if w.document != app.session.document_id {
        app.manufacture = Some(w);
        return;
    }
    let program = program(app);
    let mut run: Option<(&'static str, Value)> = None;
    let mut import = false;
    let icons = crate::manufacture_label_icons::for_label;
    side_room(ui, |ui| ui_kit::with_label_icons(ui, icons, |ui| pinned(app, ui, &program, &mut w)));
    // The rest scrolls, so nothing in it can push the other lines out of reach (George,
    // 2026-12-23: "i still cant scroll when all of these errors pile up").
    egui::ScrollArea::vertical().id_salt("cam_panel").max_height(ui.available_height()).auto_shrink([false, false]).show(ui, |ui| {
        side_room(ui, |ui| {
            if w.form.is_none()
                && let Some(e) = &w.error
            {
                ui_kit::text(ui, shop_error(e), ui_kit::Text::Error("cam_error"));
            }
            if w.form.is_none()
                && let Some(note) = &w.note
            {
                ui_kit::text(ui, note, ui_kit::Text::Note("cam_note"));
            }
            ui_kit::with_label_icons(ui, icons, |ui| program_view(app, ui, &program, &mut w, &mut run, &mut import));
        });
    });
    let ctx = ui.ctx().clone();
    apply(app, &ctx, &mut w, run, AskedBy::List);
    app.manufacture = Some(w);
    if import {
        import_tools(app);
    }
}

/// The picked operation: a Generate makes it before the others.
fn picked_id(w: &ManufactureWindow) -> Option<String> {
    match &w.pick {
        Some(Pick::Operation(id)) => Some(id.clone()),
        _ => None,
    }
}

/// What the row of a toolpath that is waiting to generate says: which one it waits for, when it
/// needs another's stock (George, 2026-12-24: "i dont know why i am waiting").
fn waiting_text(app: &SolveApp, program: &Value, op: &str) -> String {
    if crate::manufacture_making::held(app, op) {
        return tr!("ui.cam.generate_held").to_string();
    }
    let left: Vec<String> = operations(program)
        .filter_map(|(_, o)| o["id"].as_str())
        .filter(|id| crate::manufacture_making::making(app, id))
        .map(str::to_string)
        .collect();
    let for_what = solidcraft_engine::cmd::manufacture_generate_order::waits_for(&app.session, op, &left)
        .and_then(|id| operations(program).find(|(_, o)| o["id"] == id.as_str()).map(|(_, o)| text(&o["name"]).to_string()));
    match for_what {
        Some(name) => tr!("ui.cam.generate_waiting_for", name = &name).to_string(),
        None => tr!("ui.cam.generate_waiting").to_string(),
    }
}

/// Who asked for a command: the open form (its Save), or the toolpath list, a menu or a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AskedBy {
    Form,
    List,
}

/// The open form after a command from the list: it stays, with what is typed in it, unless what it
/// is about is gone. A toolpath dragged to another setup is edited there.
fn keep_form(doc: &solidcraft_engine::doc::Document, form: Form) -> Option<Form> {
    let has = |setup: &str| doc.manufacture.setups.iter().any(|s| s.id == setup);
    // The setup the form's toolpath is in now; a new one's is the one it was started in.
    let now_in = |editing: Option<&str>, setup: &str| match editing {
        Some(op) => doc.manufacture.setups.iter().find(|s| s.operations.iter().any(|o| o.id == op)).map(|s| s.id.clone()),
        None => has(setup).then(|| setup.to_string()),
    };
    match form {
        Form::Setup(f) => f.editing.as_deref().is_none_or(has).then_some(Form::Setup(f)),
        Form::Operation(mut f) => {
            f.setup = now_in(f.editing.as_deref(), &f.setup)?;
            Some(Form::Operation(f))
        }
        Form::Manual(mut f) => {
            f.setup = now_in(f.editing.as_deref(), &f.setup)?;
            // The toolpath a new entry was to go before is gone, or in another setup: it goes last.
            f.before = f.before.take().filter(|b| now_in(Some(b), "").as_ref() == Some(&f.setup));
            Some(Form::Manual(f))
        }
        Form::SaveTemplate(f) => has(&f.setup).then_some(Form::SaveTemplate(f)),
        Form::Fixtures(f) => Some(Form::Fixtures(f)),
        Form::Program(f) => {
            let kept = f.editing.as_deref().is_none_or(|id| doc.manufacture.nc_programs.iter().any(|p| p.id == id));
            (kept && has(&f.setup)).then_some(Form::Program(f))
        }
    }
}

/// Run a form's or the list's command and pick what it made. Only the form that asked closes: one
/// that is open while the list suppresses, moves or deletes another toolpath keeps what is typed.
fn apply(app: &mut SolveApp, ctx: &egui::Context, w: &mut ManufactureWindow, run: Option<(&'static str, Value)>, by: AskedBy) {
    let Some((id, params)) = run else { return };
    w.note = None;
    let result = if id == crate::manufacture_toolpath_view::GENERATE_COMMAND {
        // Made off the window's thread (where a thread can start), in its turn.
        if let Err(e) = crate::manufacture_making::ask(app, ctx, &params, picked_id(w)) {
            w.error = Some(e);
        } else {
            w.error = None;
        }
        return;
    } else if id == COMPARE_COMMAND {
        // Seconds to minutes: worked out beside the window, with its Cancel, and `Null` until it is
        // in ([`compared`]). Done at once, it is taken up here: the window is not in `app` now.
        let answer = app.run_heavy(id, params.clone());
        w.error = answer.as_ref().err().cloned();
        if answer.is_ok_and(|v| !v.is_null()) {
            w.asked.push(params);
        }
        return;
    } else {
        app.run(id, params.clone())
    };
    // Saving a form with nothing changed is a save: the form closes quietly (George, 2026-12-08).
    let result = match result {
        Err(e) if e.contains("nothing to change") => Ok(Value::Null),
        other => other,
    };
    match result {
        Ok(v) => {
            w.error = None;
            w.note = kept_feeds(&app.session.doc, &v);
            w.form = match by {
                AskedBy::Form => None,
                AskedBy::List => w.form.take().and_then(|f| keep_form(&app.session.doc, f)),
            };
            if let Some(op) = v["operation"].as_str() {
                w.pick = Some(Pick::Operation(op.to_string()));
            } else if let Some(p) = v["program"].as_str().and_then(|p| crate::manufacture_nc_program::find(app, p)) {
                (w.pick, w.nc) = (Some(Pick::Setup(p.setup.clone())), Some(p.id.clone()));
                w.also.clear();
                // A copy is made to split the toolpaths, which its form does.
                if id == "cam.program.copy"
                    && let Some(form) = crate::manufacture_nc_program::ProgramForm::edit(app, &p.id)
                {
                    w.open_form(Form::Program(Box::new(form)));
                }
            } else if let Some(setup) = v["setup"].as_str() {
                w.pick = Some(Pick::Setup(setup.to_string()));
            }
        }
        Err(e) => w.error = Some(e),
    }
}

/// What to say when a setup's new material left operations at their old speeds and feeds, because
/// the new ones did not fit them (`cam.setup.update`'s `feeds_kept`): their names.
pub(crate) fn kept_feeds(doc: &solidcraft_engine::doc::Document, answer: &Value) -> Option<String> {
    let kept = answer["feeds_kept"].as_array().filter(|k| !k.is_empty())?;
    let setups = &doc.manufacture.setups;
    let name = |id: &str| setups.iter().flat_map(|s| &s.operations).find(|o| o.id == id).map(|o| o.name.clone());
    let names: Vec<String> = kept.iter().filter_map(Value::as_str).map(|id| name(id).unwrap_or_else(|| id.to_string())).collect();
    Some(tr!("ui.cam.setup_feeds_kept", names = &names.join(", ")).to_string())
}

/// One row of the tree: a click picks it, a double-click edits it, a right-click opens its menu.
/// `mark` is the room its label leaves at the row's end for a mark ([`setup_mark`]), 0 for none.
fn tree_row(ui: &mut egui::Ui, key: &str, icon: &str, label: &str, picked: bool, dim: bool, indent: f32, mark: f32) -> egui::Response {
    let style = if picked {
        ui_kit::Text::SelectedNameCell
    } else if dim {
        ui_kit::Text::Hint(key)
    } else {
        ui_kit::Text::NameCell(false)
    };
    let response = ui.horizontal(|ui| {
        ui.add_space(indent);
        // Each row starts with its picture, so a setup and each kind of operation read at a
        // glance (George, 2026-12-16: icons help him a lot).
        let size = ui_kit::row_height() * 0.8;
        let (at, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        let alpha = if dim { 0.45 } else { 1.0 };
        crate::icons::paint_icon(ui.painter(), at, icon, alpha);
        // The label is cut short with an ellipsis before a mark, never running under it.
        let width = (ui.available_width() - mark).max(0.0);
        ui.allocate_ui(egui::vec2(width, ui_kit::row_height()), |ui| ui_kit::text(ui, label, style)).inner
    });
    let rect = response.response.rect.with_max_x(ui.max_rect().right());
    let name = name_part(ui, label, rect, indent);
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}"), name.center());
    // Beside the name, where a drag picks instead of moving.
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}:beside"), egui::pos2(rect.left() + indent * 0.5, rect.center().y));
    ui.interact(rect, ui.scope_id().with(key), egui::Sense::click_and_drag())
}

/// The part of an operation's row its picture and name take, where a drag moves the operation;
/// beside it a drag picks. A long name takes the row up to its end.
fn name_part(ui: &egui::Ui, label: &str, row: egui::Rect, indent: f32) -> egui::Rect {
    let t = solidcraft_theme::Tokens::get();
    let font = ui_kit::type_face::semibold(t.font_label);
    let text = ui.painter().layout_no_wrap(label.to_string(), font, t.form_ink).size().x;
    let left = row.left() + indent;
    let right = left + ui_kit::row_height() * 0.8 + ui.spacing().item_spacing.x + text;
    egui::Rect::from_x_y_ranges(left..=right.min(row.right()).max(left), row.y_range())
}

/// Where a dragged operation lands: before the first operation at or after `slot` in the setup's
/// list `ops` that is not itself being moved, else at the end of the setup.
pub(crate) fn drop_before(ops: &[&str], slot: usize, moving: &[String]) -> Option<String> {
    ops.iter().skip(slot).find(|o| !moving.iter().any(|m| m == *o)).map(|o| (*o).to_string())
}

/// One row of the tree for a drop: its rect, and the (setup, slot) a drop lands in above it and
/// below it, so the line drawn and the landing place always agree.
pub(crate) type DropRow = (egui::Rect, (usize, usize), (usize, usize));

/// The setup and slot a drag lands in, and the height of the line that shows it, from the rows
/// drawn this frame and the pointer's height.
pub(crate) fn drop_slot(rows: &[DropRow], y: f32) -> Option<(usize, usize, f32)> {
    let (rect, above, below) = rows.iter().find(|r| r.0.top() <= y && y < r.0.bottom()).or_else(|| rows.last().filter(|r| y >= r.0.bottom()))?;
    if y < rect.center().y { Some((above.0, above.1, rect.top())) } else { Some((below.0, below.1, rect.bottom())) }
}

/// What a row's menu or double-click asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowAction {
    EditSetup(String),
    NewOperation(String),
    EditOperation(String),
    /// A new Manual NC entry in the setup, right after the operation when one is given.
    NewManual {
        setup: String,
        after: Option<String>,
    },
    SaveTemplate(String),
    Run(&'static str, Value),
    /// Simulate the setup, the playback starting at the operation when one is given.
    Simulate {
        setup: String,
        operation: Option<String>,
    },
    /// Post a saved NC program again, this once as `post_as` when one is given.
    PostProgram {
        program: String,
        post_as: Option<&'static str>,
    },
    EditProgram(String),
    /// Show a file in its folder.
    ShowFile(String),
}

/// A setup row's right-click menu.
pub(crate) fn setup_menu(id: &str) -> Vec<(ui_kit::Item, RowAction)> {
    vec![
        (ui_kit::Item::action("cam:edit", tr!("ui.cam.edit"), "edit"), RowAction::EditSetup(id.into())),
        (ui_kit::Item::action("cam:new_operation", tr!("cmd.cam.operation.create"), "new"), RowAction::NewOperation(id.into())),
        (ui_kit::Item::action("cam:new_manual", tr!("cmd.cam.operation.manual_nc"), "new"), RowAction::NewManual { setup: id.into(), after: None }),
        (
            ui_kit::Item::action("cam:generate", tr!("ui.cam.generate"), "play"),
            RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "setup": id })),
        ),
        // Watch the setup cut, from its start (George, 2026-12-09: "right click and simulate").
        (ui_kit::Item::action("cam:simulate", tr!("manufacture.output.simulate"), "play"), RowAction::Simulate { setup: id.into(), operation: None }),
        (ui_kit::Item::action("cam:save_template", tr!("cmd.cam.setup.save_template"), "save"), RowAction::SaveTemplate(id.into())),
        (ui_kit::Item::action("cam:delete", tr!("ui.cam.delete"), "delete"), RowAction::Run("cam.setup.delete", json!({ "setup": id }))),
    ]
}

/// An operation row's right-click menu; `ops` are its setup's operation ids in order.
pub(crate) fn operation_menu(id: &str, setup: &str, suppressed: bool, ops: &[&str]) -> Vec<(ui_kit::Item, RowAction)> {
    let at = ops.iter().position(|o| *o == id).unwrap_or(0);
    let mut menu = vec![
        (ui_kit::Item::action("cam:edit", tr!("ui.cam.edit"), "edit"), RowAction::EditOperation(id.into())),
        (
            ui_kit::Item::action("cam:generate", tr!("ui.cam.generate"), "play"),
            RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "operation": id })),
        ),
        // Watch it cut: the setup's playback, from the start of this operation (George, 2026-12-09).
        (
            ui_kit::Item::action("cam:simulate", tr!("manufacture.output.simulate"), "play"),
            RowAction::Simulate { setup: setup.into(), operation: Some(id.into()) },
        ),
    ];
    // A stop, note or break check right after this operation (plan "Manual NC finish").
    menu.push((
        ui_kit::Item::action("cam:new_manual", tr!("ui.cam.manual.after_this"), "new"),
        RowAction::NewManual { setup: setup.into(), after: Some(id.into()) },
    ));
    let label = if suppressed { tr!("ui.cam.unsuppress") } else { tr!("ui.cam.suppress") };
    menu.push((
        ui_kit::Item::action("cam:suppress", label, "hide"),
        RowAction::Run("cam.operation.update", json!({ "operation": id, "suppressed": !suppressed })),
    ));
    if at > 0 {
        menu.push((
            ui_kit::Item::action("cam:move_up", tr!("ui.cam.move_up"), ""),
            RowAction::Run("cam.operation.move", json!({ "operation": id, "before": ops[at - 1] })),
        ));
    }
    if at + 1 < ops.len() {
        let params = match ops.get(at + 2) {
            Some(after) => json!({ "operation": id, "before": after }),
            None => json!({ "operation": id }),
        };
        menu.push((ui_kit::Item::action("cam:move_down", tr!("ui.cam.move_down"), ""), RowAction::Run("cam.operation.move", params)));
    }
    menu.push((
        ui_kit::Item::action("cam:delete", tr!("ui.cam.delete"), "delete"),
        RowAction::Run("cam.operation.delete", json!({ "operation": id })),
    ));
    menu
}

/// How a toolpath rebuilt from an imported job is compared with its original.
pub(crate) const COMPARE_COMMAND: &str = "cam.operation.compare_import";

/// Why an operation of `setup`, as the program lists it, is off while its original imported
/// toolpath cuts; `None` for any other.
pub(crate) fn waits_for(setup: &Value, op: &Value) -> Option<WaitsFor> {
    let original = &op["imported"]["original"];
    let cuts = |o: &Value| o["id"] == *original && o["suppressed"] != true;
    if op["suppressed"] != true || op["imported"]["waits"] != true || !setup["operations"].as_array()?.iter().any(cuts) {
        return None;
    }
    // The compare takes 3-axis toolpaths only yet.
    Some(if op["kind"]["kind"] == "positional" { WaitsFor::You } else { WaitsFor::Compare })
}

/// What switches on a rebuilt toolpath that came in off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WaitsFor {
    Compare,
    You,
}

/// Compare With Original for an operation's right-click menu: only on one rebuilt from an
/// imported job whose original is still in the program.
pub(crate) fn compare_item(app: &SolveApp, id: &str) -> Option<(ui_kit::Item, RowAction)> {
    let program = &app.session.doc.manufacture;
    let (si, oi) = program.find_operation(id)?;
    let original = program.setups.get(si)?.operations.get(oi)?.imported.as_ref()?.original.as_deref()?;
    program.find_operation(original)?;
    let item = ui_kit::Item::action("cam:compare_import", tr!("cmd.cam.operation.compare_import"), "cam_locked");
    Some((item, RowAction::Run(COMPARE_COMMAND, json!({ "operation": id }))))
}

/// A compare worked out beside the window has come in. What it found shows with the toolpath's
/// other findings, so the toolpath is asked for again; a refusal says why in the panel.
pub(crate) fn compared(app: &mut SolveApp, params: &Value, answer: &Result<Value, String>) {
    let document = app.session.document_id.clone();
    let Some(w) = app.manufacture.as_mut().filter(|w| w.document == document) else { return };
    match answer {
        Ok(_) => {
            w.error = None;
            w.asked.push(params.clone());
        }
        Err(e) => w.error = Some(e.clone()),
    }
}

/// The right-click menu of an operation picked with others: what can be done to all of them at
/// once, the number of them beside each. `picked` is the picked operations;
/// `setup` is the right-clicked one's and `first` the first of them in it, where Simulate starts.
pub(crate) fn several_menu(picked: &[String], setup: &str, first: &str, suppressed: bool) -> Vec<(ui_kit::Item, RowAction)> {
    let Some((one, also)) = picked.split_first() else { return Vec::new() };
    let counted = |words: &str| format!("{words} ({})", picked.len());
    let suppress = if suppressed { tr!("ui.cam.unsuppress") } else { tr!("ui.cam.suppress") };
    vec![
        (
            ui_kit::Item::action("cam:generate", &counted(tr!("ui.cam.generate")), "cam_generate"),
            RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "operation": one, "also": also })),
        ),
        // One playback runs through the setup, so it starts at the first of them.
        (
            ui_kit::Item::action("cam:simulate", tr!("manufacture.output.simulate"), "cam_simulate"),
            RowAction::Simulate { setup: setup.into(), operation: Some(first.into()) },
        ),
        (
            ui_kit::Item::action("cam:suppress", &counted(suppress), "suppress"),
            RowAction::Run("cam.operation.update", json!({ "operation": one, "also": also, "suppressed": !suppressed })),
        ),
        (
            ui_kit::Item::action("cam:delete", &counted(tr!("ui.cam.delete")), "delete"),
            RowAction::Run("cam.operation.delete", json!({ "operation": one, "also": also })),
        ),
    ]
}

/// The row's menu, when it is open: what was picked in it.
fn row_menu(response: &egui::Response, menu: Vec<(ui_kit::Item, RowAction)>) -> Option<RowAction> {
    if !ui_kit::Menu::context_active(response) {
        return None;
    }
    let items: Vec<ui_kit::Item> = menu.iter().map(|(item, _)| item.clone()).collect();
    let picked = ui_kit::Menu::context_items(response, &items)?;
    menu.into_iter().find(|(item, _)| item.id == picked.id).map(|(_, action)| action)
}

/// Do what a row asked for: open a form, or leave a command in `run`.
pub(crate) fn row_action(app: &mut SolveApp, program: &Value, w: &mut ManufactureWindow, action: RowAction, run: &mut Option<(&'static str, Value)>) {
    match action {
        RowAction::EditSetup(id) => {
            let setups = program["setups"].as_array().cloned().unwrap_or_default();
            if let Some(s) = setups.iter().find(|s| s["id"] == id.as_str()) {
                let shop = shop_defaults(app);
                w.open_form(Form::Setup(Box::new(edit_setup_form(app, program, s).seeded(&app.session.doc, shop))));
            }
        }
        RowAction::NewOperation(setup) => {
            w.pick = Some(Pick::Setup(setup.clone()));
            if program["tools"].as_array().is_none_or(Vec::is_empty) {
                w.error = Some(tr!("ui.cam.no_tools").to_string());
            } else {
                let shop = shop_defaults(app);
                let mut form = crate::manufacture_operation_form::OperationForm::new(
                    &app.session.doc,
                    program,
                    &setup,
                    crate::manufacture_operation_form::StrategyChoice::Face,
                )
                .seeded(&app.session.doc, program, shop);
                form.choosing = crate::manufacture_operation_layout::Choosing::First;
                w.open_form(Form::Operation(Box::new(form)));
            }
        }
        RowAction::SaveTemplate(setup) => {
            let name = program["setups"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == *setup)
                .map(|s| text(&s["name"]).to_string())
                .unwrap_or_default();
            w.open_form(Form::SaveTemplate(Box::new(crate::manufacture_templates::SaveTemplateForm { setup, name, ..Default::default() })));
        }
        RowAction::NewManual { setup, after } => {
            w.pick = Some(match &after {
                Some(op) => Pick::Operation(op.clone()),
                None => Pick::Setup(setup.clone()),
            });
            let form = crate::manufacture_manual_form::ManualForm::new(&app.session.doc, program, &setup, after.as_deref());
            w.open_form(Form::Manual(Box::new(form)));
        }
        RowAction::EditOperation(id) => {
            w.error = None;
            // A Manual NC entry has its own short form.
            let form = match crate::manufacture_manual_form::ManualForm::edit(&app.session.doc, program, &id) {
                Some(f) => Some(Form::Manual(Box::new(f))),
                None => crate::manufacture_operation_form::OperationForm::edit(&app.session.doc, program, &id).map(|f| Form::Operation(Box::new(f))),
            };
            match form {
                Some(form) => w.open_form(form),
                None => w.form = None,
            }
        }
        RowAction::Run(id, params) => *run = Some((id, params)),
        RowAction::PostProgram { program, post_as } => match crate::manufacture_nc_program::first_asked(app, "", Some(&program), Some(&program)) {
            Some((form, why)) => {
                w.open_form(Form::Program(Box::new(form)));
                w.error = why;
            }
            None => crate::manufacture_actions::post_program(app, &program, post_as),
        },
        RowAction::EditProgram(id) => {
            if let Some(form) = crate::manufacture_nc_program::ProgramForm::edit(app, &id) {
                w.open_form(Form::Program(Box::new(form)));
            }
        }
        RowAction::ShowFile(path) => crate::manufacture_nc_program::show_file(app, &path),
        // Opens the playback, which needs the app to change: done where the tree is drawn.
        RowAction::Simulate { .. } => {}
    }
}

/// Sizes in the design's unit, as the shop writes them: `4.5 in x 2.25 in x 1 in`.
fn sizes_shown(app: &SolveApp, mm: impl Iterator<Item = f64>) -> String {
    mm.map(|v| crate::length_input::shown(&app.session.doc, v)).collect::<Vec<_>>().join(" x ")
}

/// A line about a setup, and whether it is red (the person must act on it).
pub(crate) type SetupLine = (String, bool);

/// The lines of [`setup_warnings`], and the design (its session and revision) they were worked out for.
type SetupWarnings = ((u64, u64), std::sync::Arc<Vec<Vec<SetupLine>>>);

/// What there is to say of each setup's zero, stock and saved heights, in the program's order: a
/// mark on the setup's row, with a list a click opens (Verify Vera, 2026-12-23: a zero that is off its
/// picks belongs on the setup in the tree, not only in its form; George, 2026-12-23: warnings in a
/// list opened with a click). Worked out once per change to the design; while it is being dragged
/// or sketched the last lines stay.
pub(crate) fn setup_warnings(app: &SolveApp, ctx: &egui::Context) -> std::sync::Arc<Vec<Vec<SetupLine>>> {
    use solidcraft_engine::cmd::manufacture_stock_follow::standing;
    use solidcraft_engine::cmd::manufacture_zero::ZeroCheck;
    use solidcraft_engine::doc::manufacture::model::SetupFinding;
    let id = egui::Id::unique("sc_cam_setup_warnings");
    let now = (app.session.uid, app.session.work_revision());
    let last = ctx.data(|d| d.get_temp::<SetupWarnings>(id)).filter(|(was, _)| was.0 == now.0);
    if let Some((was, lines)) = &last
        && *was == now
    {
        return lines.clone();
    }
    let shown = |mm: f64| crate::length_input::shown(&app.session.doc, mm);
    let mut all = Vec::new();
    for setup in &app.session.doc.manufacture.setups {
        let Some((stock, zero)) = standing(&app.session, setup) else {
            return last.map(|(_, lines)| lines).unwrap_or_default();
        };
        let mut lines = Vec::new();
        match zero {
            ZeroCheck::Holds => {}
            ZeroCheck::Moved { by } => {
                lines.push((tr!("ui.cam.setup_zero_off", by = &shown(by), button = tr!("ui.cam.zero_again")).to_string(), true))
            }
            ZeroCheck::Unresolved(why) => lines.push((tr!("ui.cam.zero_unread", why = &why).to_string(), true)),
        }
        match stock {
            Some(SetupFinding::PartPastStock { by }) => lines.push((tr!("ui.cam.setup_part_past_stock", by = &shown(by)).to_string(), true)),
            Some(SetupFinding::StockBehind { has, wants, why }) => {
                let (has, wants) = (sizes_shown(app, has.into_iter()), sizes_shown(app, wants.into_iter()));
                let words = if why.is_empty() {
                    tr!("ui.cam.setup_stock_behind", has = &has, wants = &wants).to_string()
                } else {
                    tr!("ui.cam.setup_stock_behind_why", has = &has, wants = &wants, why = &why).to_string()
                };
                lines.push((words, true));
            }
            _ => {}
        }
        for f in &setup.findings {
            match f {
                SetupFinding::OperationsNotFollowed { operations, .. } => {
                    lines.push((tr!("ui.cam.setup_not_followed", count = &operations.len().to_string()).to_string(), true));
                }
                SetupFinding::StockCaughtUp { from, to } => {
                    let (from, to) = (sizes_shown(app, from.iter().copied()), sizes_shown(app, to.iter().copied()));
                    lines.push((tr!("ui.cam.setup_stock_caught_up", from = &from, to = &to).to_string(), false));
                }
                _ => {}
            }
        }
        all.push(lines);
    }
    let all = std::sync::Arc::new(all);
    ctx.data_mut(|d| d.insert_temp::<SetupWarnings>(id, (now, all.clone())));
    all
}

/// The mark at the end of a setup's row that says something is off with its stock or zero, where
/// an operation's row has its check mark: no line of its own, so the rows below keep their place.
/// Its words on hover, and in a list a click opens.
fn setup_mark(ui: &egui::Ui, row: &egui::Response, lines: &[SetupLine], id: &str) {
    if lines.is_empty() {
        return;
    }
    let size = ui_kit::row_height() * 0.7;
    let at = egui::Rect::from_center_size(egui::pos2(row.rect.right() - size * 0.6, row.rect.center().y), egui::vec2(size, size));
    if lines.iter().any(|(_, red)| *red) {
        crate::icons::paint_icon(ui.painter(), at, "warning", 1.0);
    } else {
        ui.painter().circle_filled(at.center(), size * 0.2, solidcraft_theme::Tokens::get().accent);
    }
    crate::scenario::publish_target(&format!("cam:setup-mark:{id}"), at);
    let mark = ui.interact(at, ui.scope_id().with(("cam_setup_mark", id)), egui::Sense::click());
    let list: Vec<ui_kit::Item> = lines.iter().map(|(words, _)| ui_kit::Item::heading(words)).collect();
    ui_kit::Menu::button_items(&mark, &list);
    mark.on_hover_text(lines.iter().map(|(words, _)| words.as_str()).collect::<Vec<_>>().join("\n"));
}

/// Clear on each side of a row's cut time, points.
const TIME_GAP: f32 = 6.0;

/// A cut time as a row shows it.
fn cut_time_galley(ui: &egui::Ui, time: &str) -> std::sync::Arc<egui::Galley> {
    let t = solidcraft_theme::Tokens::get();
    ui.painter().layout_no_wrap(time.to_string(), egui::FontId::proportional(t.font_label), t.form_ink)
}

/// The room a row's cut time takes before its marks, points.
fn cut_time_room(ui: &egui::Ui, time: Option<&crate::manufacture_toolpath_view::CutTimeLine>) -> f32 {
    time.map_or(0.0, |time| cut_time_galley(ui, &time.short).size().x + 2.0 * TIME_GAP)
}

/// Draws how long a row's toolpaths cut for, before its marks (`marks` wide), where it reads
/// without picking the row or hovering it (George, 2026-12-24). What it counts is on hover.
fn cut_time_mark(
    ui: &egui::Ui,
    row: egui::Response,
    marks: f32,
    key: &str,
    time: Option<&crate::manufacture_toolpath_view::CutTimeLine>,
) -> egui::Response {
    let Some(time) = time else { return row };
    let galley = cut_time_galley(ui, &time.short);
    let at = egui::pos2(row.rect.right() - marks - TIME_GAP - galley.size().x, row.rect.center().y - galley.size().y / 2.0);
    crate::scenario::publish_target(&format!("cam:cut-time:{key}"), egui::Rect::from_min_size(at, galley.size()));
    ui.painter().galley(at, galley, solidcraft_theme::Tokens::get().form_ink);
    row.on_hover_text(&time.words)
}

/// Which list a click on a row's count asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowList {
    /// What Simulate and Post found in the setup.
    Found,
    /// What the toolpath's own making gave.
    Own,
}

/// What stands at the end of a toolpath's row: how many problems it has in red, and how many
/// warnings in yellow, each only when there are some; with neither, a green check once the
/// background check has looked at all of it, and a ring while it is at it. A Generate or a check that ends changes the marks and
/// never moves a row, which a line under it did.
struct Marks {
    /// How many problems the background check found in it as it is now.
    found: usize,
    /// What its own making gave: red where some of the work was not done or not checked.
    own: crate::manufacture_warnings::Counts,
    /// What the background check says of it; none when it has not looked at it as it is now.
    check: Option<RowCheck>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowCheck {
    /// Being checked now.
    Checking,
    /// Checked as it is now, with nothing found and nothing left unchecked.
    Clear,
}

impl Marks {
    /// Clear between the marks, and between them and what stands before them.
    const GAP: f32 = TIME_GAP;

    /// How many problems it has. The two kinds are never the same problem twice: what the making
    /// left undone is not among what the check counts.
    fn red(&self) -> usize {
        self.found + self.own.red
    }

    /// The room they take, points: a name gets the rest of the row.
    fn room(&self, ui: &egui::Ui) -> f32 {
        let width = |n: usize| if n > 0 { count_galley(ui, n, egui::Color32::PLACEHOLDER).size().x + Self::GAP } else { 0.0 };
        let check = if self.shown_check().is_some() { Self::check_side() + Self::GAP } else { 0.0 };
        width(self.red()) + width(self.own.other) + check
    }

    /// The check's mark that stands there: never beside a count.
    fn shown_check(&self) -> Option<RowCheck> {
        self.check.filter(|_| self.red() == 0 && self.own.other == 0)
    }

    /// The check mark's side, points.
    fn check_side() -> f32 {
        solidcraft_theme::Tokens::get().space_14
    }

    /// Draws them at the end of `row`; the list a click asked for.
    fn show(&self, ui: &egui::Ui, row: egui::Rect, key: &str) -> Option<RowList> {
        let t = solidcraft_theme::Tokens::get();
        let mut asked = None;
        let mut right = row.right() - 0.5 * Self::GAP;
        if let Some(check) = self.shown_check() {
            let side = Self::check_side();
            let spot = egui::Rect::from_center_size(egui::pos2(right - 0.5 * side, row.center().y), egui::Vec2::splat(side));
            let (target, words) = match check {
                RowCheck::Clear => {
                    ui_kit::icons::paint_ink(ui.painter(), spot, "check", t.form_success);
                    ("checked", tr!("ui.cam.row_checked"))
                }
                RowCheck::Checking => {
                    ui.painter().circle_stroke(spot.center(), side / 2.0 - t.space_2, egui::Stroke::new(1.5, t.form_ink));
                    ("checking", tr!("ui.cam.row_checking"))
                }
            };
            crate::scenario::publish_target(&format!("cam:{target}:{key}"), spot);
            ui.interact(spot, ui.scope_id().with(("cam_checked_mark", key)), egui::Sense::hover()).on_hover_text(words);
        }
        if self.red() > 0 {
            let spot = row_count(ui, row, right, self.red(), t.error);
            crate::scenario::publish_target(&format!("cam:problems:{key}"), spot);
            let mut mark = ui.interact(spot, ui.scope_id().with(("cam_problems_mark", key)), egui::Sense::click());
            if self.found > 0 {
                mark = mark.on_hover_text(tr!("manufacture.output.operation_problems", count = &self.found.to_string()));
            }
            // What of it its own making left undone or not checked.
            if self.own.red > 0
                && let Some((words, _)) = crate::manufacture_warnings::summary(self.own)
            {
                mark = mark.on_hover_text(words);
            }
            if mark.on_hover_text(tr!("ui.cam.warnings.open_tip")).clicked() {
                asked = Some(if self.found > 0 { RowList::Found } else { RowList::Own });
            }
            right = spot.left() - 0.5 * Self::GAP;
        }
        if self.own.other > 0 {
            let spot = row_count(ui, row, right, self.own.other, t.warning);
            crate::scenario::publish_target(&format!("cam:warnings:{key}"), spot);
            let mark = ui.interact(spot, ui.scope_id().with(("cam_warnings_mark", key)), egui::Sense::click());
            let words = tr!("ui.cam.findings_count", count = &self.own.other.to_string());
            if mark.on_hover_text(words).on_hover_text(tr!("ui.cam.warnings.open_tip")).clicked() {
                asked = Some(RowList::Own);
            }
        }
        asked
    }
}

/// The most problems or warnings a toolpath's row counts out: more reads "99+", and the list has
/// them all.
const MOST_COUNTED: usize = 99;

/// A row's count as it is drawn, in `ink`.
fn count_galley(ui: &egui::Ui, count: usize, ink: egui::Color32) -> std::sync::Arc<egui::Galley> {
    let font = ui_kit::type_face::semibold(solidcraft_theme::Tokens::get().font_label);
    let words = if count > MOST_COUNTED { format!("{MOST_COUNTED}+") } else { count.to_string() };
    ui.painter().layout_no_wrap(words, font, ink)
}

/// Paints `count` in `ink` in a toolpath's row `row`, its right end at `right`; the place it takes.
fn row_count(ui: &egui::Ui, row: egui::Rect, right: f32, count: usize, ink: egui::Color32) -> egui::Rect {
    let galley = count_galley(ui, count, ink);
    let left = right - galley.size().x;
    ui.painter().galley(egui::pos2(left, row.center().y - galley.size().y / 2.0), galley, ink);
    egui::Rect::from_x_y_ranges(left - 3.0..=right + 3.0, row.y_range())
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
    let warned = setup_warnings(app, ui.ctx());
    let made = crate::manufacture_toolpath_view::Made::of(app);
    let mut asked = None;
    // A drag that picks started on one of this frame's rows, and the operations' rows it can cross.
    let mut sweep_from = false;
    let mut rows: Vec<(String, egui::Rect)> = Vec::new();
    // Every row's place for a drop: (rect, setup, slot above it, slot below it).
    let mut drops: Vec<DropRow> = Vec::new();
    let order: Vec<&str> = setups.iter().flat_map(|s| s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str())).collect();
    // Picks of operations that are gone (deleted, undone) are let go.
    w.also.retain(|o| order.contains(&o.as_str()));
    if matches!(&w.pick, Some(Pick::Operation(o)) if !order.contains(&o.as_str())) {
        w.pick = (!w.also.is_empty()).then(|| Pick::Operation(w.also.remove(0)));
    }
    // A picked NC program is let go with its setup, and once it is gone.
    let nc_setup = w.nc.as_deref().and_then(|id| crate::manufacture_nc_program::find(app, id)).map(|p| Pick::Setup(p.setup.clone()));
    if nc_setup.is_none() || w.pick != nc_setup {
        w.nc = None;
    }
    let nc_rows = solidcraft_engine::cmd::manufacture_nc_program::program_rows(&app.session);
    let op_count = |s: &Value| s["operations"].as_array().map_or(0, Vec::len);
    for (si, s) in setups.iter().enumerate() {
        let id = text(&s["id"]).to_string();
        let picked = w.pick == Some(Pick::Setup(id.clone()));
        let lines = warned.get(si).map_or(&[][..], Vec::as_slice);
        let mark = if lines.is_empty() { 0.0 } else { ui_kit::row_height() };
        // A Manual NC entry has no moves to add up.
        let cuts = |o: &&Value| o["suppressed"] != true && o["kind"]["strategy"] != "manual_nc";
        let live: Vec<&str> = s["operations"].as_array().into_iter().flatten().filter(cuts).filter_map(|o| o["id"].as_str()).collect();
        let cut_time = made.cut_time(&live);
        let time_room = cut_time_room(ui, cut_time.as_ref());
        // A posted program of it that is out of date is seen on its row, folded or not.
        let out_of_date = crate::manufacture_out_of_date::of_setup(app, &nc_rows, &id);
        let out_room = if out_of_date.is_empty() { 0.0 } else { crate::manufacture_out_of_date::room() };
        let row = tree_row(ui, &id, "cam_setup", &setup_line(program, s), picked, false, indent, mark + time_room + out_room);
        let mut row = cut_time_mark(ui, row, mark, &id, cut_time.as_ref());
        if !out_of_date.is_empty() {
            let at = egui::pos2(row.rect.right() - mark - time_room - out_room / 2.0, row.rect.center().y);
            crate::manufacture_out_of_date::mark(ui.painter(), at, ui_kit::row_height() * 0.48, solidcraft_theme::Tokens::get().warning);
            solidcraft_ui_registry::publish_handle(&format!("cam:{id}:out-of-date"), at);
            row = row.on_hover_text(crate::manufacture_out_of_date::all_words(&out_of_date, text(&s["name"])));
        }
        setup_mark(ui, &row, lines, &id);
        // The arrow before a setup folds its operations away and back.
        let open = !w.folded.contains(&id);
        let at = egui::Rect::from_min_size(row.rect.left_top(), egui::vec2(indent, row.rect.height()));
        let label = tr!("ui.cam.fold_setup");
        let arrow = ui.push_id(("cam_fold", &id), |ui| crate::ui_kit::disclosure_button_at(ui, at, open, label)).inner;
        solidcraft_ui_registry::publish_handle(&format!("cam:fold:{id}"), arrow.rect.center());
        if arrow.clicked() {
            if open {
                w.folded.push(id.clone());
            } else {
                w.folded.retain(|f| *f != id);
            }
        }
        if row.clicked() || row.secondary_clicked() {
            (w.pick, w.nc) = (Some(Pick::Setup(id.clone())), None);
            w.also.clear();
        }
        // A setup is not dragged anywhere, so a drag from its row picks operations.
        if row.drag_started_by(egui::PointerButton::Primary) {
            sweep_from = true;
        }
        if row.double_clicked() {
            asked = Some(RowAction::EditSetup(id.clone()));
        }
        if let Some(a) = row_menu(&row, setup_menu(&id)) {
            asked = Some(a);
        }
        // A zero that followed an earlier setup's says so under the setup, until it is saved.
        for f in s["findings"].as_array().into_iter().flatten().filter(|f| f["kind"] == "zero_followed") {
            let by = crate::length_input::shown(&app.session.doc, f["by"].as_f64().unwrap_or_default());
            let words = tr!("ui.cam.zero_followed", from = f["from"].as_str().unwrap_or_default(), by = &by);
            ui.horizontal(|ui| {
                ui.add_space(indent * 2.0);
                ui_kit::text(ui, &words, ui_kit::Text::Note(&format!("cam_zero_followed_{id}")));
            });
        }
        let ops: Vec<&str> = s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()).collect();
        // Above a setup's row is the end of the setup before it; below it, this setup's start.
        let above = match si.checked_sub(1) {
            Some(prev) => (prev, setups.get(prev).map_or(0, op_count)),
            None => (si, 0),
        };
        if !open {
            // A folded setup takes a drop at its end.
            drops.push((row.rect, above, (si, op_count(s))));
            continue;
        }
        drops.push((row.rect, above, (si, 0)));
        for (oi, op) in s["operations"].as_array().into_iter().flatten().enumerate() {
            let oid = text(&op["id"]).to_string();
            let label = operation_line(program, op);
            let picked = w.pick == Some(Pick::Operation(oid.clone())) || w.also.contains(&oid);
            let suppressed = op["suppressed"] == true;
            // Gone while it is made again: the time of moves on their way out is no use.
            let making = crate::manufacture_making::making(app, &oid);
            let cut_time = if suppressed || making { None } else { made.cut_time(&[oid.as_str()]) };
            let check = if suppressed || making {
                None
            } else if crate::manufacture_actions::operation_checking(app, &oid) {
                Some(RowCheck::Checking)
            } else {
                crate::manufacture_actions::operation_clear(app, &oid).then_some(RowCheck::Clear)
            };
            // Nor what the last making gave, while it is made again.
            let marks = Marks {
                found: if suppressed { 0 } else { crate::manufacture_actions::operation_problems(app, &oid) },
                own: if suppressed || making { Default::default() } else { made.warnings(&oid) },
                check,
            };
            let mark = marks.room(ui);
            let room = mark + cut_time_room(ui, cut_time.as_ref());
            let row = tree_row(ui, &oid, operation_icon(op), &label, picked, suppressed, indent * 2.0, room);
            if let Some(list) = marks.show(ui, row.rect, &oid) {
                use crate::manufacture_warnings::Of;
                w.pick = Some(Pick::Operation(oid.clone()));
                let of = if list == RowList::Found { Of::Output(id.clone()) } else { Of::Operation(oid.clone()) };
                crate::manufacture_warnings::open(app, ui.ctx(), of);
            }
            let row = cut_time_mark(ui, row, mark, &oid, cut_time.as_ref());
            // One of several picked: its menu is for all of them.
            let together = picked_operations(w);
            let several = together.len() > 1 && together.contains(&oid);
            drops.push((row.rect, (si, oi), (si, oi + 1)));
            rows.push((oid.clone(), row.rect));
            if row.clicked() || (row.secondary_clicked() && !several) {
                // A right-click on a row that is not picked acts on it alone, and shows that by
                // picking it.
                let how = match ui.input(|i| (i.modifiers.command, i.modifiers.shift)) {
                    _ if row.secondary_clicked() => PickHow::One,
                    (_, true) => PickHow::Range,
                    (true, false) => PickHow::Toggle,
                    _ => PickHow::One,
                };
                pick_operation(w, &oid, how, &order);
            }
            let name = name_part(ui, &label, row.rect, indent * 2.0);
            let on_name = |p: Option<egui::Pos2>| p.is_some_and(|p| name.contains(p));
            if w.drag.is_none() && w.sweep.is_none() && row.hovered() && on_name(ui.input(|i| i.pointer.hover_pos())) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            // A drag that starts on the name moves the operation; beside it, or with Ctrl or Shift
            // held, it picks every operation it crosses.
            let started = row.drag_started_by(egui::PointerButton::Primary);
            let picks = started && (ui.input(|i| i.modifiers.command || i.modifiers.shift) || !on_name(ui.input(|i| i.pointer.press_origin())));
            if picks {
                sweep_from = true;
            } else if started {
                let picked = picked_operations(w);
                let mut moving = if picked.contains(&oid) { picked } else { vec![oid.clone()] };
                moving.sort_by_key(|id| order.iter().position(|o| o == id));
                w.drag = Some(moving);
            }
            if row.double_clicked() {
                asked = Some(RowAction::EditOperation(oid.clone()));
            }
            let menu = if several {
                let first = ops.iter().find(|o| together.iter().any(|t| t == *o)).copied().unwrap_or(&oid);
                several_menu(&together, &id, first, suppressed)
            } else {
                let mut menu = operation_menu(&oid, &id, suppressed, &ops);
                // After Edit, Generate and Simulate.
                menu.splice(3..3, compare_item(app, &oid));
                menu
            };
            if let Some(a) = row_menu(&row, menu) {
                asked = Some(a);
            }
            // While Generate makes it, how far along.
            if let Some(state) = crate::manufacture_making::row(app, &oid) {
                let line = match state {
                    Some(done) => {
                        let seconds = crate::manufacture_making::seconds(app, &oid);
                        crate::manufacture_generate::generating_words(ui.ctx(), done, seconds)
                    }
                    None => waiting_text(app, program, &oid),
                };
                ui.horizontal(|ui| {
                    ui.add_space(indent * 2.0);
                    ui_kit::text(ui, &line, ui_kit::Text::Note(&format!("cam_generating_{oid}")));
                });
            }
            if crate::manufacture_making::stopped(app, &oid) && !made.has(&oid) && !suppressed {
                ui.horizontal(|ui| {
                    ui.add_space(indent * 2.0);
                    ui_kit::text(ui, tr!("ui.cam.generate_stopped_row"), ui_kit::Text::Note(&format!("cam_stopped_{oid}")));
                });
            }
            // Why it could not be made, once it is not being made again.
            if !made.has(&oid)
                && let Some(why) = crate::manufacture_making::failed(app, &oid)
                && crate::manufacture_toolpath_view::failure_line(ui, &oid, why, indent * 3.0)
            {
                w.pick = Some(Pick::Operation(oid.clone()));
            }
            if let Some(waits) = waits_for(s, op) {
                let (words, about) = match waits {
                    WaitsFor::Compare => (tr!("ui.cam.waits_for_compare"), tr!("ui.cam.waits_for_compare.about")),
                    WaitsFor::You => (tr!("ui.cam.waits_for_you"), tr!("ui.cam.waits_for_you.about")),
                };
                ui.horizontal(|ui| {
                    ui.add_space(indent * 2.0);
                    ui_kit::text(ui, words, ui_kit::Text::Note(&format!("cam_waits_{oid}"))).on_hover_text(about);
                });
            }
        }
        let programs = crate::manufacture_nc_program::show_rows(app, ui, &nc_rows, &id, w.nc.as_deref());
        if programs.picked.is_some() {
            (w.pick, w.nc) = (Some(Pick::Setup(id.clone())), programs.picked);
            w.also.clear();
        }
        asked = programs.action.or(asked);
    }
    // The space under the last row, where a drag up over the rows can start.
    if !rows.is_empty() {
        let (under, space) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ui_kit::row_height()), egui::Sense::drag());
        solidcraft_ui_registry::publish_handle("cam:under", under.center());
        sweep_from |= space.drag_started_by(egui::PointerButton::Primary);
    }
    drag_operations(ui, &setups, &drops, w, run);
    let top = drops.first().map(|d| d.0.left_top());
    if let (true, Some(top), Some(from)) = (sweep_from, top, ui.input(|i| i.pointer.press_origin())) {
        let adding = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        w.sweep = Some(Sweep { from: from - top, before: (w.pick.clone(), w.also.clone()), adding });
    }
    sweep_operations(ui, top, &rows, w);
    let picked_operation = match &w.pick {
        Some(Pick::Operation(id)) => Some(id.clone()),
        _ => None,
    };
    // The stock is shown after the picked operation; with a setup picked, after its last
    // operation; with nothing picked, after the last operation of the program. So the stock
    // shows as soon as there is an operation, without a pick (George, 2026-12-07).
    let last_live = |s: &Value| {
        s["operations"].as_array().into_iter().flatten().rev().find(|o| o["suppressed"] != true).and_then(|o| o["id"].as_str()).map(str::to_string)
    };
    let stock_after = match &w.pick {
        Some(Pick::Operation(id)) => Some(id.clone()),
        Some(Pick::Setup(id)) => setups.iter().find(|s| s["id"].as_str() == Some(id.as_str())).and_then(last_live),
        _ => setups.iter().rev().find_map(last_live),
    };
    crate::manufacture_toolpath_view::set_picked(ui.ctx(), picked_operation);
    // Not while a drag is still picking: each row it crosses would start the stock over.
    if w.sweep.is_none() {
        crate::manufacture_stock_view::tick(app, ui.ctx(), stock_after, crate::manufacture_making::busy(app));
    }
    match asked {
        Some(RowAction::Simulate { setup, operation }) => {
            crate::manufacture_actions::simulate_from(app, ui.ctx(), &setup, operation.as_deref());
        }
        Some(a) => row_action(app, program, w, a, run),
        None => {}
    }
    // The Generate being made: which operation, how far, and Stop beside it.
    if let Some((now, held)) = crate::manufacture_making::progress(app) {
        let name = |op: &str| operations(program).find(|(_, o)| o["id"] == op).map_or(op.to_string(), |(_, o)| text(&o["name"]).to_string());
        let line = if held {
            // Not "0%": it says what it waits for.
            Some(tr!("ui.cam.generate_held").to_string())
        } else if now.working.is_empty() {
            None
        } else {
            let line = crate::manufacture_generate::progress_text(&now, name);
            Some(crate::manufacture_generate::with_memory(line, solidcraft_engine::cmd::manufacture_memory::slowed()))
        };
        let mut stop = false;
        ui.horizontal_wrapped(|ui| {
            let button = crate::ui_kit::button(ui, tr!("ui.cam.stop_generate"), crate::ui_kit::Button::Enabled(true));
            crate::scenario::publish_target("cam:generate-stop", button.rect);
            stop = button.clicked();
            if let Some(line) = line {
                ui_kit::text(ui, &line, ui_kit::Text::Note("cam_generating"));
            }
        });
        if stop {
            // For the Generates waiting behind this one too, and nothing is made again by itself.
            w.asked.clear();
            w.live.took_over = None;
            crate::manufacture_making::stop(app, ui.ctx());
        }
    } else if let count @ 1.. = crate::manufacture_making::left_unmade(app).len() {
        ui_kit::text(ui, &tr!("ui.cam.generate_stopped", count = &count.to_string()), ui_kit::Text::Note("cam_generate_stopped"));
    }
    if crate::manufacture_stopping::any() {
        if let Some(s) = crate::manufacture_stopping::still() {
            let line = tr!("ui.cam.still_ending", time = &crate::manufacture_toolpath_view::time_text(s.floor()));
            ui_kit::text(ui, &line, ui_kit::Text::Note("cam_still_ending"));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    if w.live_on
        && let Some(line) = crate::manufacture_fixture_read::away_line(&app.session)
    {
        ui_kit::text(ui, &line, ui_kit::Text::Note("cam_fixture_folder_away"));
    }
    // What goes with the buttons at the top ([`pinned`]), for the setup they act on. With several
    // setups and none picked a running Simulate or Post keeps its line and Stop.
    let target = target_setup(w, &setups);
    if !setups.is_empty() || app.manufacture_actions.running.is_some() {
        crate::manufacture_actions::show(app, ui, target.as_deref(), w.nc.as_deref());
    }
    // The simulation plays the same setup. Simulate opens it, so the playback has no button of
    // its own (George, 2026-12-08).
    crate::manufacture_playback_view::panel(app, ui, target.as_deref(), false);
    ui_kit::section(ui, "sc_cam_toolpaths", tr!("ui.cam.toolpaths"), true, |ui| {
        let mut shown = crate::manufacture_toolpath_view::shown(ui.ctx());
        if ui_kit::checkbox(ui, tr!("ui.cam.show_toolpaths"), &mut shown).changed() {
            crate::manufacture_toolpath_view::set_shown(ui.ctx(), shown);
        }
        ui_kit::checkbox(ui, tr!("ui.cam.colour_by_feed"), &mut w.feed_colours);
        crate::manufacture_toolpath_view::colour_key(app, ui);
        if ui_kit::checkbox(ui, tr!("ui.cam.live_toolpaths"), &mut w.live_on).on_hover_text(tr!("help.cam.live_toolpaths")).changed() {
            app.preferences.cam_live_toolpaths = w.live_on;
        }
        let mut stock = crate::manufacture_stock_view::shown(ui.ctx());
        if ui_kit::checkbox(ui, tr!("ui.cam.show_stock"), &mut stock).on_hover_text(tr!("help.cam.show_stock")).changed() {
            crate::manufacture_stock_view::set_shown(ui.ctx(), stock);
        }
        if let Some(note) = crate::manufacture_stock_view::status(ui.ctx()) {
            ui_kit::text(ui, &note, ui_kit::Text::Note("cam_stock_status"));
        }
    });
    crate::manufacture_print_rows::panel_section(app, ui);
    ui_kit::section(ui, "sc_cam_tools", tr!("ui.cam.tools"), false, |ui| {
        if tools.is_empty() {
            ui_kit::text(ui, tr!("ui.cam.no_tools"), ui_kit::Text::Note("cam_no_tools"));
        }
        egui::ScrollArea::vertical().id_salt("cam_tools").max_height(ui_kit::row_height() * 6.0).show(ui, |ui| {
            for t in &tools {
                ui.horizontal(|ui| {
                    let size = ui_kit::row_height() * 0.8;
                    let (at, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                    crate::icons::paint_icon(ui.painter(), at, "cam_tool", 1.0);
                    ui_kit::text(ui, &tool_line(app, t), ui_kit::Text::Cell);
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_open"), "list", true, false).clicked() {
                crate::manufacture_tools::open(app);
            }
            if ui_kit::icon_label_button(ui, tr!("ui.cam.import_tools"), "import", true, false).clicked() {
                *import = true;
            }
        });
    });
}

/// How a click on an operation picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickHow {
    /// A plain click: this one alone.
    One,
    /// Ctrl+click: add it, or take it out.
    Toggle,
    /// Shift+click: every operation from the picked one to this, in the program's `order`.
    Range,
}

/// Picks operation `id` as `how` says; `order` is every operation in the program's order.
fn pick_operation(w: &mut ManufactureWindow, id: &str, how: PickHow, order: &[&str]) {
    let anchor = match &w.pick {
        Some(Pick::Operation(a)) => order.iter().position(|o| o == a),
        _ => None,
    };
    let more = match how {
        PickHow::One => false,
        PickHow::Toggle => true,
        PickHow::Range => {
            if let (Some(a), Some(b)) = (anchor, order.iter().position(|o| *o == id)) {
                let (lo, hi) = (a.min(b), a.max(b));
                w.also = order[lo..=hi].iter().filter(|o| Some(a) != order.iter().position(|x| x == *o)).map(|o| (*o).to_string()).collect();
                return;
            }
            false
        }
    };
    if !more {
        w.pick = Some(Pick::Operation(id.to_string()));
        w.also.clear();
        return;
    }
    if w.pick == Some(Pick::Operation(id.to_string())) {
        w.pick = (!w.also.is_empty()).then(|| Pick::Operation(w.also.remove(0)));
    } else if let Some(i) = w.also.iter().position(|o| o == id) {
        w.also.remove(i);
    } else if matches!(w.pick, Some(Pick::Operation(_))) {
        w.also.push(id.to_string());
    } else {
        w.pick = Some(Pick::Operation(id.to_string()));
    }
}

/// The picked operations: `pick` first, then the others.
fn picked_operations(w: &ManufactureWindow) -> Vec<String> {
    let first = match &w.pick {
        Some(Pick::Operation(id)) => Some(id.clone()),
        _ => None,
    };
    first.into_iter().chain(w.also.iter().cloned()).collect()
}

/// The operations a drag from `a` to `b` crosses, of the tree's `rows`, in its order.
pub(crate) fn swept(rows: &[(String, egui::Rect)], a: f32, b: f32) -> Vec<String> {
    let (top, bottom) = (a.min(b), a.max(b));
    rows.iter().filter(|(_, r)| r.top() <= bottom && top < r.bottom()).map(|(id, _)| id.clone()).collect()
}

/// While a drag picks operations: every row between where it started and the pointer is picked
/// (and what was picked before, with Ctrl or Shift). Esc puts the picks back as they were.
/// `top` is the tree's top left corner this frame.
fn sweep_operations(ui: &mut egui::Ui, top: Option<egui::Pos2>, rows: &[(String, egui::Rect)], w: &mut ManufactureWindow) {
    let Some(sweep) = w.sweep.clone() else { return };
    let (Some(top), false) = (top, ui.input(|i| i.key_pressed(egui::Key::Escape))) else {
        (w.pick, w.also) = sweep.before;
        w.sweep = None;
        return;
    };
    let from = top + sweep.from;
    if let Some(to) = ui.input(|i| i.pointer.interact_pos()) {
        let mut picks = Vec::new();
        if sweep.adding {
            if let Some(Pick::Operation(id)) = &sweep.before.0 {
                picks.push(id.clone());
            }
            picks.extend(sweep.before.1.iter().cloned());
        }
        for id in swept(rows, from.y, to.y) {
            if !picks.contains(&id) {
                picks.push(id);
            }
        }
        let mut picks = picks.into_iter();
        w.pick = picks.next().map(Pick::Operation);
        w.also = picks.collect();
        let t = solidcraft_theme::Tokens::get();
        ui.painter().rect(
            egui::Rect::from_two_pos(from, to),
            0.0,
            t.accent.gamma_multiply(0.12),
            egui::Stroke::new(1.0, t.accent),
            egui::StrokeKind::Inside,
        );
        // Past the panel's edge the tree scrolls on under the drag.
        if !ui.clip_rect().y_range().contains(to.y) {
            ui.scroll_to_rect(egui::Rect::from_min_size(egui::pos2(from.x, to.y), egui::Vec2::splat(1.0)), None);
        }
    }
    // Ended by the button being up, so a release that never came (another window took the pointer)
    // ends it too.
    if !ui.input(|i| i.pointer.primary_down()) {
        w.sweep = None;
    } else {
        ui.ctx().request_repaint();
    }
}

/// While operations are dragged: a line where they would land; on release, one
/// `cam.operation.move` for all of them (one undo step). Esc cancels.
fn drag_operations(ui: &mut egui::Ui, setups: &[Value], drops: &[DropRow], w: &mut ManufactureWindow, run: &mut Option<(&'static str, Value)>) {
    let Some(moving) = w.drag.clone() else { return };
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        w.drag = None;
        return;
    }
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let target = pointer.and_then(|p| drop_slot(drops, p.y));
    if let Some((_, _, y)) = target {
        let x = drops.first().map_or(ui.max_rect().left(), |r| r.0.left());
        let line = egui::Stroke::new(2.0, solidcraft_theme::Tokens::get().accent);
        ui.painter().hline(x..=ui.max_rect().right(), y, line);
    }
    if !ui.input(|i| i.pointer.any_released()) {
        ui.ctx().request_repaint();
        return;
    }
    w.drag = None;
    let (Some((si, slot, _)), Some(first)) = (target, moving.first()) else { return };
    let Some(setup) = setups.get(si) else { return };
    let ops: Vec<&str> = setup["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()).collect();
    let before = drop_before(&ops, slot, &moving);
    // Dropped where they already are: nothing to do.
    let staying = moving.iter().all(|m| ops.contains(&m.as_str()));
    let place = ops.iter().position(|o| o == first);
    let after = place.map(|p| ops[p..].iter().find(|o| !moving.iter().any(|m| m == *o)).map(|o| (*o).to_string()));
    let together = place.is_some_and(|p| ops.get(p..p + moving.len()).is_some_and(|run| run.iter().zip(&moving).all(|(a, b)| a == b)));
    if staying && together && after == Some(before.clone()) {
        return;
    }
    let mut params = json!({"operation": first, "also": moving[1..], "setup": text(&setup["id"])});
    if let Some(b) = before {
        params["before"] = json!(b);
    }
    *run = Some(("cam.operation.move", params));
}

/// The bodies something selected stands for: its own body, or every body of a component's
/// placement. Empty for anything else.
fn bodies_of(app: &SolveApp, item: &solidcraft_engine::Sel) -> Vec<String> {
    use solidcraft_engine::Sel;
    match item {
        Sel::Face { body, .. } | Sel::Edge { body, .. } | Sel::Vertex { body, .. } | Sel::Body { name: body } => vec![body.clone()],
        Sel::Occurrence { path } => app.session.occurrence_bodies(path, true).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// A click in the view while the setup form waits for one (tool axis, X, zero): taken by the
/// form, and the selection cleared so the click does nothing else.
fn take_setup_click(app: &mut SolveApp, f: &mut SetupForm, error: &mut Option<String>) {
    // Picking the part or the stock takes bodies and components picked anywhere, the Browser too,
    // all that are selected at once.
    let pick = f.place.pick;
    if let Some(want @ (PickFor::Part | PickFor::Stock)) = pick {
        let picked: Vec<Vec<String>> = app.session.selection.iter().map(|item| bodies_of(app, item)).filter(|b| !b.is_empty()).collect();
        for bodies in &picked {
            if want == PickFor::Part { f.place.toggle_parts(bodies) } else { f.stock.toggle_picked(bodies) }
        }
        if !picked.is_empty() {
            let _ = app.run("select.set", json!({"items": []}));
        }
        return;
    }
    // Only a face or an edge is taken for the axes and zero: a body picked in the browser stays
    // selected.
    // Zero also takes a corner, construction geometry and a sketch's points and circles (George,
    // 2026-12-22).
    let zero = matches!(pick, Some(PickFor::Origin | PickFor::Zero | PickFor::Spot));
    let model = |item: &solidcraft_engine::Sel| {
        use solidcraft_engine::Sel;
        match item {
            Sel::Face { .. } | Sel::Edge { .. } => true,
            Sel::Vertex { .. } => zero,
            Sel::ConstructionPoint { .. }
            | Sel::Axis { .. }
            | Sel::Plane { .. }
            | Sel::SketchPoint { .. }
            | Sel::SketchCurve { .. }
            | Sel::ExternalSketchPoint { .. }
            | Sel::ExternalSketchCurve { .. } => zero,
            _ => false,
        }
    };
    if pick.is_none() || !app.session.selection.first().is_some_and(model) {
        return;
    }
    // A selected edge records its middle; the pointer still on it says where it was clicked,
    // which picks the corner and which way X runs.
    let item = app.session.selection.first().cloned().map(|item| match (&item, app.viewport.hover.as_ref()) {
        (solidcraft_engine::Sel::Edge { body, index, .. }, Some(crate::viewport::Hit::Edge { body: b, index: i, point, .. }))
            if body == b && index == i =>
        {
            solidcraft_engine::Sel::Edge { body: body.clone(), index: *index, point: *point }
        }
        // A sketch curve or point is selected by its id alone, which repeats from sketch to
        // sketch; the pointer still on it says which sketch it is of.
        (
            solidcraft_engine::Sel::SketchCurve { id, sketch: None } | solidcraft_engine::Sel::SketchPoint { id },
            Some(hit @ (crate::viewport::Hit::SketchCurve { id: over, .. } | crate::viewport::Hit::SketchPoint { id: over, .. })),
        ) if id == over => sketch_sel(hit).unwrap_or(item),
        (solidcraft_engine::Sel::SketchCurve { id, sketch: Some(sketch) }, _) => {
            solidcraft_engine::Sel::ExternalSketchCurve { sketch: *sketch, id: id.clone() }
        }
        _ => item,
    });
    if let Some(item) = item
        && let Err(e) = f.place.take_pick(&app.session, &item)
    {
        *error = Some(e);
    }
    let _ = app.run("select.set", json!({"items": []}));
}

/// A sketch point or curve under the pointer, naming its sketch.
fn sketch_sel(hit: &crate::viewport::Hit) -> Option<solidcraft_engine::Sel> {
    match hit {
        crate::viewport::Hit::SketchPoint { sketch, id, .. } => Some(solidcraft_engine::Sel::ExternalSketchPoint { sketch: *sketch, id: id.clone() }),
        crate::viewport::Hit::SketchCurve { sketch, id, .. } => Some(solidcraft_engine::Sel::ExternalSketchCurve { sketch: *sketch, id: id.clone() }),
        _ => None,
    }
}

/// The form's placement as it would be if the face or edge under the pointer were clicked now,
/// so the view and the words follow the pointer before the click.
fn hovered_placement(app: &SolveApp, f: &SetupForm) -> Option<crate::manufacture_setup::Placement> {
    // Hovering a body while picking the part or the stock changes nothing until it is clicked.
    if matches!(f.place.pick?, PickFor::Part | PickFor::Stock) {
        return None;
    }
    let item = match app.viewport.hover.as_ref()? {
        crate::viewport::Hit::Face { body, index, point, .. } => solidcraft_engine::Sel::Face { body: body.clone(), index: *index, point: *point },
        crate::viewport::Hit::Edge { body, index, point, .. } => solidcraft_engine::Sel::Edge { body: body.clone(), index: *index, point: *point },
        hit @ (crate::viewport::Hit::SketchPoint { .. } | crate::viewport::Hit::SketchCurve { .. }) => sketch_sel(hit)?,
        hit @ (crate::viewport::Hit::Vertex { .. }
        | crate::viewport::Hit::ConstructionPoint { .. }
        | crate::viewport::Hit::Axis { .. }
        | crate::viewport::Hit::Plane { .. }) => crate::viewport::hit_sel(hit)?,
        _ => return None,
    };
    let st = app.session.world_state().ok()?;
    let mut place = f.place.clone();
    place.take_click(&st, &item).ok()?;
    Some(place)
}

/// The setup's fixtures that have named places for zero, known as the setup knows them.
pub(crate) fn zero_fixtures(w: &crate::manufacture_workholding::WorkholdingFields) -> Vec<crate::manufacture_setup::ZeroFixture> {
    w.uses
        .iter()
        .map(|u| crate::manufacture_setup::ZeroFixture {
            id: u.def.id.clone(),
            name: u.def.name.clone(),
            datums: u.def.datums.iter().map(|d| (d.id.clone(), d.name.clone(), d.moves_with_jaw)).collect(),
        })
        .collect()
}

/// For a setup being edited whose zero was made from picks: what happened when the picks no
/// longer give the saved zero, in the shop's words; `None` while they hold.
fn zero_moved_words(app: &SolveApp, f: &mut SetupForm) -> Option<String> {
    use solidcraft_engine::cmd::manufacture_zero::{ZeroCheck, check_setup};
    f.place.zero_was.as_ref()?;
    let id = f.editing.clone()?;
    let key = (app.session.uid, app.session.work_revision(), id);
    if let Some((was, words)) = &f.zero_moved
        && *was == key
    {
        return words.clone();
    }
    let words = app.session.doc.manufacture.setup(&key.2).and_then(|setup| match check_setup(&app.session, setup) {
        ZeroCheck::Holds => None,
        ZeroCheck::Moved { by } => Some(tr!("ui.cam.zero_moved", by = &crate::length_input::shown(&app.session.doc, by)).to_string()),
        ZeroCheck::Unresolved(why) => Some(tr!("ui.cam.zero_unread", why = &why).to_string()),
    });
    f.zero_moved = Some((key, words.clone()));
    words
}

/// The parameters of `probe` with zero left where it is (an edit) or on the design's zero (a new
/// setup): the setup the zero picks are read against while they are being gathered.
fn params_without_picks(doc: &solidcraft_engine::doc::Document, probe: &SetupForm) -> Option<Value> {
    let mut bare = probe.clone();
    bare.place.origin = if bare.editing.is_some() { crate::manufacture_setup::Origin::AsSet } else { crate::manufacture_setup::Origin::Design };
    setup_params(doc, &bare).ok()
}

/// Asks the engine again what the form's zero picks give, when they or the setup changed.
fn refresh_zero_read(app: &SolveApp, f: &mut SetupForm) {
    let Some(picks) = f.place.zero_picks() else {
        f.zero_read = None;
        return;
    };
    let picks = &picks;
    let mut probe = f.clone();
    (probe.preview, probe.zero_read) = (None, None);
    if probe.machine.is_none() {
        probe.machine = probe.machines.first().map(|(id, _)| id.clone());
    }
    let Some(bare) = params_without_picks(&app.session.doc, &probe) else {
        f.zero_read = None;
        return;
    };
    if f.zero_read.as_ref().is_some_and(|(was, had, _)| *was == bare && had == picks) {
        return;
    }
    let read = serde_json::from_value::<Vec<solidcraft_engine::doc::manufacture::model::ZeroPick>>(Value::Array(picks.clone()))
        .ok()
        .and_then(|typed| solidcraft_engine::cmd::manufacture_zero::read(&app.session, &bare, &typed).ok());
    f.zero_read = Some((bare, picks.clone(), read));
}

/// Fills a fixed-size stock's boxes with the size of the stock around the part (George,
/// 2026-12-17: nothing starts blank; 2026-12-23: "the fixed size stock boxes have been blank"),
/// and keeps the ones it filled at it while the part, its direction or the extra around it
/// change. It reads only those, so nothing else in the form left unfinished (no zero picked yet, a
/// fixture that can't be placed) leaves the boxes blank.
fn follow_stock_sizes(app: &SolveApp, f: &mut SetupForm) {
    f.stock.note_held();
    let Some(around) = f.stock.stock_type().around() else { return };
    let mut probe = f.clone();
    probe.stock.kind = crate::manufacture_stock::index_of(around);
    (probe.preview, probe.zero_read) = (None, None);
    probe.workholding = crate::manufacture_workholding::new_fields();
    probe.offset = "G54".into();
    probe.offset_place.clone_from(&probe.offset_place_was);
    probe.op_number.clear();
    if probe.machine.is_none() {
        probe.machine = probe.machines.first().map(|(id, _)| id.clone());
    }
    let Some(params) = params_without_picks(&app.session.doc, &probe) else { return };
    // The bore follows a typed diameter, a tenon's width the blank across it, and a dovetail
    // blank's height its tenon, so those count too.
    // So does ProShop's answer, whenever the drive gives it.
    let s = &f.stock;
    let sizes = json!([s.kind, s.diameter, s.size, s.tenon_height, s.tenon_angle, s.tenon_along]);
    let from = json!([app.session.work_revision(), sizes, s.proshop.key(), params]);
    if f.stock.filled.from.as_ref() == Some(&from) {
        return;
    }
    let read =
        |params: &Value| solidcraft_engine::cmd::manufacture_pick::stock_of(&app.session, params).ok().and_then(|s| serde_json::to_value(s).ok());
    // The part on its own, for which way ProShop's block sits and whether the stock covers it;
    // the extra around it doesn't change that.
    let none = crate::length_input::shown(&app.session.doc, 0.0);
    for extra in [&mut probe.stock.side, &mut probe.stock.top, &mut probe.stock.bottom] {
        extra.clone_from(&none);
    }
    // Blank is no rounding; 0 is refused.
    probe.stock.round_to.clear();
    let part_from = params_without_picks(&app.session.doc, &probe).map(|p| json!([app.session.work_revision(), p]));
    if part_from.is_none() || f.stock.filled.part_from != part_from {
        f.stock.filled.part = part_from.as_ref().and_then(|p| read(&p[1])).as_ref().and_then(crate::manufacture_stock::part_size);
        f.stock.filled.part_from = part_from;
    }
    if let Some(stock) = read(&params) {
        crate::manufacture_stock::refill(&app.session.doc, &mut f.stock, &stock);
    }
    f.stock.filled.from = Some(from);
}

/// "From selection" picked as the stock: it starts from the bodies and components selected now,
/// or else the first body that isn't the part, and the next clicks add to it.
fn start_stock_selection(app: &mut SolveApp, f: &mut SetupForm) {
    if f.stock.picked.is_empty() {
        let selected: Vec<String> = app.session.selection.iter().flat_map(|item| bodies_of(app, item)).collect();
        let first = f.stock.bodies.iter().find(|b| !f.place.part.contains(b)).or(f.stock.bodies.first()).cloned();
        let start = if selected.is_empty() { first.into_iter().collect() } else { selected };
        if !start.is_empty() {
            f.stock.toggle_picked(&start);
        }
    }
    // Taken: left selected, it would count as the next click and come back out.
    let _ = app.run("select.set", json!({"items": []}));
    f.place.pick = Some(PickFor::Stock);
}

/// Works the drawn setup out again when the form's parameters changed.
fn refresh_preview(app: &SolveApp, f: &mut SetupForm, shown: Option<crate::manufacture_setup::Placement>) {
    refresh_zero_read(app, f);
    let mut probe = f.clone();
    if let Some(place) = shown {
        probe.place = place;
    }
    (probe.preview, probe.zero_read) = (None, None);
    // Save waits for a machine to be picked; the drawing doesn't.
    if probe.machine.is_none() {
        probe.machine = probe.machines.first().map(|(id, _)| id.clone());
    }
    // While the zero picks do not pin a point yet, the stock is still drawn, with zero where it
    // was.
    let Some(params) = setup_params(&app.session.doc, &probe).ok().or_else(|| params_without_picks(&app.session.doc, &probe)) else {
        f.preview = None;
        return;
    };
    // A fixture added to stand on the table gets its place from the setup the rest makes.
    if f.workholding.uses.iter().any(|u| u.place_beside.is_some()) {
        crate::manufacture_workholding::settle_places(app, &mut f.workholding, &params);
    }
    // The stock moved into another vise: the table stays as it stood.
    if f.workholding.hold.is_some() {
        crate::manufacture_workholding::settle_holder(app, &mut f.workholding, &params);
    }
    // The setup runs in the work offset of the vise holding the stock (as the engine makes it).
    if let Some(offset) = crate::manufacture_workholding::followed_offset(&mut f.workholding) {
        f.offset = offset;
    }
    if f.preview.as_ref().is_some_and(|(was, _)| *was == params) {
        return;
    }
    let mut made = solidcraft_engine::cmd::manufacture_pick::preview(&app.session, &params).ok();
    if made.is_none()
        && probe.place.zero_picks().is_some()
        && let Some(bare) = params_without_picks(&app.session.doc, &probe)
    {
        made = solidcraft_engine::cmd::manufacture_pick::preview(&app.session, &bare).ok();
    }
    f.preview = Some((params, made));
}

/// One part of the setup form under a header that folds it away. Folded, the header keeps
/// one line saying what the part holds; egui keeps each fold as it was left, form to form.
fn setup_part(ui: &mut egui::Ui, id: &str, title: &str, summary: &str, add: impl FnOnce(&mut egui::Ui)) {
    if ui_kit::section(ui, id, title, true, add).is_none() && !summary.is_empty() {
        ui_kit::text(ui, summary, ui_kit::Text::Note(id));
    }
}

/// The bodies being machined, as listed.
pub(crate) fn part_summary(p: &crate::manufacture_setup::Placement) -> String {
    p.part.join(", ")
}

/// The stock's type, then its typed sizes: "Fixed box: 4.00 x 3.00 x 1.00".
pub(crate) fn stock_summary(s: &crate::manufacture_stock::StockFields) -> String {
    use crate::manufacture_stock::StockType;
    let Some((t, key)) = crate::manufacture_stock::STOCK_TYPES.get(s.kind) else { return String::new() };
    let name = solidcraft_ui_text::tr_by_id(key).to_string();
    let typed = |v: &[&String]| v.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>();
    let sizes = match t {
        StockType::FixedBox | StockType::FixedDovetail => typed(&[&s.size[0], &s.size[1], &s.size[2]]).join(" x "),
        StockType::FixedCylinder => typed(&[&s.diameter, &s.length]).join(" x "),
        StockType::FixedTube => typed(&[&s.diameter, &s.inner_diameter, &s.length]).join(" x "),
        StockType::Body => s.picked.join(", "),
        StockType::FromSetup => s.setups.get(s.from_setup).map(|(_, n)| n.clone()).unwrap_or_default(),
        _ => typed(&[&s.side, &s.top, &s.bottom]).join(" / "),
    };
    if sizes.is_empty() { name } else { format!("{name}: {sizes}") }
}

/// The picked material, else what was typed.
pub(crate) fn material_summary(m: &crate::manufacture_material::MaterialFields) -> String {
    match m.pick.checked_sub(1).and_then(|i| m.list.get(i)) {
        Some(e) if !e.missing => e.name.clone(),
        _ => m.text.trim().to_string(),
    }
}

/// The fixtures from the library, then the design's bodies that are fixtures.
pub(crate) fn fixture_summary(w: &crate::manufacture_workholding::WorkholdingFields) -> String {
    w.uses.iter().map(|u| u.def.name.clone()).chain(w.design.iter().cloned()).collect::<Vec<_>>().join(", ")
}

/// The tool axis and X as picked: "Z: +Z · X: +X".
pub(crate) fn orientation_summary(p: &crate::manufacture_setup::Placement) -> String {
    let dir =
        |i: Option<usize>| i.and_then(|i| crate::manufacture_setup::DIRECTIONS.get(i)).map(|(k, _)| solidcraft_ui_text::tr_by_id(k).to_string());
    match (dir(p.z), dir(p.x)) {
        (Some(z), Some(x)) => format!("Z: {z} · X: {x}"),
        _ if p.z_free.is_some() || p.x_free.is_some() => tr!("ui.cam.as_picked").to_string(),
        _ => tr!("ui.cam.as_set").to_string(),
    }
}

/// The setup form. False when it closes (Cancel, or OK sent its command).
fn setup_form(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, run: &mut Option<(&'static str, Value)>, error: &mut Option<String>) -> bool {
    ui_kit::text(
        ui,
        if f.editing.is_some() { tr!("cmd.cam.setup.update") } else { tr!("cmd.cam.setup.create") },
        ui_kit::Text::Heading("cam_setup_form"),
    );
    load_machines(app, f);
    if f.editing.is_none() {
        crate::manufacture_templates::show(app, ui, f);
    }
    ui_kit::text_row(ui, tr!("ui.cam.name"), &mut f.name, tr!("ui.cam.name_hint"));
    ui_kit::text_row(ui, tr!("ui.cam.op_number"), &mut f.op_number, "");
    machine_row(ui, f);
    // George's order (2026-12-06): model, stock, fixture, orientation, origin, work offset. Each
    // part folds away once it is done (George 2026-12-07), and folded shows what it holds.
    // The material list and the fixture library are read whether or not their parts are folded
    // (egui keeps a fold from form to form): a new setup must still start on the default fixture,
    // and a typed material must still be matched, with its part folded away.
    crate::manufacture_material::refresh(app, Some(ui.ctx()), &mut f.material);
    crate::manufacture_workholding::refresh(app, &mut f.workholding);
    let summary = part_summary(&f.place);
    setup_part(ui, "cam_setup_part", tr!("ui.cam.section_part"), &summary, |ui| crate::manufacture_setup::show_model(ui, &mut f.place));
    let stock_was = f.stock.stock_bodies().to_vec();
    let kind_was = f.stock.kind;
    let summary = stock_summary(&f.stock);
    setup_part(ui, "cam_setup_stock", tr!("ui.cam.section_stock"), &summary, |ui| {
        crate::manufacture_stock::show(app, ui, &mut f.stock);
        if f.stock.stock_type() == crate::manufacture_stock::StockType::Body {
            crate::manufacture_setup::pick_row(ui, &mut f.place, PickFor::Stock);
        }
    });
    let selection = f.stock.stock_type() == crate::manufacture_stock::StockType::Body;
    if f.stock.kind != kind_was {
        f.stock.forget_cleared();
        if selection {
            start_stock_selection(app, f);
        }
    }
    // Only the first setup is cut from the stock as bought; a later one has what was left.
    if f.place.earlier.is_empty() {
        f.stock.proshop.start(app, ui.ctx());
    }
    follow_stock_sizes(app, f);
    if !selection && f.place.pick == Some(PickFor::Stock) {
        f.place.pick = None;
    }
    let summary = material_summary(&f.material);
    setup_part(ui, "cam_setup_material", tr!("ui.cam.material"), &summary, |ui| crate::manufacture_material::show(app, ui, &mut f.material));
    // What an earlier setup left has no box to put zero on yet: the part's box stands in.
    *f = std::mem::take(f).with_origin_on_the_part_after_earlier_setups();
    // A zero pick on a fixture body or on the stock's body says which it is on. On a stock of
    // several bodies the pick keeps the body's own name instead.
    f.place.fixture_bodies.clone_from(&f.workholding.design);
    f.place.stock_body = match f.stock.stock_bodies() {
        [one] => Some(one.clone()),
        _ => None,
    };
    take_setup_click(app, f, error);
    // A body newly picked as the stock is not part of the part to machine (it would cut itself),
    // unless the stock holds every body of the part.
    let taken: Vec<String> = f.stock.stock_bodies().iter().filter(|b| !stock_was.contains(b)).cloned().collect();
    if !taken.is_empty() && f.place.part.iter().any(|p| !taken.contains(p)) {
        f.place.part.retain(|p| !taken.contains(p));
    }
    let summary = fixture_summary(&f.workholding);
    setup_part(ui, "cam_setup_fixture", tr!("ui.cam.fix_heading"), &summary, |ui| {
        crate::manufacture_workholding::show(app, ui, &mut f.workholding);
        crate::manufacture_workholding::show_design(ui, &mut f.workholding, &f.place.bodies, &mut f.place.part);
    });
    let summary = orientation_summary(&f.place);
    setup_part(ui, "cam_setup_orientation", tr!("ui.cam.section_orientation"), &summary, |ui| {
        crate::manufacture_setup::show_orientation(ui, &mut f.place)
    });
    let shown = hovered_placement(app, f);
    let st = app.session.world_state().ok();
    let words = crate::manufacture_setup::origin_words(shown.as_ref().unwrap_or(&f.place), st.as_deref());
    let editing = f.editing.is_some();
    let fixtures = zero_fixtures(&f.workholding);
    let read = f.zero_read.as_ref().and_then(|(_, _, read)| read.clone());
    let moved = zero_moved_words(app, &mut *f);
    setup_part(ui, "cam_setup_origin", tr!("ui.cam.section_origin"), words.as_deref().unwrap_or_default(), |ui| {
        f.place.no_stock_box = f.stock.stock_type() == crate::manufacture_stock::StockType::FromSetup;
        crate::manufacture_setup::show_origin(ui, &mut f.place, editing, &fixtures, read.as_ref(), moved.as_deref());
        crate::manufacture_setup::show_origin_words(ui, words.as_deref());
    });
    refresh_preview(app, f, shown);
    ui_kit::text_row(ui, tr!("ui.cam.work_offset"), &mut f.offset, "");
    ui_kit::text_row(
        ui,
        // The unit in the label too: the hint naming it shows only while the row is empty (Bench
        // Ben, #448).
        &format!("{} ({})", tr!("ui.cam.offset_place"), length_input::unit(&app.session.doc)),
        &mut f.offset_place,
        &tr!("ui.cam.offset_place_hint", unit = length_input::unit(&app.session.doc)),
    );
    if let Some(id) = &f.editing
        && f.refit
        && ui_kit::icon_label_button(ui, tr!("cmd.cam.setup.refit_stock"), "cam_stock", true, false).clicked()
    {
        // Sizes the stock again around the part as it is now.
        *run = Some(("cam.setup.refit_stock", json!({ "setup": id })));
    }
    let folder = app.preferences.cam_tool_library.trim();
    let uses_folder = f.editing.is_some() && !folder.is_empty();
    let away = uses_folder && f.shop_reach.away(Some(ui.ctx()), folder);
    form_buttons(
        ui,
        || {
            let id = if f.editing.is_some() { "cam.setup.update" } else { "cam.setup.create" };
            setup_params(&app.session.doc, f).map(|mut p| {
                // A changed material fills the shop's speeds and feeds afresh in the operations
                // that took them.
                if let (true, Some(p)) = (uses_folder, p.as_object_mut()) {
                    p.insert("feeds_folder".into(), json!(folder));
                    // Save never waits on the shared drive: it was read beside the window.
                    let how = if away { "feeds_folder_away" } else { "feeds_folder_as_read" };
                    p.insert(how.into(), json!(true));
                }
                (id, p)
            })
        },
        run,
        error,
    )
}

/// Where Save and Cancel go while a form is drawn by [`with_pinned_checks`].
fn footer_id() -> egui::Id {
    egui::Id::unique("cam_form_footer")
}

/// What a form's bottom strip says over its buttons, on one line; the line keeps its room while
/// there is nothing to say.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Checks {
    pub line: String,
    /// Listed under Show, one each.
    pub items: Vec<String>,
    /// Something is wrong (red) rather than worth a look.
    pub bad: bool,
    /// Work is going on that Stop ends.
    pub busy: bool,
    /// How long the toolpath cuts for, on a line of its own over it; a form of a toolpath always
    /// has the line, so nothing moves as one is made.
    pub cut_time: Option<CutTimeNow>,
}

/// What a form's cut time line says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CutTimeNow {
    pub time: String,
    /// What is counted in it, on hover.
    pub hint: String,
    /// Not the time of the form as it is now: greyed.
    pub old: bool,
}

/// A form's fields scroll in `add`, above a strip at the panel's bottom where [`form_buttons`]
/// puts Save and Cancel, so they never move (George, 2026-12-07: "locked to the bottom of the
/// window").
///
/// `error` is why the last Save was refused. It shows in the same strip, over the buttons, so it
/// is in view wherever the form is scrolled to. `checks` go on one line there; the things to check
/// open from it in a list that scrolls, so a long one never pushes the form away or locks it
/// (George, 2026-12-22). `top` starts the form at its top. Returns whether Stop was pressed.
pub(crate) fn with_pinned_checks(
    ui: &mut egui::Ui,
    salt: &str,
    top: bool,
    error: Option<&str>,
    checks: Option<&Checks>,
    add: impl FnOnce(&mut egui::Ui),
) -> bool {
    let full = ui.available_rect_before_wrap();
    let height = ui_kit::row_height() * 1.6;
    let footer = egui::Rect::from_min_max(egui::pos2(full.left(), full.bottom() - height), full.max);
    let t = solidcraft_theme::Tokens::get();
    // The reason's own lines; a very long one scrolls instead of taking over the form.
    let reason = error.map_or(0.0, |e| {
        let lines =
            ui.painter().layout(e.to_owned(), egui::FontId::proportional(t.font_body), t.form_error, full.width() - 2.0 * t.form_inset).size().y;
        // The red box's own margins (`Text::Error`), and the gap over and under it.
        (lines + 2.0 * (t.space_6 + t.space_4)).min(full.height() * 0.4)
    });
    let open_id = egui::Id::unique(("cam_checks_open", salt));
    let open = checks.is_some_and(|c| !c.items.is_empty()) && ui.data(|d| d.get_temp(open_id).unwrap_or(false));
    let line = if checks.is_some() { ui_kit::row_height() + t.space_4 } else { 0.0 };
    let list = checks.filter(|_| open).map_or(0.0, |c| {
        let tall = |text: &String| {
            ui.painter().layout(text.clone(), egui::FontId::proportional(t.font_label), t.form_ink, full.width() - t.space_16).size().y + t.form_gap_y
        };
        (c.items.iter().map(tall).sum::<f32>() + t.space_8).min(full.height() * 0.3)
    });
    let cut_time = checks.and_then(|c| c.cut_time.as_ref());
    let time_top = footer.top() - line;
    let line_top = time_top - if cut_time.is_some() { ui_kit::row_height() } else { 0.0 };
    let list_top = line_top - list;
    let strip = egui::Rect::from_min_max(egui::pos2(full.left(), list_top - reason), full.max);
    ui.ctx().data_mut(|d| d.insert_temp(footer_id(), footer));
    let mut rows = egui::ScrollArea::vertical().id_salt(salt).max_height((strip.top() - full.top()).max(0.0)).auto_shrink([false, false]);
    if top {
        rows = rows.vertical_scroll_offset(0.0);
    }
    rows.show_viewport(ui, |ui, seen| {
        add(ui);
        // Scrolled to its end, a form that gets shorter keeps its rows where they are, with room
        // under the last one until the person scrolls up: they slid under the pointer otherwise.
        // A few rows at most, so what is left is never out of sight.
        let gone = (seen.bottom() - ui.min_rect().height()).min(ui_kit::row_height() * 4.0).min(seen.height() / 2.0);
        if gone > 0.0 {
            ui.allocate_exact_size(egui::vec2(0.0, (gone - ui.spacing().item_spacing.y).max(0.0)), egui::Sense::hover());
        }
    });
    ui.ctx().data_mut(|d| d.remove::<egui::Rect>(footer_id()));
    ui.painter().hline(strip.x_range(), strip.top(), egui::Stroke::new(1.0, t.border));
    if let Some(e) = error {
        let at = egui::Rect::from_min_max(strip.min, egui::pos2(strip.right(), list_top)).shrink2(egui::vec2(0.0, t.space_4));
        ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
            ui.set_clip_rect(at);
            egui::ScrollArea::vertical().id_salt((salt, "error")).show(ui, |ui| ui_kit::text(ui, e, ui_kit::Text::Error("cam_error")));
        });
    }
    let mut stop = false;
    if let Some(c) = checks {
        if open {
            let at = egui::Rect::from_x_y_ranges(strip.x_range(), list_top..=line_top).shrink2(egui::vec2(0.0, t.space_4));
            ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
                ui.set_clip_rect(at.intersect(ui.clip_rect()));
                egui::ScrollArea::vertical().id_salt((salt, "checks")).auto_shrink([false, false]).show(ui, |ui| {
                    for item in &c.items {
                        ui_kit::status_line(ui, item, if c.bad { ui_kit::StatusTone::Error } else { ui_kit::StatusTone::Warning });
                    }
                });
            });
        }
        if let Some(time) = cut_time {
            cut_time_line(ui, egui::Rect::from_x_y_ranges(strip.x_range(), line_top..=time_top), time);
        }
        let at = egui::Rect::from_x_y_ranges(strip.x_range(), time_top..=footer.top());
        stop = checks_line(ui, at, c, open, open_id);
    }
    ui.allocate_rect(strip, egui::Sense::hover());
    stop
}

/// "Cut time" and the time at the right end of the line, in `at` (George, 2026-12-24: "when the
/// preview toolpath is made before you press save"). In a narrow panel the words are cut short,
/// never the time.
fn cut_time_line(ui: &egui::Ui, at: egui::Rect, now: &CutTimeNow) {
    let t = solidcraft_theme::Tokens::get();
    let inside = at.shrink2(egui::vec2(t.space_4, 0.0));
    let ink = if now.old { t.text_dim } else { t.form_ink };
    let time = ui.painter().layout_no_wrap(now.time.clone(), ui_kit::type_face::semibold(t.font_label), ink);
    let left = inside.right() - time.size().x;
    ui.painter().galley(egui::pos2(left, at.center().y - time.size().y / 2.0), time, ink);
    let words = egui::RichText::new(tr!("ui.cam.cut_time")).size(t.font_label).color(t.form_ink);
    let room = (left - t.space_4 - inside.left()).max(0.0);
    let words = egui::WidgetText::from(words).into_galley(ui, Some(egui::TextWrapMode::Truncate), room, egui::FontId::proportional(t.font_label));
    ui.painter().galley(egui::pos2(inside.left(), at.center().y - words.size().y / 2.0), words, t.form_ink);
    crate::scenario::publish_target("cam:cut-time", at);
    ui.interact(at, ui.scope_id().with("cam_cut_time"), egui::Sense::hover()).on_hover_text(&now.hint);
}

/// The one line of [`Checks`] in `at`, with Show, Hide or Stop at its end. True when Stop was pressed.
fn checks_line(ui: &mut egui::Ui, at: egui::Rect, c: &Checks, open: bool, open_id: egui::Id) -> bool {
    let mut stop = false;
    if c.line.is_empty() {
        return stop;
    }
    ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        if c.busy {
            let button = ui_kit::button(ui, tr!("ui.cam.stop_generate"), ui_kit::Button::Enabled(true));
            crate::scenario::publish_target("cam:draft-stop", button.rect);
            stop = button.clicked();
        } else if !c.items.is_empty() {
            let word = if open { tr!("ui.cam_op_checks_hide") } else { tr!("ui.cam_op_checks_show") };
            let button = ui_kit::button(ui, word, ui_kit::Button::Enabled(true));
            crate::scenario::publish_target("cam:checks-show", button.rect);
            if button.clicked() {
                ui.data_mut(|d| d.insert_temp(open_id, !open));
            }
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let tone = match (c.bad, c.items.is_empty()) {
                (true, _) => ui_kit::StatusTone::Error,
                (false, false) => ui_kit::StatusTone::Warning,
                (false, true) => ui_kit::StatusTone::Dim,
            };
            ui_kit::status_line(ui, &c.line, tone);
        });
    });
    stop
}

/// OK and Cancel under a form. False when the form closes; OK leaves the command in `run`, and
/// an unusable value stays in the form with its reason.
pub(crate) fn form_buttons(
    ui: &mut egui::Ui,
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    form_buttons_after(ui, None, params, run, error).0
}

/// [`form_buttons`] with `first` (its words, picture and whether it can be pressed) in front, which
/// saves the form too. Whether the form stays open, and whether `first` was the one pressed.
pub(crate) fn form_buttons_first(
    ui: &mut egui::Ui,
    first: (&str, &str, bool),
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> (bool, bool) {
    form_buttons_after(ui, Some(first), params, run, error)
}

fn form_buttons_after(
    ui: &mut egui::Ui,
    first: Option<(&str, &str, bool)>,
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> (bool, bool) {
    let (mut open, mut firsts) = (true, false);
    // Inside [`with_pinned_checks`] the buttons sit in its bottom strip, not after the fields.
    let pinned = ui.ctx().data(|d| d.get_temp::<egui::Rect>(footer_id()));
    let mut child;
    let ui = match pinned {
        Some(rect) => {
            let inner = rect.shrink2(egui::vec2(0.0, ui_kit::row_height() * 0.3));
            child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
            child.set_clip_rect(rect);
            &mut child
        }
        None => ui,
    };
    ui.horizontal(|ui| {
        if let Some((words, icon, on)) = first {
            let button = ui_kit::icon_label_button(ui, words, icon, on, false);
            crate::scenario::publish_target("cam:form-first", button.rect);
            firsts = button.clicked();
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.save"), "check", true, false).clicked() || firsts {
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
    (open, firsts)
}

#[cfg(test)]
#[path = "manufacture_window_tests.rs"]
pub(crate) mod tests;

/// The operation types the right-click menu offers: the ribbon's own buttons on the MANUFACTURE
/// tab that open an operation form, in the ribbon's order, so a type added to the ribbon is in the
/// menu too (Bench Ben on #240).
pub(crate) fn menu_operations() -> Vec<&'static str> {
    crate::workspace::SECTIONS.iter().filter(|s| s.tab == TAB).flat_map(|s| s.ids.iter().copied()).filter(|id| operation_type(id).is_some()).collect()
}

/// A command's item under its own (translated) label.
fn command_item(app: &SolveApp, id: &str) -> crate::ui_kit::Item {
    let label = solidcraft_engine::find_command(id).map(|c| c.info(&app.session).label).unwrap_or_default();
    crate::context_menu::cmd(app, id, label)
}

/// The right-click menu's list on the MANUFACTURE tab (George, 2026-12-07: "the right-click menu
/// should show all of the setup, all the toolpaths you can use, not the modeling stuff"): new
/// setups, every operation type, the picked operation's Generate, the tools, then Undo and Redo.
/// `None` off the tab.
pub(crate) fn menu_items(app: &SolveApp) -> Option<Vec<crate::ui_kit::Item>> {
    if app.ui.tab != TAB || app.session.active_sketch.is_some() {
        return None;
    }
    let mut v = vec![command_item(app, "cam.setup.create"), command_item(app, "cam.setup.from_template"), crate::ui_kit::Item::sep()];
    v.extend(menu_operations().into_iter().map(|id| command_item(app, id)));
    // Generate: the picked operation's toolpath, or every toolpath of the picked setup.
    let picked = app.manufacture.as_ref().and_then(|w| match &w.pick {
        Some(Pick::Operation(id)) => Some(json!({ "operation": id })),
        Some(Pick::Setup(id)) => Some(json!({ "setup": id })),
        None => None,
    });
    if let Some(params) = picked {
        v.push(crate::ui_kit::Item::sep());
        v.push(command_item(app, crate::manufacture_toolpath_view::GENERATE_COMMAND).with(params));
    }
    v.push(crate::ui_kit::Item::sep());
    v.push(command_item(app, "cam.tools.import"));
    v.push(crate::ui_kit::Item::sep());
    v.push(command_item(app, "edit.undo").on(!app.session.undo.is_empty()));
    v.push(command_item(app, "edit.redo").on(!app.session.redo.is_empty()));
    Some(v)
}

/// The right-click ring's eight on the MANUFACTURE tab, clockwise from the top: Repeat where it is
/// everywhere, then a new setup and the operations used most. No Delete: there it would delete the
/// face or body picked in the view, which reads as "delete this operation" (Bench Ben on #240);
/// an operation or setup is deleted from its own row's menu, which asks first.
pub(crate) fn radial_items(app: &SolveApp, repeat: crate::ui_kit::Item) -> Option<Vec<crate::ui_kit::Item>> {
    if app.ui.tab != TAB || app.session.active_sketch.is_some() {
        return None;
    }
    Some(vec![
        repeat,
        command_item(app, "edit.redo").on(!app.session.redo.is_empty()),
        command_item(app, "cam.operation.face"),
        command_item(app, "cam.operation.contour"),
        command_item(app, "cam.setup.create"),
        command_item(app, "cam.operation.pocket"),
        command_item(app, "edit.undo").on(!app.session.undo.is_empty()),
        command_item(app, "cam.operation.drill"),
    ])
}
