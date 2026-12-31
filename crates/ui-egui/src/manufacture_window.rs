//! The Manufacture panel: the design's machining program (`cam.program`) as a tree of setups and
//! their operations, docked on the left like the Browser, and the setup and operation forms, which
//! open as a card at the right of the viewport like every command dialog. Entering the MANUFACTURE
//! tab, or its Program button, opens the panel; every change is a command, so it is undone, saved
//! and scripted like any other.
//!
//! Lengths are typed and shown in the shop's unit (Preferences), whatever the model's; feeds in
//! that unit per minute.

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_pick::{VisePlace, places_of};
use solidcraft_engine::cmd::manufacture_zero_click::{ZeroPlace, same_plane};
use solidcraft_engine::doc::manufacture::model::ToolKind;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_page as page;
use crate::manufacture_rows as rows;
use crate::manufacture_setup::PickFor;
use crate::manufacture_setup_order::SetupPart;
use crate::manufacture_tree_row::Adds;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// What is picked in the program tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Setup(String),
    Operation(String),
}

impl ManufactureWindow {
    /// The open toolpath form.
    pub(crate) fn operation_form(&self) -> Option<&crate::manufacture_operation_form::OperationForm> {
        match &self.form {
            Some(Form::Operation(f)) => Some(f),
            _ => None,
        }
    }
}

/// The setup form's fields, as typed.
#[derive(Clone, Debug, Default)]
pub struct SetupForm {
    /// The setup being edited; a new one when `None`.
    pub editing: Option<String>,
    /// The vises a pressed Save waits for, being read beside the window.
    pub(crate) vises_read: Option<crate::manufacture_vises_read::Reading>,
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
    /// What the Machine row knows of the shop's list, and a press on its last line.
    pub(crate) list: MachineList,
    /// How far X and Y of each of them travel, mm, by its id; `None` for one not known.
    pub travels: std::collections::BTreeMap<String, [Option<f64>; 2]>,
    /// A new setup's Template row.
    pub template: crate::manufacture_templates::TemplateChoice,
    /// The work material: picked from the shop's materials file, or typed.
    pub material: crate::manufacture_material::MaterialFields,
    /// What the view draws for the form now: the parameters it was made from, and the setup they
    /// make (`None` when the engine refuses them). The parameters are `Null` while a row does not
    /// read: the stock and zero drawn are then those before it.
    pub preview: Option<(Value, Option<solidcraft_engine::cmd::manufacture_pick::Preview>)>,
    /// The same with what is under the pointer clicked, while a click is waited for: only its stock
    /// and zero are drawn, and the fixtures stay as `preview` has them until the click.
    pub(crate) hovered: Option<(Value, Option<solidcraft_engine::cmd::manufacture_pick::Preview>)>,
    /// What the last setup leaves where the vise is placed on the finished part, read beside the
    /// window: the last setup's toolpaths can be long.
    pub(crate) left_read: crate::manufacture_operation_form::PartRead<solidcraft_engine::cmd::manufacture_stock_holding::LeftRead>,
    /// What the engine makes of the zero picks as they stand: the setup parameters and picks it
    /// read, and its reading (`None` when the parameters make no setup).
    pub zero_read: Option<(Value, Vec<Value>, Option<solidcraft_engine::cmd::manufacture_zero::ZeroRead>)>,
    /// Whether the edited setup's zero still holds on its picks, by the design it was checked on
    /// (session, revision, models read, setup): checked again only when one of them changes, never each frame.
    pub zero_moved: Option<((u64, u64, u64, String), Option<String>)>,
    /// What was known of the fixtures' models read beside the window when the zero picks were last
    /// read: they are read again when more is.
    pub(crate) models_beside: u64,
}

/// The shop's machine list as a setup's Machine row last read it.
#[derive(Clone, Debug, Default)]
pub(crate) struct MachineList {
    /// The list `machines` was read from.
    read: Option<Option<std::sync::Arc<solidcraft_engine::cmd::manufacture_machine_library::ShopList>>>,
    /// The program's machines the list has changed since, by id.
    newer: Vec<String>,
    /// Add a machine was just pressed.
    pub(crate) add: bool,
    /// The setup waits for the machine being added.
    pub(crate) waits: bool,
}

#[derive(Clone, Debug)]
pub enum Form {
    Setup(Box<SetupForm>),
    Operation(Box<crate::manufacture_operation_form::OperationForm>),
    SaveTemplate(Box<crate::manufacture_templates::SaveTemplateForm>),
    /// The fixture library: its list, and one fixture being edited.
    Fixtures(Box<crate::manufacture_fixture_library::LibraryForm>),
    /// The machine library: its list, and one machine being added or changed.
    Machines(Box<crate::manufacture_machine_library::MachinesForm>),
    /// A Manual NC entry: a stop, dwell, note, typed lines or tool break check (plan "Manual NC
    /// finish").
    Manual(Box<crate::manufacture_manual_form::ManualForm>),
    /// A setup's saved NC program: what Post writes, under which name and where.
    Program(Box<crate::manufacture_nc_program::ProgramForm>),
    /// The tool, speeds, feeds and coolant of several picked toolpaths.
    Change(Box<crate::manufacture_change_several::ChangeForm>),
    /// Changes of one version of an op, brought over to its version for another machine.
    BringOver(Box<crate::manufacture_versions::BringOver>),
    /// Whether to delete a version of an op that a later setup goes on from.
    DeleteVersion(Box<crate::manufacture_versions::DeleteVersion>),
}

/// The open window.
pub struct ManufactureWindow {
    document: String,
    pub pick: Option<Pick>,
    /// The saved NC program picked, `pick` being its setup.
    pub(crate) nc: Option<String>,
    /// The NC program form was pressed: what its program posts as, and whether it is posted once
    /// it is saved.
    pub(crate) nc_pressed: Option<(usize, bool)>,
    /// "Change in Design" was pressed on this fixture (by use id) of the setup being saved, which has
    /// an id already when it is not a new one.
    to_design: Option<(Option<String>, String)>,
    pub form: Option<Form>,
    /// The other forms open, waiting with what is typed in them.
    pub(crate) open_forms: crate::manufacture_open_forms::OpenForms,
    /// The tools put in the job for a new toolpath to start on, until one is saved with them.
    pub(crate) lent: Vec<solidcraft_engine::doc::manufacture::model::Tool>,
    /// The tools the open forms gave other sizes, as they were and as they are.
    pub(crate) resized: Vec<(solidcraft_engine::doc::manufacture::model::Tool, solidcraft_engine::doc::manufacture::model::Tool)>,
    pub error: Option<String>,
    /// Something the last command did that is worth knowing; nothing failed.
    pub(crate) note: Option<String>,
    /// Toolpaths drawn coloured by feed (off until ticked).
    pub feed_colours: bool,
    /// Whether `form` was opened since it was last drawn: it then starts at its top.
    opened: bool,
    /// The Generates asked from a menu, for the work list in the next frame.
    pub(crate) asked: Vec<Value>,
    /// The open operation form's toolpath, made while it is open.
    pub(crate) live: crate::manufacture_live::Live,
    /// Toolpaths made while an operation's form is open, and made again after an edit to the
    /// design ("Live toolpath updates"; on unless switched off).
    pub live_on: bool,
    /// When the saved operations were last made again live.
    pub(crate) live_saved: crate::manufacture_live::Saved,
    /// The fixture library's files, read beside the window.
    pub(crate) fixture_files: crate::manufacture_fixture_read::FixtureFiles,
    /// The look at whether the posted programs are still what the design makes.
    pub(crate) posted_looks: crate::manufacture_out_of_date::Looks,
    /// The toolpaths kept in the job file, being taken in hand.
    pub(crate) saved_toolpaths: crate::manufacture_saved_toolpaths::Taking,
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
    /// The setups whose tab is on, of the ops programmed for more than one machine.
    pub(crate) tabs: Vec<String>,
    /// While a new toolpath's or setup's form is open: what was picked in the list before it.
    aside: Option<Aside>,
    /// Copied toolpaths of another design, their picks being looked for here.
    pub(crate) looking: Option<crate::manufacture_copy::Looking>,
}

/// What was picked in the list when a new toolpath's or setup's form opened. The new one is the one
/// picked while its form is open, in the row it will have, and nothing else is highlighted or drawn.
struct Aside {
    /// The form it was put aside for, as the open forms count them.
    form: u64,
    pick: Option<Pick>,
    also: Vec<String>,
    /// What the list has picked for the new one: a toolpath's setup, nothing for a setup.
    new: Option<Pick>,
    /// The setup's own row was clicked since: its toolpaths show.
    looked: bool,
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
        self.opened = true;
        crate::manufacture_open_forms::open(self, form);
    }

    /// The form is drawn from its top next.
    pub(crate) fn scroll_to_top(&mut self) {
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
/// draws no selection box for it (George, 2026-12-23).
pub(crate) fn dragging_in_view(app: &SolveApp) -> bool {
    let of_form = match app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Operation(f)) => f.drag_grab.is_some(),
        Some(Form::Setup(f)) => f.stock.drag.is_some() || f.workholding.table_drag.is_some() || f.workholding.build.sliding.is_some(),
        _ => false,
    };
    of_form || crate::manufacture_height_view::dragging() || crate::manufacture_boundary_view::dragging() || crate::manufacture_print_dims::dragging()
}

/// Open the window on the design (or bring it back if it is open).
pub fn open(app: &mut SolveApp) {
    if app.manufacture.as_ref().is_some_and(|w| w.document == app.session.document_id) {
        return;
    }
    app.manufacture = Some(ManufactureWindow {
        document: app.session.document_id.clone(),
        pick: None,
        nc: None,
        nc_pressed: None,
        to_design: None,
        form: None,
        open_forms: Default::default(),
        lent: Vec::new(),
        resized: Vec::new(),
        error: None,
        note: None,
        feed_colours: false,
        also: Vec::new(),
        drag: None,
        sweep: None,
        opened: false,
        live: crate::manufacture_live::Live::default(),
        live_on: app.preferences.cam_live_toolpaths,
        live_saved: crate::manufacture_live::Saved::default(),
        fixture_files: Default::default(),
        posted_looks: Default::default(),
        saved_toolpaths: Default::default(),

        folded: Vec::new(),
        tabs: Vec::new(),
        aside: None,
        looking: None,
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

/// A new setup's form with the shop's starting values in it.
fn started_setup_form(app: &mut SolveApp, program: &Value) -> SetupForm {
    let shop = setup_defaults(app);
    let op_number = new_op_number(app, shop.as_ref());
    SetupForm { op_number, ..new_setup_form(app, program).seeded(&app.session.doc, shop) }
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
            let mut form = started_setup_form(app, &p);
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
        "cam.tools.library" => crate::manufacture_tools::open_library(app),
        "cam.fixtures.library" => {
            if let Some(w) = &mut app.manufacture {
                w.open_form(Form::Fixtures(Box::default()));
            }
        }
        "cam.machines.library" => {
            if let Some(w) = &mut app.manufacture {
                w.open_form(Form::Machines(Box::default()));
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
        "cam.operation.adaptive" => S::Adaptive,
        "cam.operation.thread_mill" => S::ThreadMill,
        "cam.operation.bore" => S::Bore,
        "cam.operation.trace" => S::Trace,
        "cam.operation.probe" => S::Probe,
        "cam.operation.probe_geometry" => S::ProbeGeometry,
        "cam.operation.adaptive3d" => S::Adaptive3d,
        "cam.operation.parallel" => S::Parallel,
        "cam.operation.flow" => S::Flow,
        "cam.operation.blend" => S::Blend,
        "cam.operation.steep_shallow" => S::SteepShallow,
        _ => return None,
    })
}

/// The machine of the setup being worked on: the picked setup's (or the picked operation's), else
/// the last setup's.
pub(crate) fn setup_machine(app: &SolveApp) -> Option<solidcraft_engine::doc::manufacture::model::Machine> {
    let m = &app.session.doc.manufacture;
    let setup = match app.manufacture.as_ref().and_then(worked_on) {
        Some(Pick::Setup(id)) => m.setups.iter().find(|s| s.id == *id),
        Some(Pick::Operation(id)) => m.setups.iter().find(|s| s.operations.iter().any(|o| o.id == *id)),
        None => None,
    };
    let machine = setup.or_else(|| crate::manufacture_versions::last_op(m))?.machine.as_ref()?;
    m.machines.iter().find(|x| x.id == *machine).cloned()
}

/// A new operation's form from the ribbon: in the picked setup (or the picked operation's, or the
/// last one), of `strategy` (Face when `None`). The reason when there is no setup yet. The job needs
/// no tool first: the form offers the shop's (George, 2026-12-23).
pub(crate) fn new_operation_form(
    app: &mut SolveApp,
    program: &Value,
    strategy: Option<crate::manufacture_operation_form::StrategyChoice>,
) -> Result<crate::manufacture_operation_form::OperationForm, String> {
    let pick = app.manufacture.as_ref().and_then(|w| worked_on(w).cloned());
    let target = match &pick {
        Some(Pick::Setup(id)) => Some(id.clone()),
        Some(Pick::Operation(id)) => operations(program).find(|(_, o)| o["id"] == id.as_str()).map(|(s, _)| text(&s["id"]).to_string()),
        None => None,
    }
    .or_else(|| crate::manufacture_versions::last_op(&app.session.doc.manufacture).map(|s| s.id.clone()))
    .ok_or_else(|| tr!("ui.cam.no_setup").to_string())?;
    let shop = shop_defaults(app);
    let start = strategy.unwrap_or(crate::manufacture_operation_form::StrategyChoice::Face);
    let form = crate::manufacture_operation_form::OperationForm::new(&app.session.doc, program, &target, start);
    let mut form = form.seeded(&app.session.doc, program, shop);
    form.all_of_size.on = app.preferences.cam_same_diameter;
    if strategy.is_none() {
        form.choosing = crate::manufacture_operation_layout::Choosing::First;
    }
    Ok(form)
}

/// A new Manual NC entry's form: right after the picked operation, or at the end of the picked
/// setup (or the last one). Why not when there is no setup yet.
pub(crate) fn new_manual_form(app: &SolveApp, program: &Value) -> Result<crate::manufacture_manual_form::ManualForm, String> {
    // Beside a new toolpath's form it still goes after the toolpath picked before that form opened.
    let picked = |w: &ManufactureWindow| if new_picked(w) { w.aside.as_ref().and_then(|a| a.pick.clone()) } else { w.pick.clone() };
    let pick = app.manufacture.as_ref().and_then(picked);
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

type ShopValues = Option<solidcraft_cam_library::shop_defaults::ShopDefaults>;

thread_local! {
    /// The shop's starting values as last read, looked at again beside the window once a minute.
    static SHOP_DEFAULTS: std::cell::RefCell<crate::manufacture_shop_file::Kept<ShopValues>> = std::cell::RefCell::default();
}

/// Forget the last read of the shop's file, and one under way, so the next form reads it again
/// (after a save on Preferences > Manufacture).
pub(crate) fn forget_shop_defaults() {
    SHOP_DEFAULTS.with(|c| *c.borrow_mut() = Default::default());
}

/// Reads the shop's file: `None` when the folder doesn't answer, `Some(None)` when there is no
/// file, or one that can't be read.
fn read_shop_file(session: &mut solidcraft_engine::Session, folder: &str) -> Option<ShopValues> {
    let answer = session.execute("cam.shop_defaults", &json!({ "folder": folder })).ok()?;
    let broken = answer["bad"].as_array().is_some_and(|b| b.iter().any(|x| x["field"] == "file"));
    if answer["found"] != true || broken {
        return Some(None);
    }
    Some(serde_json::from_value(answer["defaults"].clone()).ok())
}

/// The shop's starting values for a new operation or setup (`shop-defaults.json` in the tool
/// library folder), as last read beside the window; read here only when nothing is kept for the
/// folder yet. `None` when there is no folder, no file, or a file that can't be read (the forms'
/// built-in values are then the same numbers).
pub(crate) fn shop_defaults(app: &mut SolveApp) -> ShopValues {
    let folder = app.preferences.cam_tool_library.trim().to_string();
    if folder.is_empty() {
        return None;
    }
    if let Some(values) = SHOP_DEFAULTS.with(|c| c.borrow_mut().last(&folder)) {
        return values;
    }
    let read = read_shop_file(&mut app.session, &folder).flatten();
    SHOP_DEFAULTS.with(|c| c.borrow_mut().put(&folder, read.clone()));
    read
}

/// A setup form's starting values: the shop's, with the person's own over them.
fn setup_defaults(app: &mut SolveApp) -> Option<solidcraft_cam_library::shop_defaults::ShopDefaults> {
    let shop = shop_defaults(app);
    crate::manufacture_my_defaults::over_shop(&app.session.doc, shop, &app.preferences.cam_my_defaults)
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

pub(crate) fn program(app: &mut SolveApp) -> Value {
    app.session.execute("cam.program", &json!({})).map(|v| v["program"].clone()).unwrap_or(Value::Null)
}

pub(crate) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// A tool's size as the shop reads it in a list, in the design's unit: four places in inch
/// (`0.3189 in` for an 8.1 mm drill, never the six the conversion gives), a thousandth at most
/// otherwise.
pub(crate) fn tool_size(doc: &solidcraft_engine::doc::Document, mm: f64) -> String {
    let unit = length_input::unit(doc);
    if unit == "in" {
        return solidcraft_engine::doc::display_units::format_length(mm, unit, 4);
    }
    // Other units keep to a thousandth with the zeros dropped: `10 mm`, `8.1 mm`.
    let text = solidcraft_engine::doc::display_units::length_number(mm, unit, 3);
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{} {unit}", if text == "-0" { "0" } else { text })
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

/// A setup's name, and its work offset and machine.
fn setup_words(program: &Value, s: &Value) -> (String, String) {
    let offset = offset_text(&s["wcs"]["offset"]);
    let detail = machine_name(program, &s["machine"]).map_or(offset.clone(), |m| format!("{offset} · {m}"));
    (text(&s["name"]).to_string(), detail)
}

/// The name of machine `id` in the program, else the id itself; `None` for no machine.
fn machine_name(program: &Value, id: &Value) -> Option<String> {
    let id = id.as_str().filter(|m| !m.is_empty())?;
    let named = program["machines"].as_array().into_iter().flatten().find(|m| m["id"] == id).and_then(|m| m["name"].as_str());
    Some(solidcraft_engine::cmd::machine_shown_name(id, named.unwrap_or(id)).to_string())
}

/// The program's machines and the shop's, id and name.
fn machine_choices(app: &mut SolveApp) -> Vec<(String, String)> {
    let answer = app.session.execute("cam.machines.shop", &json!({})).unwrap_or_default();
    let of = |m: &Value| {
        let id = m["id"].as_str()?.to_string();
        Some((id.clone(), m["name"].as_str().unwrap_or(&id).to_string()))
    };
    answer["machines"].as_array().into_iter().flatten().filter_map(of).collect()
}

/// The Machine row's choices, read once. A new setup starts on the last setup's machine, else on
/// No machine: none is ever picked for the person (George, 2026-12-23).
fn load_machines(app: &mut SolveApp, f: &mut SetupForm) {
    let same = |read: &Option<_>, now: &Option<_>| match (read, now) {
        (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if !f.machines.is_empty() && f.list.read.as_ref().is_some_and(|read| same(read, &app.session.cam_machines)) {
        return;
    }
    f.list.read = Some(app.session.cam_machines.clone());
    if let Ok(answer) = app.session.execute("cam.machines.shop", &json!({})) {
        let newer = answer["machines"].as_array().into_iter().flatten().filter(|m| m["newer"] == true);
        f.list.newer = newer.filter_map(|m| Some(m["id"].as_str()?.to_string())).collect();
        f.travels = answer["machines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| Some((m["id"].as_str()?.to_string(), [m["travel"][0].as_f64(), m["travel"][1].as_f64()])))
            .collect();
    }
    f.machines = machine_choices(app);
    f.machine.get_or_insert_default();
}

/// The Machine row: No machine, then the program's machines, then the shop's (picking one of those
/// adds it to the program on Save).
fn machine_row(ui: &mut egui::Ui, f: &mut SetupForm) {
    if f.machines.is_empty() {
        return;
    }
    // A machine the list lacks (a file from elsewhere) still shows.
    let current = f.machine.clone().unwrap_or_default();
    if !current.is_empty() && !f.machines.iter().any(|(id, _)| *id == current) {
        f.machines.push((current.clone(), current.clone()));
    }
    let mut names = vec![tr!("ui.cam.machine_none")];
    names.extend(f.machines.iter().map(|(_, name)| name.as_str()));
    let add = names.len();
    names.push(tr!("ui.cam.machine_add"));
    let mut pick = f.machines.iter().position(|(id, _)| *id == current).map_or(0, |i| i + 1);
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machine_tip"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.machine"), "cam_setup_machine", &mut pick, &names);
    });
    if pick == add {
        f.list.add = true;
        return;
    }
    f.machine = Some(pick.checked_sub(1).and_then(|i| f.machines.get(i)).map(|(id, _)| id.clone()).unwrap_or_default());
}

/// The line under the Machine row when the shop's list has the program's machine changed, and the
/// button that takes it over. A program keeps its machine as it was made with until then.
fn newer_machine_line(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, error: &mut Option<String>) {
    let Some(id) = f.machine.clone().filter(|id| f.list.newer.contains(id)) else { return };
    ui_kit::status_line(ui, tr!("ui.cam.machine_newer"), ui_kit::StatusTone::Warning);
    if ui_kit::icon_label_button(ui, tr!("ui.cam.machine_update"), "refresh", true, false).clicked() {
        match app.run("cam.machine.update", json!({ "machine": id })) {
            Ok(_) => f.list.read = None,
            Err(e) => *error = Some(e),
        }
    }
}

/// What stands under the Machine row when the stock is longer than the picked machine travels. It
/// says so and no more: a long bar can still be cut in its middle.
fn long_stock_lines(doc: &solidcraft_engine::doc::Document, f: &SetupForm, size: Option<[f64; 3]>) -> Vec<String> {
    let (Some(size), Some(id)) = (size, &f.machine) else { return Vec::new() };
    let Some((travel, (_, name))) = f.travels.get(id).zip(f.machines.iter().find(|(m, _)| m == id)) else { return Vec::new() };
    ["X", "Y"]
        .into_iter()
        .zip(size.into_iter().zip(*travel))
        .filter_map(|(axis, (long, travel))| {
            let travel = travel.filter(|t| long > t + 1e-6)?;
            let (long, travel) = (tenths(doc, long), tenths(doc, travel));
            Some(tr!("ui.cam.stock_past_travel", long = &long, axis = axis, machine = name.as_str(), travel = &travel).to_string())
        })
        .collect()
}

/// The tool of toolpath `op`.
fn tool_of<'a>(program: &'a Value, op: &Value) -> Option<&'a Value> {
    program["tools"].as_array()?.iter().find(|t| t["id"] == op["tool"])
}

/// A toolpath's name and its tool, as `T3`.
pub(crate) fn operation_words(program: &Value, op: &Value) -> (String, String) {
    let name = text(&op["name"]).to_string();
    // A Manual NC entry has no tool of its own: never "T?".
    if op["kind"]["strategy"] == "manual_nc" {
        return (name, String::new());
    }
    (name, tool_of(program, op).map_or_else(|| "T?".to_string(), |t| format!("T{}", t["number"])))
}

/// What kind of toolpath `op` is, as its button on the ribbon says it; empty for one with none.
fn kind_words(op: &Value) -> &'static str {
    let id = match operation_icon(op) {
        "cam_face" => "cam.operation.face",
        "cam_contour" => "cam.operation.contour",
        "cam_pocket" => "cam.operation.pocket",
        "cam_adaptive" => "cam.operation.adaptive",
        "cam_slot" => "cam.operation.slot",
        "cam_chamfer" => "cam.operation.chamfer",
        "cam_drill" => "cam.operation.drill",
        "cam_thread_mill" => "cam.operation.thread_mill",
        "cam_bore" => "cam.operation.bore",
        "cam_trace" => "cam.operation.trace",
        "cam_adaptive_3d" => "cam.operation.adaptive3d",
        "cam_parallel" => "cam.operation.parallel",
        "cam_flow" => "cam.operation.flow",
        "cam_blend" => "cam.operation.blend",
        "cam_steep_shallow" => "cam.operation.steep_shallow",
        "cam_engrave" => "cam.operation.engrave",
        "cam_probe" => "cam.operation.probe",
        "cam_probe_geometry" => "cam.operation.probe_geometry",
        "cam_manual_nc" => "cam.operation.manual_nc",
        _ => return "",
    };
    solidcraft_engine::cmd::CAM_OPERATION_TYPES
        .iter()
        .find(|(known, _, _)| *known == id)
        .map_or("", |(id, _, label)| solidcraft_ui_text::tr_command(id, label))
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

/// The icon of a tool type: a side view of its shape (George, 2026-12-20). A type with no
/// drawing of its own shows the plain cutting tool.
pub(crate) fn tool_kind_icon(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::FlatEndMill => "cam_tool_flat_end_mill",
        ToolKind::BallEndMill => "cam_tool_ball_end_mill",
        ToolKind::BullNoseEndMill => "cam_tool_bull_nose_end_mill",
        ToolKind::ChamferMill => "cam_tool_chamfer_mill",
        ToolKind::FaceMill => "cam_tool_face_mill",
        ToolKind::SlotMill => "cam_tool_slot_mill",
        ToolKind::LollipopMill => "cam_tool_lollipop_mill",
        ToolKind::TaperedMill => "cam_tool_tapered_mill",
        ToolKind::DovetailMill => "cam_tool_dovetail_mill",
        ToolKind::ThreadMill => "cam_tool_thread_mill",
        ToolKind::Drill => "cam_tool_drill",
        ToolKind::SpotDrill => "cam_tool_spot_drill",
        ToolKind::CenterDrill => "cam_tool_center_drill",
        ToolKind::CounterSink => "cam_tool_counter_sink",
        ToolKind::CounterBore => "cam_tool_counter_bore",
        ToolKind::Reamer => "cam_tool_reamer",
        ToolKind::BoringBar => "cam_tool_boring_bar",
        ToolKind::Tap => "cam_tool_tap",
        ToolKind::Probe => "cam_tool_probe",
        ToolKind::Other => "cam_tool",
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
            (text(&s["id"]).to_string(), on_its_machine(program, s, words))
        })
        .collect()
}

/// The design's body names, none of the fixtures the setups put there (a vise has many) unless a
/// setup was given one by hand.
pub(crate) fn design_bodies(app: &SolveApp) -> Vec<String> {
    let fixtures = solidcraft_engine::cmd::manufacture_fixture_piece::fixture_piece_bodies(&app.session);
    // One a setup was given by hand stays in its list.
    let setups = &app.session.doc.manufacture.setups;
    let picked = |b: &String| {
        setups.iter().any(|x| x.stock_typed.is_none() && x.stock.bodies().contains(b) || x.part_bodies.contains(b) || x.fixture_bodies.contains(b))
    };
    let named = |st: std::sync::Arc<solidcraft_engine::doc::ModelState>| {
        st.bodies.iter().map(|b| b.name.clone()).filter(|b| !fixtures.contains(b) || picked(b)).collect()
    };
    app.session.world_state().map(named).unwrap_or_default()
}

/// The design's body names, and the program's setups other than `except` as `(id, name)`, for
/// the stock pickers.
fn stock_choices(app: &SolveApp, program: &Value, except: Option<&str>) -> (Vec<String>, Vec<(String, String)>) {
    let bodies = design_bodies(app);
    let setups = program["setups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| Some(text(&s["id"])) != except)
        .map(|s| (text(&s["id"]).to_string(), on_its_machine(program, s, text(&s["name"]).to_string())))
        .collect();
    (bodies, setups)
}

/// `words` for setup `s`, with its machine where the same op is programmed for another one too.
fn on_its_machine(program: &Value, s: &Value, words: String) -> String {
    let op = |s: &Value| s["copy_of"].as_str().or(s["id"].as_str()).map(str::to_string);
    let versions = program["setups"].as_array().into_iter().flatten().filter(|x| op(x) == op(s)).count();
    match machine_name(program, &s["machine"]).filter(|_| versions > 1) {
        Some(machine) => tr!("ui.cam.versions_named", name = &words, machine = &machine).to_string(),
        None => words,
    }
}

/// The op number a new setup starts with. The first setup's comes from the shop defaults, the
/// built-in one when the shop has no file.
fn new_op_number(app: &SolveApp, shop: Option<&solidcraft_cam_library::shop_defaults::ShopDefaults>) -> String {
    let first = shop.map_or_else(|| solidcraft_cam_library::shop_defaults::ShopDefaults::default().first_op, |d| d.first_op);
    solidcraft_engine::cmd::manufacture_output::next_op_number(&app.session, first).to_string()
}

pub(crate) fn new_setup_form(app: &SolveApp, program: &Value) -> SetupForm {
    let (bodies, setups) = stock_choices(app, program, None);
    // A fixture that is a component of the design is never taken for the part.
    let fixtures = solidcraft_engine::cmd::manufacture_fixture_piece::fixture_piece_bodies(&app.session);
    // Nor is the body an earlier setup has for its stock.
    let stock = crate::manufacture_stock::stock_only(app);
    let part = |b: &str| app.session.body_visible(b) && !fixtures.contains(b) && !stock.iter().any(|s| s == b);
    let mut place = crate::manufacture_setup::Placement::new(bodies.clone(), part);
    place.earlier = earlier_setups(program, None);
    // The next side usually runs on the same machine, off the same offset, in the same material.
    // Of an op programmed for two machines that is the version made first.
    let all = program["setups"].as_array().map_or(&[][..], Vec::as_slice);
    let last = crate::manufacture_versions::last_op(&app.session.doc.manufacture).and_then(|x| all.iter().find(|s| s["id"] == x.id.as_str()));
    let last = last.or(all.last()).unwrap_or(&Value::Null);
    let material = crate::manufacture_material::next_fields(&app.session.doc, &place.part, last);
    SetupForm {
        editing: None,
        vises_read: None,
        shop_reach: Default::default(),
        left_read: crate::manufacture_operation_form::PartRead::default(),
        name: String::new(),
        op_number: new_op_number(app, None),
        // "G54" for the first setup.
        offset: offset_text(&last["wcs"]["offset"]),
        offset_place: String::new(),
        offset_place_was: String::new(),
        material,
        preview: None,
        hovered: None,
        zero_read: None,
        zero_moved: None,
        models_beside: 0,
        place,
        stock: crate::manufacture_stock::new_fields(&app.session.doc, bodies, setups).after_earlier_setups(last["id"].as_str()),
        workholding: crate::manufacture_workholding::new_fields(),
        refit: false,
        // A plain New Setup on a machine that has templates starts from its first (George's card,
        // 2026-12-06): the machine is the last setup's.
        machine: last["machine"].as_str().map(str::to_string),
        machines: Vec::new(),
        list: MachineList::default(),
        travels: Default::default(),
        template: crate::manufacture_templates::TemplateChoice::starting(crate::manufacture_templates::Start::MachineFirst),
    }
    .with_origin_on_the_part_after_earlier_setups()
}

impl SetupForm {
    /// The stock and zero the view draws: with what is under the pointer clicked, else as they stand.
    pub(crate) fn drawn(&self) -> Option<&solidcraft_engine::cmd::manufacture_pick::Preview> {
        let hovered = self.hovered.as_ref().and_then(|(_, p)| p.as_ref());
        hovered.or_else(|| self.preview.as_ref().and_then(|(_, p)| p.as_ref()))
    }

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
pub(crate) fn edit_setup_form(app: &SolveApp, program: &Value, s: &Value) -> SetupForm {
    let (bodies, setups) = stock_choices(app, program, Some(text(&s["id"])));
    SetupForm {
        editing: Some(text(&s["id"]).to_string()),
        vises_read: None,
        shop_reach: Default::default(),
        left_read: crate::manufacture_operation_form::PartRead::default(),
        name: text(&s["name"]).to_string(),
        op_number: s["op_number"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
        offset: offset_text(&s["wcs"]["offset"]),
        offset_place: offset_place_text(&app.session.doc, &s["offset_place"]),
        offset_place_was: offset_place_text(&app.session.doc, &s["offset_place"]),
        place: crate::manufacture_setup::Placement {
            earlier: earlier_setups(program, Some(text(&s["id"]))),
            ..crate::manufacture_setup::Placement::edit(bodies.clone(), s)
        },
        stock: crate::manufacture_stock::edit_fields(&app.session.doc, s, bodies, setups).with_casting(app),
        workholding: crate::manufacture_workholding::edit_fields(&app.session.doc, s),
        refit: s["stock_rule"].is_object(),
        machine: Some(s["machine"].as_str().unwrap_or_default().to_string()),
        machines: Vec::new(),
        list: MachineList::default(),
        travels: Default::default(),
        template: Default::default(),
        material: crate::manufacture_material::edit_fields(s),
        preview: None,
        hovered: None,
        zero_read: None,
        zero_moved: None,
        models_beside: 0,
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
    // "" is no machine. A new setup always says so: left out, the engine would pick one.
    match &f.machine {
        Some(m) => {
            p.insert("machine".into(), json!(m));
        }
        None if f.editing.is_none() => {
            p.insert("machine".into(), json!(""));
        }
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
    f.place.params(doc, &mut wcs, &mut p)?;
    p.insert("wcs".into(), Value::Object(wcs));
    if let Some((key, stock)) = crate::manufacture_stock::stock_param(doc, &f.stock)? {
        p.insert(key, stock);
    }
    if let Some(workholding) = crate::manufacture_workholding::workholding_param(doc, &f.workholding)? {
        p.insert("workholding".into(), workholding);
    }
    let (run_on, run_order) = crate::manufacture_same_part::params(&f.workholding);
    for (key, value) in [("run_on", run_on), ("run_order", run_order)] {
        p.extend(value.map(|v| (key.to_string(), v)));
    }
    if let Some(avoid) = crate::manufacture_workholding::clearance_param(doc, &f.workholding)? {
        p.insert("fixture_avoid".into(), avoid);
    }
    if let Some(bodies) = crate::manufacture_workholding::design_param(&f.workholding) {
        p.insert("fixture_bodies".into(), bodies);
    }
    f.material.params(&mut p);
    if f.offset_place.trim() != f.offset_place_was.trim() {
        // Typed as machine coordinates, it wins over the fixture's place.
        p.insert("offset_place".into(), json!({ "at": offset_place_at(doc, &f.offset_place)? }));
    } else if let Some(place) = crate::manufacture_on_machine::param(doc, &f.workholding)? {
        p.insert("offset_place".into(), place);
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
    crate::manufacture_casting_form::tick(app);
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
    // The workers below copy the session as it is now, so it has the fixture folder first; another
    // folder makes the toolpaths out of date without an edit, so live updates look again.
    let folder_changed = crate::manufacture_workholding::sync_fixture_folder(&mut app.session, &app.preferences);
    crate::manufacture_machine_shelf::tick(app, ctx);
    // The forms' starting values are at hand before one opens.
    SHOP_DEFAULTS.with(|c| c.borrow_mut().refresh(app.preferences.cam_tool_library.trim(), read_shop_file));
    // So does a vise's model file found changed.
    if w.fixture_files.tick(app, ctx) || folder_changed {
        log::info!("the fixture files or their folder changed: live updates look at the toolpaths again");
        w.live_saved = crate::manufacture_live::Saved::default();
    }
    w.posted_looks.tick(app, ctx);
    if !w.live_on {
        w.saved_toolpaths.tick(app, ctx);
    }
    if let Some(refused) = crate::manufacture_making::tick(app, ctx) {
        w.error = Some(refused);
    }
    crate::manufacture_stick_out::put_back(app, &mut w);
    crate::manufacture_start_tool::give_back(app, &mut w);
    for params in std::mem::take(&mut w.asked) {
        apply(app, ctx, &mut w, Some((crate::manufacture_toolpath_view::GENERATE_COMMAND, params)), AskedBy::List);
    }
    crate::frame_watch::step(app, "Manufacture files and Generate");
    let program = program(app);
    crate::frame_watch::step(app, "the program read for the window");
    // The open operation form's toolpath, made while it is open.
    let draft = match (&w.form, w.live_on) {
        (Some(Form::Operation(f)), true) => {
            w.live.type_is(&app.session.doc, f.editing.as_deref(), f.strategy, f.nothing_picked());
            w.live.wait = f.wait_for_heights(&app.session.doc);
            Some(f.draft(&app.session.doc, &program))
        }
        _ => None,
    };
    if let Some(Form::Operation(f)) = &mut w.form {
        let mfg = &app.session.doc.manufacture;
        let saved = f.editing.as_ref().and_then(|id| mfg.find_operation(id)).and_then(|(si, oi)| mfg.setups.get(si)?.operations.get(oi));
        f.unchanged = match (saved, &draft) {
            (Some(saved), Some(now)) => now.as_ref().is_some_and(|(_, op)| op == saved),
            // Nothing is made while it is open, so it is read here, and only where it says something.
            (Some(saved), None) if crate::manufacture_actions::stick_out(app, &saved.id).is_some() => {
                f.draft(&app.session.doc, &program).is_some_and(|(_, op)| op == *saved)
            }
            _ => false,
        };
    }
    match draft {
        Some(draft) => {
            let now = ctx.input(|i| i.time);
            crate::frame_watch::step(app, "the form read for its toolpath");
            let op = draft.as_ref().map(|(_, op)| op.id.clone());
            crate::manufacture_live::tick(app, ctx, &mut w.live, draft, now);
            // The open form's own, never one whose form waits: a later Generate goes on with that.
            if let Some(op) = op.filter(|op| w.live.took_over.contains(op) && crate::manufacture_making::making(app, op)) {
                crate::manufacture_making::taken_over(app, ctx, &op);
            }
            crate::frame_watch::step(app, "open form's toolpath");
        }
        None => {
            // The form stopped a Generate's work on its operation and is closed: looked at again.
            // With live updates off nothing would, so that Generate's share of it is asked again
            // (Verify Vera): one a person asked for is never left out with nothing said.
            let left = std::mem::take(&mut w.live.took_over);
            if !left.is_empty() {
                w.live_saved = crate::manufacture_live::Saved::default();
            }
            if !w.live_on {
                for op in left.iter().filter(|op| app.session.doc.manufacture.find_operation(op).is_some()) {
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
            // Live updates off, a form open: another type picked in it still takes the saved
            // toolpath off the screen.
            if let Some(Form::Operation(f)) = &w.form {
                w.live.type_is(&app.session.doc, f.editing.as_deref(), f.strategy, f.nothing_picked());
            }
            // Only now: the closed one's toolpath is handed over.
            crate::manufacture_open_forms::after_close(&app.session.doc, &mut w);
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
    match worked_on(w) {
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
    app.manufacture.as_ref().is_some_and(|w| w.document == app.session.document_id && (w.form.is_some() || w.open_forms.any()))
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
        Some(Form::BringOver(_)) => tr!("cmd.cam.setup.bring_over").to_string(),
        Some(Form::DeleteVersion(_)) => tr!("cmd.cam.setup.delete").to_string(),
        Some(Form::Fixtures(_)) => tr!("ui.cam.fixlib_heading").to_string(),
        Some(Form::Machines(_)) => tr!("ui.cam.machlib_heading").to_string(),
        Some(Form::Manual(f)) => crate::manufacture_versions::titled(app, tr!("cmd.cam.operation.manual_nc"), &f.setup),
        Some(Form::Program(f)) => crate::manufacture_versions::titled(app, tr!("ui.cam.nc.title"), &f.setup),
        Some(Form::Change(f)) => f.title(),
        Some(Form::Operation(f)) => crate::manufacture_versions::titled(app, tr!("ui.cam.operation_title"), &f.setup),
        None => tr!("ui.cam.operation_title").to_string(),
    }
}

/// Whether the program tree stands in the Browser's place: on the MANUFACTURE tab with the tree
/// open, unless Show the Browser is ticked. Leaving the tab gives the Browser back as it was.
pub(crate) fn replaces_browser(app: &SolveApp) -> bool {
    app.ui.tab == TAB && panel_available(app) && !app.ui.manufacture_browser
}

/// The form panel's body: the open setup or operation form.
pub(crate) fn form_content(app: &mut SolveApp, ui: &mut egui::Ui) {
    crate::manufacture_warnings::escape(ui.ctx());
    crate::manufacture_stock_joint::escape(app, ui.ctx());
    crate::frame_watch::step(app, "window up to the Manufacture form");
    side_room(ui, |ui| in_shop_unit(app, |app| form_content_in_unit(app, ui)));
    crate::frame_watch::step(app, "Manufacture form");
}

/// A refusal as the Manufacture panels show it: what went wrong, without the engine's
/// "invalid parameters for `command`: " in front (George, 2026-12-07: errors in shop words,
/// never command text).
pub(crate) fn shop_error(error: &str) -> &str {
    error
        .strip_prefix("invalid parameters for `")
        .and_then(|rest| rest.split_once("`: "))
        .map_or(error, |(_, text)| text)
        .trim_start_matches("expression: ")
}

/// Room left and right of a Manufacture panel's content, so labels and boxes don't run to the
/// panel's edges (George, 2026-12-07: "a bit more space on the left and right").
pub(crate) fn side_room(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let side = side_space() as i8;
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(side, 0)).show(ui, add);
}

/// The room [`side_room`] leaves on each side of a Manufacture panel's content.
fn side_space() -> f32 {
    solidcraft_theme::Tokens::get().space_8
}

pub(crate) fn form_content_in_unit(app: &mut SolveApp, ui: &mut egui::Ui) {
    let Some(mut w) = app.manufacture.take() else { return };
    if w.document != app.session.document_id || w.form.is_none() {
        app.manufacture = Some(w);
        return;
    }
    crate::manufacture_open_forms::lines(app, ui, &mut w);
    crate::manufacture_open_forms::settle(app, &mut w);
    let program = program(app);
    let mut run: Option<(&'static str, Value)> = None;
    let mut together = None;
    let error = w.error.clone();
    // How far an operation's toolpath has got, why it could not be made, or what to check on it.
    // A setup's line says what is missing. Either form's list opens beside it, never in it.
    let mut checks = None;
    if let Some(Form::Setup(f)) = &w.form {
        let (line, lines) = setup_checks(&app.session.doc, f);
        checks = Some(crate::manufacture_vises_read::line(ui.ctx(), f.vises_read.as_ref()).unwrap_or(line));
        if !lines.is_empty() {
            crate::manufacture_warnings::offer_draft(ui.ctx(), &setup_name(app, f), std::sync::Arc::new(lines), ui.max_rect());
        }
    }
    if let Some(Form::Operation(f)) = &mut w.form {
        let mut lines = w.live.lines(&app.session.doc);
        let math = crate::manufacture_formula_boxes::wrong(app, ui.ctx());
        if let Some(words) = f.editing.as_ref().and_then(|op| math.get(op)) {
            lines.extend(words.iter().map(|line| crate::manufacture_warnings::Line::words(line, true)));
        }
        lines.extend(f.no_depth(&app.session.doc).map(|words| crate::manufacture_warnings::Line::words(words, false)));
        lines.extend(f.cuts_into_floor(&app.session.doc).map(|words| crate::manufacture_warnings::Line::words(&words, true)));
        checks = w.live.checks(ui.ctx(), &lines, crate::length_input::unit(&app.session.doc));
        // Opened and unchanged while a Generate makes it: that one's progress.
        if checks.as_ref().is_none_or(|c| c.then != Then::Stop && c.tone != ui_kit::StatusTone::Error)
            && let Some(op) = f.editing.as_deref()
            && let Some(Some(done)) = crate::manufacture_making::row(app, op)
        {
            let line = crate::manufacture_generate::generating_words(ui.ctx(), done, crate::manufacture_making::seconds(app, op));
            checks = Some(Checks { line, then: Then::Nothing, tone: ui_kit::StatusTone::Dim, cut_time: None });
        }
        if f.save_waits() {
            checks =
                Some(Checks { line: tr!("ui.cam_op_save_waits").to_string(), then: Then::Nothing, tone: ui_kit::StatusTone::Dim, cut_time: None });
        }
        // Between a typed value and its toolpath there is nothing to say, and the line keeps its
        // room: the form's rows moved under the pointer as it came and went (2026-12-23).
        let saved = f.editing.as_deref().filter(|_| w.live.shown().is_none());
        let saved =
            saved.and_then(|op| solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&app.session).into_iter().find(|t| t.operation == op));
        if !f.probe_depth_typed {
            f.probe_depth_made = w.live.shown().filter(|(_, now)| *now).map(|(t, _)| t).or(saved.as_ref()).and_then(|t| t.probe_depth);
        }
        checks.get_or_insert_with(Checks::quiet).cut_time = Some(w.live.cut_time(saved.map(|t| t.cut_time)));
        // An open list closes by itself once there is nothing left to check.
        if !lines.is_empty() {
            crate::manufacture_warnings::offer_draft(ui.ctx(), &f.name, std::sync::Arc::new(lines), ui.max_rect());
        }
    }
    // Every form scrolls in the same place: another one opens at its top, not where the last was left.
    let top = std::mem::take(&mut w.opened);
    let mut to_setup = None;
    let mut add_machine = false;
    let pressed = with_pinned_checks(ui, "cam_form", top, error.as_deref().map(shop_error), checks.as_ref(), |ui| {
        // Every form's headings and field labels carry their picture (George, 2026-12-17).
        let icons = crate::manufacture_label_icons::for_label;
        // A box keeps the cursor and what is typed in it until the person leaves it, whatever
        // comes and goes above it (George, 2026-12-23: "i keep getting kicked out of the text boxes").
        ui_kit::with_label_icons(ui, icons, |ui| {
            ui_kit::with_steady_rows(ui, |ui| match w.form.take() {
                Some(Form::Setup(mut f)) => {
                    let open = setup_form(app, ui, &mut f, &mut run, &mut w.error);
                    // A save that waits for a vise to be read keeps where to go after it.
                    if f.vises_read.is_none() {
                        w.to_design = f.workholding.to_design.take().map(|fixture| (f.editing.clone(), fixture));
                    }
                    add_machine = open && std::mem::take(&mut f.list.add);
                    f.list.waits = add_machine;
                    w.form = open.then_some(Form::Setup(f));
                }
                Some(Form::Operation(mut f)) => {
                    w.form = crate::manufacture_operation_form::show(app, ui, &program, &mut f, &mut run, &mut w.error).then_some(Form::Operation(f))
                }
                Some(Form::SaveTemplate(mut f)) => {
                    w.form = crate::manufacture_templates::save_form(app, ui, &mut f, &mut run, &mut w.error).then_some(Form::SaveTemplate(f))
                }
                Some(Form::BringOver(mut f)) => {
                    w.form = crate::manufacture_versions::bring_form(app, ui, &mut f, &mut run, &mut w.error).then_some(Form::BringOver(f))
                }
                Some(Form::DeleteVersion(f)) => {
                    w.form = crate::manufacture_versions::delete_form(app, ui, &f, &mut run, &mut w.error).then_some(Form::DeleteVersion(f))
                }
                Some(Form::Fixtures(mut f)) => w.form = crate::manufacture_fixture_library::show(app, ui, &mut f).then_some(Form::Fixtures(f)),
                Some(Form::Machines(mut f)) => {
                    let open = crate::manufacture_machine_library::show(app, ui, &mut f);
                    if let Some(id) = f.made.take() {
                        w.open_forms.give_machine(&id);
                    }
                    w.form = open.then_some(Form::Machines(f));
                }
                Some(Form::Manual(mut f)) => {
                    w.form = crate::manufacture_manual_form::show(app, ui, &program, &mut f, &mut run, &mut w.error).then_some(Form::Manual(f))
                }
                Some(Form::Program(mut f)) => {
                    let mut pressed = None;
                    let open = crate::manufacture_nc_program::show_form(app, ui, &program, &mut f, &mut pressed, &mut w.error);
                    to_setup = f.to_setup.then(|| f.setup.clone());
                    w.form = open.then_some(Form::Program(f));
                    if let Some(p) = pressed {
                        (run, w.nc_pressed) = (Some(p.run), Some((p.post_as, p.post)));
                    }
                }
                Some(Form::Change(mut f)) => {
                    w.form = crate::manufacture_change_several::show(app, ui, &mut f, &mut together, &mut w.error).then_some(Form::Change(f))
                }
                None => {}
            })
        });
    });
    match pressed {
        // A slow toolpath need not be waited for.
        Some(Then::Stop) => {
            w.live.stop();
            // Nor is anything else made by itself until the design changes.
            w.live.took_over.clear();
            w.live_saved = crate::manufacture_live::Saved::held(app.session.work_revision());
        }
        Some(Then::Show) => crate::manufacture_warnings::open(app, ui.ctx(), crate::manufacture_warnings::Of::Draft),
        Some(Then::Nothing) | None => {}
    }
    if let Some(steps) = together {
        match app.run_as_one(&steps) {
            Ok(()) => {
                w.form = None;
                w.resized.clear();
            }
            Err(e) => w.error = Some(e),
        }
    }
    if w.form.is_none() {
        w.error = None;
    }
    if add_machine {
        w.open_form(Form::Machines(Box::new(crate::manufacture_machine_library::MachinesForm::add_one())));
    }
    if let Some(setup) = to_setup {
        row_action(app, &program, &mut w, RowAction::EditSetup(setup), &mut run);
    }
    let ctx = ui.ctx().clone();
    let saving = run.is_some();
    apply(app, &ctx, &mut w, run, AskedBy::Form);
    if saving && w.form.is_none() {
        // Saved: the sizes its tool was given stay.
        w.resized.clear();
    }
    let to_design = w.to_design.take().filter(|_| w.error.is_none() && w.form.is_none());
    if let Some((editing, fixture)) = to_design
        && let Some(setup) = editing.or_else(|| match &w.pick {
            Some(Pick::Setup(id)) => Some(id.clone()),
            _ => None,
        })
    {
        change_in_design(app, &mut w, &setup, &fixture);
    }
    let post = w.nc_pressed.take().filter(|_| w.error.is_none()).and_then(|(post_as, post)| Some((w.nc.clone()?, post_as, post)));
    app.manufacture = Some(w);
    if let Some((id, post_as, post)) = post {
        crate::manufacture_post_as::pick(&mut app.manufacture_actions.post_as, &id, post_as);
        if post {
            crate::manufacture_actions::post_program(app, &id, None);
        }
    }
}

/// Goes to the component of `fixture` of the saved `setup` on the Design tabs, to change it there.
fn change_in_design(app: &mut SolveApp, w: &mut ManufactureWindow, setup: &str, fixture: &str) {
    match app.run("cam.setup.fixture_in_design", json!({ "setup": setup, "fixture": fixture })) {
        Ok(_) => {
            app.ui.ribbon_context = None;
            app.ui.tab = "MODEL".into();
            crate::workspace::sync_context(app);
        }
        Err(e) => w.error = Some(e),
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
    crate::manufacture_stock_joint::escape(app, ui.ctx());
    in_shop_unit(app, |app| panel_content_in_unit(app, ui));
}

/// Simulate, Post, the In-process stock box and the view button, above the part of the panel that
/// scrolls: always in sight and always in one place, however many toolpaths and red lines there are.
fn pinned(app: &mut SolveApp, ui: &mut egui::Ui, program: &Value, w: &mut ManufactureWindow) {
    let setups = program["setups"].as_array().map(Vec::as_slice).unwrap_or_default();
    // Simulate and Post act on the picked setup, or the setup of the picked operation; with one
    // setup and nothing picked, on that one. With several setups and none picked the buttons
    // still show, greyed with the reason.
    let shows = !setups.is_empty() || app.manufacture_actions.running.is_some() || crate::manufacture_playback_view::active(ui.ctx());
    let mut stock_left = shows;
    ui.horizontal(|ui| {
        if shows {
            let target = target_setup(w, setups);
            let picked = picked_operations(w);
            let one = if let [one] = picked.as_slice() { Some(one.as_str()) } else { None };
            if let Some((form, why)) = crate::manufacture_actions::buttons(app, ui, target.as_deref(), one, w.nc.as_deref()) {
                w.open_form(Form::Program(Box::new(form)));
                w.error = why;
            }
        }
        let side = ui_kit::row_height();
        let gap = ui.spacing().item_spacing.x;
        if shows {
            // In its full words where they fit with the button beside it, else the one word; where
            // not even that does, the button is only the one in the view.
            let room = ui.available_width() - side - gap;
            let (full, short) = (tr!("ui.cam.show_stock"), tr!("ui.cam.show_stock_short"));
            let fits = |words: &str, button: bool| {
                let beside = if button { side + gap } else { 0.0 };
                ui_kit::icon_label_width(ui, words, Some("cam_stock"), false) + side + beside <= room
            };
            let ways = [(full, true), (short, true), (full, false), (short, false)];
            if let Some((words, button)) = ways.into_iter().find(|(w, b)| fits(w, *b)) {
                stock_box(app, ui, words, button);
                stock_left = false;
            }
        }
        view_button(app, ui, w);
    });
    if stock_left {
        ui.horizontal(|ui| stock_box(app, ui, tr!("ui.cam.show_stock"), true));
    }
}

/// The button at the end of the top row: what the panel and the view show, each with its check mark.
fn view_button(app: &mut SolveApp, ui: &mut egui::Ui, w: &mut ManufactureWindow) {
    let side = ui_kit::row_height();
    let (left, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(side), side), egui::Sense::hover());
    let at = egui::Rect::from_min_max(egui::pos2(left.right() - side, left.top()), left.max);
    let button = ui_kit::icon_button_at(ui, at, "settings", tr!("ui.cam.panel_view"));
    crate::scenario::publish_target("cam:view", button.rect);
    let item = |id: &str, words: &str, icon: &str, on: bool, tip: &str| {
        let mut item = ui_kit::Item::action(id, words, icon).checked(on).keep_open(true);
        item.tip = (!tip.is_empty()).then(|| tip.to_string());
        item
    };
    let two_lines = app.preferences.cam_two_lines;
    let behind = app.preferences.cam_lines_behind;
    let browser = app.ui.manufacture_browser;
    let check = !app.manufacture_actions.check.off;
    let items = [
        item("cam_two_lines", tr!("ui.cam.two_lines"), "list", two_lines, tr!("help.cam.two_lines")),
        item("cam_color_by_feed", tr!("ui.cam.color_by_feed"), "appearance", w.feed_colours, ""),
        item("cam_behind_faint", tr!("ui.cam.behind_faint"), "style_hidden_edges", behind == 1, tr!("help.cam.behind_faint")),
        item("cam_behind_hidden", tr!("ui.cam.behind_hidden"), "eye", behind == 2, tr!("help.cam.behind_hidden")),
        // The Browser beside the tree, for the prints and annotations.
        item("cam_show_browser", tr!("ui.cam.show_browser"), "document_browser", browser, tr!("help.cam.show_browser")),
        ui_kit::Item::sep(),
        item("cam_live_toolpaths", tr!("ui.cam.live_toolpaths"), "cam_generate", w.live_on, tr!("help.cam.live_toolpaths")),
        item("cam_check_background", tr!("manufacture.output.check_background"), "shield", check, tr!("manufacture.output.check_background_hover")),
    ];
    let Some(picked) = ui_kit::Menu::button_items(&button, &items) else { return };
    match picked.id.as_str() {
        "cam_two_lines" => app.preferences.cam_two_lines = !two_lines,
        "cam_behind_faint" => app.preferences.cam_lines_behind = if behind == 1 { 0 } else { 1 },
        "cam_behind_hidden" => app.preferences.cam_lines_behind = if behind == 2 { 0 } else { 2 },
        "cam_color_by_feed" => w.feed_colours = !w.feed_colours,
        "cam_show_browser" => {
            app.ui.manufacture_browser = !browser;
            // Also a Browser hidden on the design tabs, or this would show nothing.
            app.ui.show_browser |= !browser;
        }
        "cam_live_toolpaths" => {
            w.live_on = !w.live_on;
            app.preferences.cam_live_toolpaths = w.live_on;
        }
        "cam_check_background" => app.manufacture_actions.check.off = check,
        _ => {}
    }
}

/// The most of the panel its bottom lines take: a long one scrolls there.
const FOOT_MOST: f32 = 0.45;

/// Under the list and always in sight: what is being made or checked with its Stop, else how the
/// setup stands, and the last post's answer. Returns the room it kept, for this frame only, for a
/// line that went away.
fn foot(app: &mut SolveApp, ui: &mut egui::Ui, program: &Value, w: &mut ManufactureWindow) -> f32 {
    let t = solidcraft_theme::Tokens::get();
    ui.painter().hline(ui.clip_rect().x_range(), ui.min_rect().top(), egui::Stroke::new(1.0, t.border));
    ui.add_space(t.space_4);
    let top = ui.cursor().top();
    generate_lines(app, ui, program, w);
    if let Some(note) = crate::manufacture_stock_view::status(ui.ctx()) {
        ui_kit::text(ui, &note, ui_kit::Text::Note("cam_stock_status"));
    }
    // One of these going away would lift the buttons under it for the frame it goes in, and a press
    // or a release just then missed them: its room is kept for that frame.
    let high = ui.cursor().top() - top;
    let was = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(egui::Id::unique("cam_foot_lines"), high), high));
    let kept = (was - high).max(0.0);
    ui.add_space(kept);
    // For the setup the buttons at the top act on. With several setups and none picked a running
    // Simulate or Post keeps its line and Stop.
    let setups = program["setups"].as_array().map(Vec::as_slice).unwrap_or_default();
    let target = target_setup(w, setups);
    if !setups.is_empty() || app.manufacture_actions.running.is_some() {
        // An id of its own: a button's would else change with the count of lines over it, and a
        // press on it then ends with that line.
        let own = egui::UiBuilder::new().scope_id(egui::Id::unique("cam_foot_actions"));
        ui.scope_builder(own, |ui| crate::manufacture_actions::show(app, ui, target.as_deref(), w.nc.as_deref()));
    }
    kept
}

fn panel_content_in_unit(app: &mut SolveApp, ui: &mut egui::Ui) {
    let Some(mut w) = crate::manufacture_making::take_window(app) else { return };
    if w.document != app.session.document_id {
        app.manufacture = Some(w);
        return;
    }
    crate::manufacture_copy::finish(app, &ui.ctx().clone(), &mut w);
    let program = program(app);
    let mut run: Option<(&'static str, Value)> = None;
    // The panel's section headings and check boxes carry their pictures, as the forms' do.
    let icons = crate::manufacture_label_icons::for_label;
    side_room(ui, |ui| ui_kit::with_label_icons(ui, icons, |ui| pinned(app, ui, &program, &mut w)));
    // The rest scrolls, so nothing in it can push the other lines out of reach (George,
    // 2026-12-23: "i still cant scroll when all of these errors pile up").
    // The lines at the bottom keep their room: as high as they were a frame ago.
    let foot_id = ui.scope_id().with("cam_foot_height");
    let all = ui.available_height();
    let foot_was = ui.data(|d| d.get_temp::<f32>(foot_id)).unwrap_or_default().min(all * FOOT_MOST);
    egui::ScrollArea::vertical().id_salt("cam_panel").max_height((all - foot_was).max(0.0)).auto_shrink([false, false]).show(ui, |ui| {
        side_room(ui, |ui| {
            if w.form.is_none()
                && let Some(e) = &w.error
            {
                ui_kit::text(ui, shop_error(e), ui_kit::Text::Error("cam_error"));
            }
            crate::manufacture_copy::looking_row(ui, &mut w);
            if w.form.is_none()
                && let Some(note) = &w.note
            {
                ui_kit::text(ui, note, ui_kit::Text::Note("cam_note"));
            }
            ui_kit::with_label_icons(ui, icons, |ui| program_view(app, ui, &program, &mut w, &mut run));
        });
    });
    let mut kept = 0.0;
    let drawn = egui::ScrollArea::vertical().id_salt("cam_foot").max_height(all * FOOT_MOST).auto_shrink([false, true]).show(ui, |ui| {
        side_room(ui, |ui| ui_kit::with_label_icons(ui, icons, |ui| kept = foot(app, ui, &program, &mut w)));
    });
    let foot_now = drawn.content_size.y + ui.spacing().item_spacing.y - kept;
    if (foot_now.min(all * FOOT_MOST) - foot_was).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(foot_id, foot_now));
        ui.ctx().request_repaint();
    }
    let ctx = ui.ctx().clone();
    apply(app, &ctx, &mut w, run, AskedBy::List);
    app.manufacture = Some(w);
}

/// The picked operation: a Generate makes it before the others.
fn picked_id(w: &ManufactureWindow) -> Option<String> {
    match worked_on(w) {
        Some(Pick::Operation(id)) => Some(id.clone()),
        _ => None,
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
pub(crate) fn keep_form(doc: &solidcraft_engine::doc::Document, form: Form) -> Option<Form> {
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
        Form::BringOver(f) => f.stands(&doc.manufacture).then_some(Form::BringOver(f)),
        Form::DeleteVersion(f) => has(&f.setup).then_some(Form::DeleteVersion(f)),
        Form::Fixtures(f) => Some(Form::Fixtures(f)),
        Form::Machines(f) => Some(Form::Machines(f)),
        Form::Program(f) => {
            let kept = f.editing.as_deref().is_none_or(|id| doc.manufacture.nc_programs.iter().any(|p| p.id == id));
            (kept && has(&f.setup)).then_some(Form::Program(f))
        }
        Form::Change(f) => f.kept(doc).map(|f| Form::Change(Box::new(f))),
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
        app.run(id, params)
    };
    // Saving a form with nothing changed is a save: the form closes quietly (George, 2026-12-08).
    let result = match result {
        Err(e) if e.contains("nothing to change") => {
            // Nor is the refusal left as a pop-up after it.
            app.status = None;
            Ok(Value::Null)
        }
        other => other,
    };
    match result {
        Ok(v) => {
            w.error = None;
            w.note = kept_feeds(&app.session.doc, &v)
                .or_else(|| crate::manufacture_templates::not_kept(&v))
                .or_else(|| not_in_design(&v))
                .or_else(|| crate::manufacture_copy::notes(&v));
            w.open_forms.keep(&app.session.doc);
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

/// What to say when a saved setup's new fixtures couldn't be brought into the design: which ones,
/// and what to press later.
fn not_in_design(answer: &Value) -> Option<String> {
    let names: Vec<&str> = answer["not_in_design"].as_array()?.iter().filter_map(Value::as_str).collect();
    (!names.is_empty()).then(|| tr!("ui.cam.fix_not_in_design", names = &names.join(", ")).to_string())
}

/// The In-process stock box beside Simulate and Post ([`pinned`]), saying `words`, and while
/// it is ticked its Solid / See-through `button`.
fn stock_box(app: &mut SolveApp, ui: &mut egui::Ui, words: &str, button: bool) {
    let mut stock = crate::manufacture_stock_view::shown(ui.ctx());
    let hover = format!("{}\n{}", tr!("ui.cam.show_stock"), tr!("help.cam.show_stock"));
    let tick = ui_kit::checkbox_icon(ui, words, "cam_stock", &mut stock).backing_on_hover_text(hover);
    crate::scenario::publish_target("cam:show-stock", tick.rect);
    if tick.changed() {
        crate::manufacture_stock_view::set_shown(ui.ctx(), stock);
    }
    if stock && button {
        crate::manufacture_stock_view::solid_icon(app, ui);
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
    let for_what = solidcraft_engine::cmd::manufacture_generate_order::waits_for(&app.session, op, &left).and_then(|id| made_name(app, program, &id));
    match for_what {
        Some(name) => tr!("ui.cam.generate_waiting_for", name = &name).to_string(),
        None => tr!("ui.cam.generate_waiting").to_string(),
    }
}

/// The name of toolpath `op` where what is generated is said, with its machine when its op is on more
/// than one: the copies have the same name, and only one of them is in sight in a narrow panel.
pub(crate) fn made_name(app: &SolveApp, program: &Value, op: &str) -> Option<String> {
    let (s, o) = operations(program).find(|(_, o)| o["id"] == op)?;
    let name = text(&o["name"]);
    Some(match crate::manufacture_versions::machine_among(&app.session.doc.manufacture, text(&s["id"])) {
        Some(machine) => tr!("ui.cam.versions_named", name = name, machine = &machine).to_string(),
        None => name.to_string(),
    })
}

/// The lines about Generate: the one being made (which operation, how far, and Stop beside it),
/// or how many the last Stop left. How long one took is on its row's hover.
fn generate_lines(app: &mut SolveApp, ui: &mut egui::Ui, program: &Value, w: &mut ManufactureWindow) {
    if let Some((now, held)) = crate::manufacture_making::progress(app) {
        let name = |op: &str| made_name(app, program, op).unwrap_or_else(|| op.to_string());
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
            w.live.took_over.clear();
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
}

/// Which list a click on a row's count asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowList {
    /// What Simulate and Post found in the setup.
    Found,
    /// What the toolpath's own making gave.
    Own,
}

/// What stands before the eye in a toolpath's row: how many problems it has in red, and how many
/// warnings in yellow, each only when there are some. A Generate or a check that ends changes the
/// numbers and never moves a row, which a line under it did (Wren and Vera, 2026-12-24).
struct Marks {
    /// The background check's state; none for one it has no word on (suppressed, or cuts nothing).
    check: Option<crate::manufacture_actions::OpCheck>,
    /// How many problems the check found in it as it is now.
    found: usize,
    /// While it is checked again, how many it had before: that stays, faded.
    before: usize,
    /// What its own making gave: red where some of the work was not done or not checked.
    own: crate::manufacture_warnings::Counts,
}

impl Marks {
    /// The radius of the dot of a toolpath with no problems.
    const DOT: f32 = 3.5;
    /// Clear between the marks, and between them and the name.
    const GAP: f32 = 6.0;

    /// The marks of toolpath `id`. None of the check on one that cuts nothing: a green one would
    /// read as done.
    fn of(app: &SolveApp, made: &crate::manufacture_toolpath_view::Made, id: &str, suppressed: bool) -> Self {
        use crate::manufacture_actions as actions;
        let checked = !suppressed && !made.cuts_nothing(id);
        Marks {
            check: checked.then(|| actions::operation_check(app, id)),
            found: if checked { actions::operation_problems(app, id) } else { 0 },
            before: if checked { actions::problems_before(app, id) } else { 0 },
            own: made.warnings(id),
        }
    }

    /// With `count` numbers its math no longer makes.
    fn and_math(mut self, count: usize) -> Self {
        self.own.red += count;
        self
    }

    /// How many problems it has now. The two kinds are never the same problem twice: what the
    /// making left undone is not among what the check counts.
    fn red(&self) -> usize {
        self.found + self.own.red
    }

    /// The count in red, and whether it is of now.
    fn problems(&self) -> Option<(usize, bool)> {
        match (self.red(), self.before) {
            (0, 0) => None,
            (0, before) => Some((before, false)),
            (now, _) => Some((now, true)),
        }
    }

    fn width(ui: &egui::Ui, count: usize) -> f32 {
        rows::pill_width(ui, count) + Self::GAP
    }

    /// Whether the check's own state has a dot: with a warning beside it "clear" needs none.
    fn state_shows(&self) -> bool {
        use crate::manufacture_actions::OpCheck;
        self.check.as_ref().is_some_and(|c| *c != OpCheck::Clear || self.own.other == 0)
    }

    /// The room they take, points: a name gets the rest of the row.
    fn room(&self, ui: &egui::Ui) -> f32 {
        let red = match self.problems() {
            Some((n, _)) => Self::width(ui, n),
            // From the row's end, as the dot is placed in `show`, and clear of what is before it.
            None if self.state_shows() => 0.5 * rows::pill_width(ui, 1) + 2.0 * Self::DOT + Self::GAP,
            None => 0.0,
        };
        red + if self.own.other > 0 { Self::width(ui, self.own.other) } else { 0.0 }
    }

    /// Draws them at the end of `row`; the list a click asked for. With no problems the check's
    /// state is a dot (George, 2026-12-08): filled once checked as it is now and clear, a ring
    /// while it is checked or until it is. What each means is on hover.
    fn show(&self, ui: &egui::Ui, row: egui::Rect, key: &str, newer: &dyn Fn() -> Vec<String>) -> Option<RowList> {
        use crate::manufacture_actions::OpCheck;
        // A fixture changed in the library is why, and what to do about it: asked for only on hover.
        let with_why = |ui: &mut egui::Ui, words: &str| {
            ui.label(words);
            if self.check == Some(OpCheck::NotChecked) {
                for name in newer() {
                    ui.label(tr!("ui.cam.since.library", name = &name));
                }
            }
        };
        let t = solidcraft_theme::Tokens::get();
        let mut asked = None;
        let mut right = row.right();
        let state = self.check.as_ref().map(|check| match check {
            OpCheck::Clear => (t.form_success, true, tr!("ui.cam.check_clear").to_string()),
            OpCheck::Rubs => (t.warning, true, tr!("ui.cam.check_rubs").to_string()),
            OpCheck::Problems(n) => (t.error, true, tr!("manufacture.output.operation_problems", count = &n.to_string()).to_string()),
            OpCheck::Checking => (t.accent, false, tr!("ui.cam.check_running").to_string()),
            OpCheck::Unchecked(why) => (t.warning, false, tr!("ui.cam.check_left", why = why).to_string()),
            OpCheck::NotChecked => (t.text_dim, false, tr!("ui.cam.check_not_yet").to_string()),
        });
        let spot = if let Some((count, now)) = self.problems() {
            let spot = rows::pill(ui, egui::pos2(right, row.center().y), count, if now { t.error } else { t.error.gamma_multiply(FADED) });
            crate::scenario::publish_target(&format!("cam:problems:{key}"), spot);
            // The list holds only what is found now: a faded count has nothing to open yet.
            let sense = if now { egui::Sense::click() } else { egui::Sense::hover() };
            let mut mark = ui.interact(spot, ui.scope_id().with(("cam_check_mark", key)), sense);
            // What of it its own making left undone or not checked.
            if self.own.red > 0
                && let Some((words, _)) = crate::manufacture_warnings::summary(self.own)
            {
                mark = mark.on_hover_text(words);
            }
            // "Checked and clear" has no place on a red number.
            if let Some((_, _, words)) = state.as_ref().filter(|_| self.check != Some(OpCheck::Clear)) {
                mark = mark.on_hover_ui(|ui| with_why(ui, words));
            }
            if now && mark.on_hover_text(tr!("ui.cam.warnings.open_tip")).clicked() {
                asked = Some(if self.found > 0 { RowList::Found } else { RowList::Own });
            }
            Some(spot)
        } else if let Some((colour, filled, words)) = state.filter(|_| self.state_shows()) {
            // In the middle of the column a count takes.
            let at = egui::pos2(row.right() - 0.5 * rows::pill_width(ui, 1), row.center().y);
            if filled {
                ui.painter().circle_filled(at, Self::DOT, colour);
            } else {
                ui.painter().circle_stroke(at, Self::DOT, egui::Stroke::new(1.0, colour));
            }
            let spot = egui::Rect::from_center_size(at, egui::Vec2::splat(4.0 * Self::DOT));
            // What is normal for the toolpath has no number on its row: the dot opens its list.
            let rubs = self.check == Some(OpCheck::Rubs);
            let sense = if rubs || self.own.quiet > 0 { egui::Sense::click() } else { egui::Sense::hover() };
            let mut mark = ui.interact(spot, ui.scope_id().with(("cam_check_mark", key)), sense).on_hover_ui(|ui| with_why(ui, &words));
            if self.own.quiet > 0 {
                mark = mark.on_hover_text(tr!("ui.cam.warnings.details_row", count = &self.own.quiet.to_string()));
            }
            if mark.clicked() {
                asked = Some(if rubs { RowList::Found } else { RowList::Own });
            }
            Some(spot)
        } else {
            None
        };
        if let Some(spot) = spot {
            crate::scenario::publish_target(&format!("cam:check-mark:{key}"), spot);
            right = spot.left().min(right) - 0.5 * Self::GAP;
        }
        if self.own.other > 0 {
            let spot = rows::pill(ui, egui::pos2(right, row.center().y), self.own.other, t.warning);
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

/// A cut time as a row shows it.
fn cut_time_galley(ui: &egui::Ui, time: &str) -> std::sync::Arc<egui::Galley> {
    let t = solidcraft_theme::Tokens::get();
    ui.painter().layout_no_wrap(time.to_string(), egui::FontId::proportional(t.font_label), t.form_ink)
}

/// The room a row's cut time takes before its marks, points.
fn cut_time_room(ui: &egui::Ui, time: Option<&crate::manufacture_toolpath_view::CutTimeLine>) -> f32 {
    time.map_or(0.0, |time| cut_time_galley(ui, &time.short).size().x + 2.0 * Marks::GAP)
}

/// How long a row's toolpaths cut for, before its marks (`marks` wide), where it reads without
/// picking the row or hovering it (George, 2026-12-24).
fn draw_cut_time(ui: &egui::Ui, row: egui::Rect, marks: f32, key: &str, time: Option<&crate::manufacture_toolpath_view::CutTimeLine>) {
    let Some(time) = time else { return };
    let galley = cut_time_galley(ui, &time.short);
    let at = egui::pos2(row.right() - marks - Marks::GAP - galley.size().x, row.center().y - galley.size().y / 2.0);
    crate::scenario::publish_target(&format!("cam:cut-time:{key}"), egui::Rect::from_min_size(at, galley.size()));
    ui.painter().galley(at, galley, solidcraft_theme::Tokens::get().form_ink);
}

/// `row` with what its cut time counts, and how long its toolpaths took to generate, on hover.
fn hover_times(row: egui::Response, cut: Option<&crate::manufacture_toolpath_view::CutTimeLine>, generated: Option<String>) -> egui::Response {
    let words: Vec<String> = cut.map(|c| c.words.clone()).into_iter().chain(generated).collect();
    if words.is_empty() { row } else { row.on_hover_text(words.join("\n")) }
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
/// drawn this frame and the pointer: of rows beside each other, the ones it is over or nearest to.
pub(crate) fn drop_slot(rows: &[DropRow], at: egui::Pos2) -> Option<(usize, usize, [egui::Pos2; 2])> {
    let whole = rows.first()?.0.x_range();
    let under = |r: &&DropRow| in_column(r.0, whole, at.x);
    let y = at.y;
    let (rect, above, below) =
        rows.iter().filter(under).find(|r| r.0.top() <= y && y < r.0.bottom()).or_else(|| rows.iter().rfind(under).filter(|r| y >= r.0.bottom()))?;
    if y < rect.center().y {
        Some((above.0, above.1, [rect.left_top(), rect.right_top()]))
    } else {
        Some((below.0, below.1, [rect.left_bottom(), rect.right_bottom()]))
    }
}

/// Whether `row` is in the column that `x` is in; past either side of the `whole` list, the column there.
fn in_column(row: egui::Rect, whole: egui::Rangef, x: f32) -> bool {
    let x = x.clamp(whole.min, whole.max.max(whole.min));
    // Columns' sides are added up, so the last one's can end a hair short.
    row.left() <= x && (x < row.right() || row.right() >= whole.max - 0.5)
}

/// What a row's menu or double-click asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowAction {
    NewSetup,
    EditSetup(String),
    NewOperation(String),
    EditOperation(String),
    /// A new Manual NC entry in the setup, right after the operation when one is given.
    NewManual {
        setup: String,
        after: Option<String>,
    },
    SaveTemplate(String),
    /// Copy these toolpaths.
    Copy(Vec<String>),
    /// Paste the copied toolpaths into the setup, under the operation when one is given.
    Paste {
        setup: String,
        after: Option<String>,
    },
    /// Ask whether to delete a setup that a later one goes on from.
    DeleteVersion(crate::manufacture_versions::DeleteVersion),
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
    /// Post some of the setup's toolpaths as a try, or all of them as its program.
    PostPart {
        setup: String,
        part: crate::manufacture_post_rest::Part,
    },
    /// Show a file in its folder.
    ShowFile(String),
}

/// A setup row's right-click menu; `m` says the name of its next part, and `machines` (id and name)
/// are those it can be copied for.
pub(crate) fn setup_menu(
    id: &str,
    m: &solidcraft_engine::doc::manufacture::Manufacture,
    machines: Vec<(String, String)>,
) -> Vec<(ui_kit::Item, RowAction)> {
    use crate::manufacture_versions::{copy_item, free_machines};
    // "Maybe that should be a right-click option" (George, 2026-12-27).
    let copies: Vec<(ui_kit::Item, RowAction)> = free_machines(m, id, machines)
        .into_iter()
        .map(|(machine, name)| {
            let copy = RowAction::Run("cam.setup.copy_for_machine", json!({ "setup": id, "machine": machine }));
            (ui_kit::Item::action(&copy_item(&machine), &name, "cam_machine"), copy)
        })
        .collect();
    let under = copies.iter().map(|(item, _)| item.clone()).collect();
    let part = solidcraft_engine::cmd::manufacture_next_part::split(&m.setups, &m.nc_programs, id).map(|s| s.name).unwrap_or_default();
    let delete = match crate::manufacture_versions::DeleteVersion::asked(m, id) {
        Some(ask) => RowAction::DeleteVersion(ask),
        None => RowAction::Run("cam.setup.delete", json!({ "setup": id })),
    };
    let mut menu = vec![
        (ui_kit::Item::action("cam:edit", tr!("ui.cam.edit"), "edit"), RowAction::EditSetup(id.into())),
        (ui_kit::Item::action("cam:new_operation", tr!("cmd.cam.operation.create"), "cam_program"), RowAction::NewOperation(id.into())),
        (
            ui_kit::Item::action("cam:new_manual", tr!("cmd.cam.operation.manual_nc"), "cam_manual_nc"),
            RowAction::NewManual { setup: id.into(), after: None },
        ),
        (
            ui_kit::Item::action("cam:generate", tr!("ui.cam.generate"), "cam_generate"),
            RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "setup": id })),
        ),
        // Watch the setup cut, from its start (George, 2026-12-09: "right click and simulate").
        (
            ui_kit::Item::action("cam:simulate", tr!("manufacture.output.simulate"), "cam_simulate"),
            RowAction::Simulate { setup: id.into(), operation: None },
        ),
        // OP50 and OP50-2 (George, 2026-12-26: "rightclick on the setup and make part 2").
        (
            ui_kit::Item::action("cam:next_part", &tr!("ui.cam.next_part", name = &part), "copy"),
            RowAction::Run("cam.setup.next_part", json!({ "setup": id })),
        ),
        (
            ui_kit::Item::submenu("cam:copy_for_machine", tr!("cmd.cam.setup.copy_for_machine"), "cam_machine", under).on(!copies.is_empty()),
            RowAction::EditSetup(id.into()),
        ),
        (ui_kit::Item::action("cam:save_template", tr!("cmd.cam.setup.save_template"), "cam_template"), RowAction::SaveTemplate(id.into())),
        (ui_kit::Item::action("cam:delete", tr!("ui.cam.delete"), "delete"), delete),
    ];
    menu.extend(copies);
    menu
}

/// An operation row's right-click menu; `ops` are its setup's operation ids in order.
pub(crate) fn operation_menu(id: &str, setup: &str, suppressed: bool, ops: &[&str]) -> Vec<(ui_kit::Item, RowAction)> {
    let at = ops.iter().position(|o| *o == id).unwrap_or(0);
    let mut menu = vec![
        (ui_kit::Item::action("cam:edit", tr!("ui.cam.edit"), "edit"), RowAction::EditOperation(id.into())),
        (
            ui_kit::Item::action("cam:generate", tr!("ui.cam.generate"), "cam_generate"),
            // An operation brings the rest roughing after it, which starts from what it leaves.
            RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "operation": id, "dependents": true })),
        ),
        // Watch it cut: the setup's playback, from the start of this operation (George, 2026-12-09).
        (
            ui_kit::Item::action("cam:simulate", tr!("manufacture.output.simulate"), "cam_simulate"),
            RowAction::Simulate { setup: setup.into(), operation: Some(id.into()) },
        ),
    ];
    // A stop, note or break check right after this operation (plan "Manual NC finish").
    menu.push((
        ui_kit::Item::action("cam:new_manual", tr!("ui.cam.manual.after_this"), "cam_manual_nc"),
        RowAction::NewManual { setup: setup.into(), after: Some(id.into()) },
    ));
    menu.push((
        ui_kit::Item::action("cam:duplicate", tr!("ui.cam.duplicate"), "copy"),
        RowAction::Run("cam.operation.duplicate", json!({ "operation": id })),
    ));
    let label = if suppressed { tr!("ui.cam.unsuppress") } else { tr!("ui.cam.suppress") };
    menu.push((
        ui_kit::Item::action("cam:suppress", label, "suppress"),
        RowAction::Run("cam.operation.update", json!({ "operation": id, "suppressed": !suppressed })),
    ));
    if at > 0 {
        menu.push((
            ui_kit::Item::action("cam:move_up", tr!("ui.cam.move_up"), "reorder"),
            RowAction::Run("cam.operation.move", json!({ "operation": id, "before": ops[at - 1] })),
        ));
    }
    if at + 1 < ops.len() {
        let params = match ops.get(at + 2) {
            Some(after) => json!({ "operation": id, "before": after }),
            None => json!({ "operation": id }),
        };
        menu.push((ui_kit::Item::action("cam:move_down", tr!("ui.cam.move_down"), "reorder"), RowAction::Run("cam.operation.move", params)));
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
pub(crate) fn several_menu(picked: &[String], setup: &str, first: &str, suppressed: bool, shown: bool) -> Vec<(ui_kit::Item, SeveralAction)> {
    let Some((one, also)) = picked.split_first() else { return Vec::new() };
    let counted = |words: &str| format!("{words} ({})", picked.len());
    let run = |id, params| SeveralAction::Row(RowAction::Run(id, params));
    let (eye, eye_icon) = if shown { (tr!("ui.cam.hide_toolpaths"), "suppress") } else { (tr!("ui.cam.show_toolpaths"), "eye") };
    let suppress = if suppressed { tr!("ui.cam.unsuppress") } else { tr!("ui.cam.suppress") };
    vec![
        (
            ui_kit::Item::action("cam:generate", &counted(tr!("ui.cam.generate")), "cam_generate"),
            run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "operation": one, "also": also, "dependents": true })),
        ),
        (ui_kit::Item::action("cam:change", &counted(tr!("ui.cam_several_menu")), "edit"), SeveralAction::Change),
        // One playback runs through the setup, so it starts at the first of them.
        (
            ui_kit::Item::action("cam:simulate", tr!("manufacture.output.simulate"), "cam_simulate"),
            SeveralAction::Row(RowAction::Simulate { setup: setup.into(), operation: Some(first.into()) }),
        ),
        (ui_kit::Item::action("cam:eyes", &counted(eye), eye_icon), SeveralAction::Eyes(!shown)),
        (
            ui_kit::Item::action("cam:suppress", &counted(suppress), "suppress"),
            run("cam.operation.update", json!({ "operation": one, "also": also, "suppressed": !suppressed })),
        ),
        (
            ui_kit::Item::action("cam:delete", &counted(tr!("ui.cam.delete")), "delete"),
            run("cam.operation.delete", json!({ "operation": one, "also": also })),
        ),
    ]
}

/// What the menu of several picked operations asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SeveralAction {
    Row(RowAction),
    /// Show or hide all their toolpaths.
    Eyes(bool),
    /// Open the form that changes them together.
    Change,
}

/// The row's menu, when it is open: what was picked in it. `menu` is only asked for then.
fn row_menu<A>(response: &egui::Response, menu: impl FnOnce() -> Vec<(ui_kit::Item, A)>) -> Option<A> {
    if !ui_kit::Menu::context_active(response) {
        return None;
    }
    let menu = menu();
    // What is in a submenu has its action in the list too, and no row of its own.
    let under: Vec<String> = menu.iter().flat_map(|(item, _)| item.children.iter().map(|c| c.id.clone())).collect();
    let items: Vec<ui_kit::Item> = menu.iter().map(|(item, _)| item.clone()).filter(|item| !under.contains(&item.id)).collect();
    let picked = ui_kit::Menu::context_items(response, &items)?;
    menu.into_iter().find(|(item, _)| item.id == picked.id).map(|(_, action)| action)
}

/// The form of the saved setup `id`.
pub(crate) fn edit_setup(app: &mut SolveApp, program: &Value, id: &str) -> Option<Form> {
    let setup = program["setups"].as_array()?.iter().find(|s| s["id"] == id)?;
    let shop = setup_defaults(app);
    Some(Form::Setup(Box::new(edit_setup_form(app, program, setup).seeded(&app.session.doc, shop))))
}

/// The form of the saved toolpath `id`; a Manual NC entry has its own short one.
pub(crate) fn edit_toolpath(app: &mut SolveApp, program: &Value, id: &str) -> Option<Form> {
    let shop = shop_defaults(app);
    if let Some(form) = crate::manufacture_manual_form::ManualForm::edit(&app.session.doc, program, id) {
        return Some(Form::Manual(Box::new(form)));
    }
    let form = crate::manufacture_operation_form::OperationForm::edit(&app.session.doc, program, id)?;
    Some(Form::Operation(Box::new(form.with_shop(shop))))
}

/// Do what a row asked for: open a form, or leave a command in `run`.
pub(crate) fn row_action(app: &mut SolveApp, program: &Value, w: &mut ManufactureWindow, action: RowAction, run: &mut Option<(&'static str, Value)>) {
    match action {
        RowAction::EditSetup(id) => {
            if let Some(form) = edit_setup(app, program, &id) {
                w.open_form(form);
            }
        }
        RowAction::NewSetup => {
            if crate::manufacture_open_forms::new_setup_again(&app.session.doc, w) {
                return;
            }
            let form = started_setup_form(app, program);
            w.open_form(Form::Setup(Box::new(form)));
        }
        RowAction::NewOperation(setup) => {
            // What is picked stays: the open form puts it aside, and it is back if nothing is saved.
            let shop = shop_defaults(app);
            let face = crate::manufacture_operation_form::StrategyChoice::Face;
            let mut form = crate::manufacture_operation_form::OperationForm::new(&app.session.doc, program, &setup, face);
            form = form.seeded(&app.session.doc, program, shop);
            form.choosing = crate::manufacture_operation_layout::Choosing::First;
            w.open_form(Form::Operation(Box::new(form)));
        }
        RowAction::DeleteVersion(ask) => w.open_form(Form::DeleteVersion(Box::new(ask))),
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
            match edit_toolpath(app, program, &id) {
                Some(form) => w.open_form(form),
                None => w.form = None,
            }
        }
        RowAction::Run(id, params) => *run = Some((id, params)),
        RowAction::Copy(ops) => w.error = crate::manufacture_copy::copy(app, &ops).err(),
        RowAction::Paste { setup, after } => crate::manufacture_copy::paste(app, w, &setup, after.as_deref()),
        RowAction::PostProgram { program, post_as } => {
            match crate::manufacture_nc_program::first_asked(app, "", Some(&program), Some(&program), post_as) {
                Some((form, why)) => {
                    w.open_form(Form::Program(Box::new(form)));
                    w.error = why;
                }
                None => crate::manufacture_actions::post_program(app, &program, post_as),
            }
        }
        RowAction::PostPart { setup, part } => {
            if let Some((form, why)) = crate::manufacture_post_rest::post(app, &setup, &part) {
                w.open_form(Form::Program(Box::new(form)));
                w.error = why;
            }
        }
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

/// How strongly a line is drawn that tells of the check before the last change.
pub(crate) const FADED: f32 = 0.45;

/// Sizes in the design's unit, as the shop writes them: `4.5 in x 2.25 in x 1 in`.
fn sizes_shown(app: &SolveApp, mm: impl Iterator<Item = f64>) -> String {
    mm.map(|v| crate::length_input::shown(&app.session.doc, v)).collect::<Vec<_>>().join(" x ")
}

/// The lines of [`setup_warnings`], and what they were worked out for: the design (its session and
/// revision) and the fixtures' models read beside the window by then.
#[derive(Clone)]
struct SetupWarnings {
    of: (u64, u64, u64),
    lines: std::sync::Arc<Vec<Vec<crate::manufacture_warnings::Line>>>,
    /// The line of each setup's zero, by its id: it stands while the zero can't be told yet.
    zeros: std::collections::BTreeMap<String, Option<crate::manufacture_warnings::Line>>,
}

/// What there is to say of each setup's zero, stock and saved heights, in the program's order: a
/// mark on the setup's row that opens the list (Verify Vera, 2026-12-23: a zero that is off its
/// picks belongs on the setup in the tree, not only in its form; George, 2026-12-23: warnings in a
/// list opened with a click). Worked out once per change to the design; while it is being dragged
/// or sketched the last lines stay. No file is read here: while the model of a fixture the zero is
/// on is read beside the window, the last line of that zero stands.
pub(crate) fn setup_warnings(app: &SolveApp, ctx: &egui::Context) -> std::sync::Arc<Vec<Vec<crate::manufacture_warnings::Line>>> {
    use crate::manufacture_warnings::Line;
    use solidcraft_engine::cmd::manufacture_stock_follow::standing;
    use solidcraft_engine::cmd::manufacture_zero::ZeroCheck;
    use solidcraft_engine::doc::manufacture::model::SetupFinding;
    let id = egui::Id::unique("sc_cam_setup_warnings");
    let now = (app.session.uid, app.session.work_revision(), solidcraft_engine::cmd::manufacture_fixture_solids::models_beside_changed());
    let last = ctx.data(|d| d.get_temp::<SetupWarnings>(id)).filter(|last| last.of.0 == now.0);
    if let Some(last) = &last
        && last.of == now
    {
        return last.lines.clone();
    }
    let shown = |mm: f64| crate::length_input::shown(&app.session.doc, mm);
    let mut all = Vec::new();
    let mut zeros = std::collections::BTreeMap::new();
    for setup in &app.session.doc.manufacture.setups {
        let Some((stock, zero)) = standing(&app.session, setup) else {
            return last.map(|last| last.lines).unwrap_or_default();
        };
        let zero = match zero {
            Some(ZeroCheck::Holds) => None,
            Some(ZeroCheck::Moved { by }) => {
                Some(Line::words(&tr!("ui.cam.setup_zero_off", by = &shown(by), button = tr!("ui.cam.zero_again")), true))
            }
            Some(ZeroCheck::Unresolved(why)) => Some(Line::words(&tr!("ui.cam.zero_unread", why = &why), true)),
            None => last.as_ref().and_then(|last| last.zeros.get(&setup.id)).cloned().flatten(),
        };
        zeros.insert(setup.id.clone(), zero.clone());
        let mut lines: Vec<Line> = zero.into_iter().collect();
        match stock {
            Some(SetupFinding::PartPastStock { by }) => lines.push(Line::words(&tr!("ui.cam.setup_part_past_stock", by = &shown(by)), true)),
            Some(SetupFinding::StockBehind { has, wants, why }) => {
                let (has, wants) = (sizes_shown(app, has.into_iter()), sizes_shown(app, wants.into_iter()));
                let words = if why.is_empty() {
                    tr!("ui.cam.setup_stock_behind", has = &has, wants = &wants).to_string()
                } else {
                    tr!("ui.cam.setup_stock_behind_why", has = &has, wants = &wants, why = &why).to_string()
                };
                lines.push(Line::words(&words, true));
            }
            _ => {}
        }
        for f in &setup.findings {
            match f {
                SetupFinding::OperationsNotFollowed { operations, .. } => {
                    lines.push(Line::words(&tr!("ui.cam.setup_not_followed", count = &operations.len().to_string()), true));
                }
                SetupFinding::StockCaughtUp { from, to } => {
                    let (from, to) = (sizes_shown(app, from.iter().copied()), sizes_shown(app, to.iter().copied()));
                    lines.push(Line::words(&tr!("ui.cam.setup_stock_caught_up", from = &from, to = &to), false));
                }
                SetupFinding::PieceNotCopied { fixture, jaws, from, .. }
                    if solidcraft_engine::cmd::manufacture_fixture_piece::still_not_copied(&app.session, &setup.workholding, f) =>
                {
                    let fixture = solidcraft_cam_sheet::fixture_name(fixture, &setup.workholding);
                    let words = if *jaws {
                        tr!("ui.cam.jaws_not_copied", fixture = &fixture, from = from)
                    } else {
                        tr!("ui.cam.piece_not_copied", fixture = &fixture, from = from)
                    };
                    lines.push(Line::words(&words, true));
                }
                _ => {}
            }
        }
        all.push(lines);
    }
    let all = std::sync::Arc::new(all);
    ctx.data_mut(|d| d.insert_temp(id, SetupWarnings { of: now, lines: all.clone(), zeros }));
    all
}

/// The problems on a setup's toolpaths, as their rows count them.
#[derive(Clone, Copy)]
struct OnToolpaths {
    count: usize,
    /// Whether any is of the toolpaths as they are now; else all are of before the last change.
    now: bool,
    /// How many of the toolpaths go further than the setup's machine travels.
    too_long: usize,
}

/// The mark at the end of a setup's row that says something is off with its stock or zero, where
/// an operation's row has its check mark: no line of its own, so the rows below keep their place.
/// Its words on hover; a click opens the list.
fn setup_mark(app: &SolveApp, ui: &egui::Ui, row: &egui::Response, lines: &[crate::manufacture_warnings::Line], on_toolpaths: OnToolpaths, id: &str) {
    if lines.is_empty() && on_toolpaths.count + on_toolpaths.too_long == 0 {
        return;
    }
    let t = solidcraft_theme::Tokens::get();
    // A red line counts in red, as on a toolpath's row, and faded while all there is, is of before.
    let own = lines.iter().filter(|l| l.red).count();
    let now = !lines.is_empty() || on_toolpaths.now || on_toolpaths.too_long > 0;
    let at = if own + on_toolpaths.count > 0 {
        rows::pill(ui, row.rect.right_center(), own + on_toolpaths.count, if now { t.error } else { t.error.gamma_multiply(FADED) })
    } else if on_toolpaths.too_long > 0 {
        rows::pill(ui, row.rect.right_center(), on_toolpaths.too_long, t.warning)
    } else {
        let size = ui_kit::row_height() * 0.7;
        let at = egui::Rect::from_center_size(egui::pos2(row.rect.right() - size * 0.6, row.rect.center().y), egui::vec2(size, size));
        ui.painter().circle_filled(at.center(), size * 0.2, t.accent);
        at
    };
    let mut words: Vec<String> = lines.iter().map(|l| l.text.clone()).collect();
    if on_toolpaths.count > 0 {
        words.push(tr!("manufacture.output.operation_problems", count = &on_toolpaths.count.to_string()).to_string());
    }
    if on_toolpaths.too_long > 0 {
        words.push(tr!("ui.cam.setup_too_long", count = &on_toolpaths.too_long.to_string()).to_string());
    }
    crate::scenario::publish_target(&format!("cam:setup-mark:{id}"), at);
    // The list holds only what is found now: a faded count has nothing to open yet.
    let sense = if now { egui::Sense::click() } else { egui::Sense::hover() };
    let mark = ui.interact(at, ui.scope_id().with(("cam_setup_mark", id)), sense).on_hover_text(words.join("\n"));
    if mark.clicked() {
        crate::manufacture_warnings::open(app, ui.ctx(), crate::manufacture_warnings::Of::Setup(id.to_string()));
    }
}

/// The open form of a new toolpath, when that is the form worked in.
fn new_toolpath(w: &ManufactureWindow) -> Option<&crate::manufacture_operation_form::OperationForm> {
    match &w.form {
        Some(Form::Operation(f)) if f.editing.is_none() => Some(f),
        _ => None,
    }
}

/// The open form of a new setup.
fn new_setup(w: &ManufactureWindow) -> Option<&SetupForm> {
    match &w.form {
        Some(Form::Setup(f)) if f.editing.is_none() => Some(f),
        _ => None,
    }
}

/// Puts what is picked in the list aside while a new toolpath's or setup's form is open, and back
/// once it closes with nothing saved or picked.
fn put_aside(w: &mut ManufactureWindow) {
    let new = match new_toolpath(w) {
        Some(f) => Some(Pick::Setup(f.setup.clone())),
        None if new_setup(w).is_some() => None,
        None => {
            if new_picked(w)
                && w.also.is_empty()
                && let Some(aside) = w.aside.take()
            {
                (w.pick, w.also) = (aside.pick, aside.also);
            }
            w.aside = None;
            return;
        }
    };
    let form = w.open_forms.opened();
    if w.aside.as_ref().is_some_and(|a| a.form == form) {
        return;
    }
    // Another new one over the first: what was picked before them both comes back.
    let over = new_picked(w);
    let (pick, also) = match w.aside.take() {
        Some(aside) if over => (aside.pick, aside.also),
        _ => (w.pick.take(), std::mem::take(&mut w.also)),
    };
    w.pick = new.clone();
    w.also.clear();
    w.aside = Some(Aside { form, pick, also, new, looked: false });
}

/// Whether the new toolpath or setup whose form is open is what is picked in the list.
fn new_picked(w: &ManufactureWindow) -> bool {
    w.aside.as_ref().is_some_and(|a| !a.looked && a.new == w.pick)
}

/// What Simulate, Post and a new toolpath go by: what is picked, and beside a new setup, which has
/// nothing in it yet, what was picked before it.
pub(crate) fn worked_on(w: &ManufactureWindow) -> Option<&Pick> {
    w.pick.as_ref().or_else(|| w.aside.as_ref().filter(|_| new_picked(w)).and_then(|a| a.pick.as_ref()))
}

/// A setup's own row was clicked: its toolpaths show, with a new toolpath's form open too.
fn look_at_setup(w: &mut ManufactureWindow, id: &str) {
    w.pick = Some(Pick::Setup(id.to_string()));
    w.nc = None;
    w.also.clear();
    if let Some(aside) = &mut w.aside {
        aside.looked = true;
    }
}

/// The row of the toolpath being made, where it will be once saved: last in its setup.
fn new_row(app: &SolveApp, ui: &mut egui::Ui, setup: &str, w: &mut ManufactureWindow) {
    let Some(f) = new_toolpath(w).filter(|f| f.setup == setup) else { return };
    let first = f.choosing == crate::manufacture_operation_layout::Choosing::First;
    let tool = app.session.doc.manufacture.tool(&f.tool).filter(|_| !first).map(|t| format!("T{}", t.number)).unwrap_or_default();
    let name = match f.name.trim() {
        _ if first => tr!("cmd.cam.operation.create").to_string(),
        "" => f.strategy.label().to_string(),
        name => name.to_string(),
    };
    let row = crate::manufacture_tree_row::Row {
        key: "cam_new_toolpath",
        icon: if first { "cam_tool_flat_end_mill" } else { crate::manufacture_operation_layout::picture(f.strategy) },
        name: &name,
        tool: &tool,
        tool_wrong: false,
        kind: if first { "" } else { f.strategy.label() },
        time: "",
        note: false,
        picked: new_picked(w),
        cutting: false,
        dim: false,
        marks: 0.0,
        two_lines: app.preferences.cam_two_lines,
        eye: false,
    };
    let (row, _) = crate::manufacture_tree_row::toolpath(ui, &row, &mut true);
    let row = row.on_hover_text(tr!("ui.cam.new_toolpath_row"));
    crate::scenario::publish_target("cam:new-toolpath-row", row.rect);
    if row.clicked()
        && let Some(aside) = &mut w.aside
    {
        aside.looked = false;
        w.pick = Some(Pick::Setup(setup.to_string()));
        w.also.clear();
    }
}

/// The row of the setup being made, where it will be once saved: under the last one.
fn new_setup_row(app: &mut SolveApp, ui: &mut egui::Ui, w: &mut ManufactureWindow) {
    let Some(f) = new_setup(w) else { return };
    let title = setup_name(app, f);
    let detail = parse_offset(&f.offset).map(|o| offset_text(&o)).unwrap_or_default();
    let band = rows::Band { key: "new-setup", title: &title, detail: &detail, picked: new_picked(w), ..Default::default() };
    let row = rows::band_with(ui, &band, Some("cam_setup")).row.backing_on_hover_text(tr!("ui.cam.new_toolpath_row"));
    crate::scenario::publish_target("cam:new-setup-row", row.rect);
    if row.clicked()
        && let Some(aside) = &mut w.aside
    {
        aside.looked = false;
        w.pick = None;
        w.also.clear();
    }
}

fn program_view(app: &mut SolveApp, ui: &mut egui::Ui, program: &Value, w: &mut ManufactureWindow, run: &mut Option<(&'static str, Value)>) {
    put_aside(w);
    let setups = program["setups"].as_array().cloned().unwrap_or_default();
    if setups.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.empty"), ui_kit::Text::Note("cam_empty"));
    }
    let warned = setup_warnings(app, ui.ctx());
    let mut out = Rows::default();
    let cutting = crate::manufacture_playback_view::cutting(ui.ctx());
    // One version of each op: the one whose tab is on.
    let listed = crate::manufacture_versions::listed(&app.session.doc.manufacture, w);
    let order: Vec<&str> = listed
        .iter()
        .filter_map(|i| setups.get(*i))
        .flat_map(|s| s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()))
        .collect();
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
    let made = crate::manufacture_toolpath_view::Made::of(app);
    let wrong_math = crate::manufacture_formula_boxes::wrong(app, ui.ctx());
    let nc_rows = solidcraft_engine::cmd::manufacture_nc_program::program_rows(&app.session);
    let mut prev: Option<usize> = None;
    let tree = Tree {
        program,
        setups: &setups,
        made: &made,
        wrong_math: &wrong_math,
        warned: &warned,
        nc_rows: &nc_rows,
        order: &order,
        cutting: cutting.as_deref(),
    };
    for &si in &listed {
        let Some(s) = setups.get(si) else { continue };
        let id = text(&s["id"]);
        // Above a setup's row is the end of the setup before it; below it, this setup's start.
        let above = match prev.replace(si) {
            Some(prev) => (prev, tree.op_count(prev)),
            None => (si, 0),
        };
        let m = &app.session.doc.manufacture;
        let versions = m.setup(id).is_some_and(|x| crate::manufacture_versions::has_others(m, x));
        let columns = crate::manufacture_versions::columns(m, id, ui.available_width()).filter(|_| !w.folded.iter().any(|f| f == id));
        if let Some(columns) = columns {
            side_by_side(app, ui, &tree, si, &columns, above, w, &mut out);
            continue;
        }
        let row = setup_row(app, ui, &tree, si, if versions { Look::Tabs } else { Look::Whole }, w, &mut out);
        if versions {
            crate::manufacture_versions::tabs(app, ui, id, w, |x| tree.short_time(x));
        }
        if w.folded.iter().any(|f| f == id) {
            // A folded setup takes a drop at its end.
            out.drops.push((row, above, (si, tree.op_count(si))));
            continue;
        }
        out.drops.push((row, above, (si, 0)));
        stock_lines(app, ui, &tree, id);
        for oi in 0..tree.op_count(si) {
            toolpath_row(app, ui, &tree, (si, oi), w, &mut out);
        }
        setup_end(app, ui, &tree, si, w, &mut out);
    }
    new_setup_row(app, ui, w);
    if crate::manufacture_tree_row::add(ui, "cam:create-setup", Adds::Setup, tr!("ui.cam.create_setup")).clicked() {
        out.asked = Some(RowAction::NewSetup);
    }
    let Rows { asked, mut sweep_from, ops: rows, drops } = out;
    // The space under the last row, where a drag up over the rows can start.
    if !rows.is_empty() {
        let (under, space) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ui_kit::row_height()), egui::Sense::drag());
        solidcraft_ui_registry::publish_handle("cam:under", under.center());
        sweep_from |= space.drag_started_by(egui::PointerButton::Primary);
    }
    if let Some(copied) = drag_operations(ui, &setups, &drops, w, run) {
        crate::manufacture_copy::drop_copies(app, w, &copied);
    }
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
    // operation; with nothing picked, for the program's last setup. A setup with no operation yet
    // shows the stock it starts from, so every setup has its stock as soon as it is saved. One
    // whose stock is a body of the design is shown as that body, by the view itself.
    let last_live = |s: &Value| {
        s["operations"].as_array().into_iter().flatten().rev().find(|o| o["suppressed"] != true).and_then(|o| o["id"].as_str()).map(str::to_string)
    };
    let starts_from = |s: &Value| s["id"].as_str().filter(|_| s["stock"]["kind"] != "body").map(str::to_string);
    let stock_of = |s: &Value| last_live(s).or_else(|| starts_from(s));
    let stock_after = match worked_on(w) {
        Some(Pick::Operation(id)) => Some(id.clone()),
        Some(Pick::Setup(id)) => setups.iter().find(|s| s["id"].as_str() == Some(id.as_str())).and_then(stock_of),
        None => setups.last().and_then(stock_of),
    };
    crate::manufacture_toolpath_view::set_picked(ui.ctx(), picked_operation.clone());
    // Not while a drag is still picking: each row it crosses would start the stock over.
    if w.sweep.is_none() {
        crate::manufacture_stock_view::tick(app, ui.ctx(), stock_after, crate::manufacture_making::busy(app));
    }
    // Toolpaths show for what is selected: the picked operations, or a picked setup's operations.
    let selected: Vec<String> = match &w.pick {
        _ if new_picked(w) => Vec::new(),
        Some(Pick::Setup(id)) => setups
            .iter()
            .filter(|s| s["id"] == id.as_str())
            .flat_map(|s| s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str().map(str::to_string)))
            .collect(),
        _ => picked_operations(w),
    };
    crate::manufacture_toolpath_view::set_selected(ui.ctx(), &selected);
    match asked {
        Some(RowAction::Simulate { setup, operation }) => {
            crate::manufacture_actions::simulate_from(app, ui.ctx(), &setup, operation.as_deref());
        }
        Some(a) => row_action(app, program, w, a, run),
        None => {}
    }
    if crate::manufacture_toolpath_view::has_colour_key(app, ui.ctx())
        && rows::fold(ui, "cam_colours", Some("cam_generate"), tr!("ui.cam.line_colors"), "", false)
    {
        crate::manufacture_toolpath_view::colour_key(app, ui);
    }
    crate::manufacture_print_rows::panel_section(app, ui);
}

/// What every row of the tree is drawn from.
struct Tree<'a> {
    program: &'a Value,
    setups: &'a [Value],
    made: &'a crate::manufacture_toolpath_view::Made,
    wrong_math: &'a std::collections::HashMap<String, Vec<String>>,
    warned: &'a [Vec<crate::manufacture_warnings::Line>],
    nc_rows: &'a [solidcraft_engine::cmd::manufacture_nc_program::ProgramRow],
    /// Every operation of the versions whose tab is on, in the program's order.
    order: &'a [&'a str],
    /// The operation the simulation cuts now.
    cutting: Option<&'a str>,
}

impl Tree<'_> {
    fn wrong_in(&self, op: &str) -> usize {
        self.wrong_math.get(op).map_or(0, Vec::len)
    }

    fn op_count(&self, setup: usize) -> usize {
        self.setups.get(setup).and_then(|s| s["operations"].as_array()).map_or(0, Vec::len)
    }

    /// The cut time of a setup's toolpaths, as its tab says it.
    fn short_time(&self, x: &solidcraft_engine::doc::manufacture::model::Setup) -> Option<String> {
        let live: Vec<&str> = x.operations.iter().filter(|o| !o.suppressed).map(|o| o.id.as_str()).collect();
        self.made.cut_time(&live).map(|time| time.short)
    }
}

/// What this frame's rows ask for, and where they are.
#[derive(Default)]
struct Rows {
    asked: Option<RowAction>,
    /// A drag that picks started on one of them.
    sweep_from: bool,
    /// The operations' rows such a drag can cross.
    ops: Vec<(String, egui::Rect)>,
    /// Every row's place for a drop.
    drops: Vec<DropRow>,
}

/// How a setup's row looks.
#[derive(Clone, Debug, PartialEq)]
enum Look {
    /// The one version of its op.
    Whole,
    /// Over the tabs of its op's machines.
    Tabs,
    /// The heading of its machine's column.
    Column { machine: String, goes_on: bool },
}

/// The row of setup `si`; where it is.
fn setup_row(app: &mut SolveApp, ui: &mut egui::Ui, tree: &Tree<'_>, si: usize, look: Look, w: &mut ManufactureWindow, out: &mut Rows) -> egui::Rect {
    let Some(s) = tree.setups.get(si) else { return egui::Rect::NOTHING };
    let id = text(&s["id"]).to_string();
    let folds = !matches!(look, Look::Column { .. });
    let picked = w.pick == Some(Pick::Setup(id.clone())) && !new_picked(w);
    let ops: Vec<&str> = s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()).collect();
    let was = crate::manufacture_toolpath_view::setup_shown(ui.ctx(), &ops);
    let mut eye = was;
    let live: Vec<&str> =
        s["operations"].as_array().into_iter().flatten().filter(|o| o["suppressed"] != true).filter_map(|o| o["id"].as_str()).collect();
    let cut_time = tree.made.cut_time(&live);
    let lines = tree.warned.get(si).map_or(&[][..], Vec::as_slice);
    // What is wrong on its toolpaths counts too, or a folded setup would hide it.
    let problems: Vec<_> = live.iter().filter_map(|o| Marks::of(app, tree.made, o, false).and_math(tree.wrong_in(o)).problems()).collect();
    let too_long = live.iter().filter(|o| tree.made.too_long(o)).count();
    let on_toolpaths = OnToolpaths { count: problems.iter().map(|(n, _)| n).sum(), now: problems.iter().any(|(_, now)| *now), too_long };
    let mark = match on_toolpaths.count + lines.iter().filter(|l| l.red).count() {
        0 if too_long > 0 => Marks::width(ui, too_long),
        0 if lines.is_empty() => 0.0,
        0 => ui_kit::row_height() * 0.9,
        red => Marks::width(ui, red),
    };
    let (name, detail) = setup_words(tree.program, s);
    // With a tab or a column for each machine the band has no need to name one.
    let detail = if look == Look::Whole { detail } else { offset_text(&s["wcs"]["offset"]) };
    let open = !w.folded.contains(&id);
    let icon = Some("cam_setup");
    // In a column the machine is the title, with the stock's picture where the next op goes on from it.
    let (title, icon) = match &look {
        Look::Column { machine, goes_on } => (machine.as_str(), goes_on.then_some("cam_stock")),
        _ => (name.as_str(), icon),
    };
    let named = match &look {
        Look::Column { machine, .. } => tr!("ui.cam.versions_named", name = &name, machine = machine).to_string(),
        _ => name.clone(),
    };
    let time_room = cut_time_room(ui, cut_time.as_ref());
    let out_of_date = crate::manufacture_out_of_date::of_setup(app, tree.nc_rows, &id);
    let out_room = if out_of_date.is_empty() { 0.0 } else { crate::manufacture_out_of_date::room() };
    let end = mark + time_room + out_room + ui_kit::row_height();
    // A machine's name there is no room for is left out, not cut: it is on hover.
    let fits = rows::band_width(ui, title, &detail, icon) + end <= ui.available_width();
    let beside = if fits { detail.clone() } else { offset_text(&s["wcs"]["offset"]) };
    let band = rows::Band {
        key: &id,
        title,
        detail: &beside,
        open: folds.then_some(open),
        fold_help: tr!("ui.cam.fold_setup"),
        picked: picked && w.nc.is_none(),
        end,
        warns: false,
        tight: !folds,
    };
    let drawn = rows::band_with(ui, &band, icon);
    let row = drawn.row;
    draw_cut_time(ui, row.rect, mark, &id, cut_time.as_ref());
    solidcraft_ui_registry::publish_handle(&format!("cam:{id}"), row.rect.center());
    solidcraft_ui_registry::publish_handle(&format!("cam:{id}:beside"), egui::pos2(row.rect.left() + 1.0, row.rect.center().y));
    // The eye shows on the setup the pointer is on, and stays while its toolpaths are hidden.
    let side = ui_kit::row_height();
    let eye_at = egui::Rect::from_center_size(
        egui::pos2(row.rect.right() - mark - time_room - out_room - side / 2.0, row.rect.center().y),
        egui::vec2(side, side),
    );
    if !out_of_date.is_empty() {
        let at = egui::pos2(row.rect.right() - mark - time_room - out_room / 2.0, row.rect.center().y);
        crate::manufacture_out_of_date::mark(ui.painter(), at, side * 0.48, solidcraft_theme::Tokens::get().warning);
        solidcraft_ui_registry::publish_handle(&format!("cam:{id}:out-of-date"), at);
    }
    solidcraft_ui_registry::publish_handle(&format!("cam:{id}:eye"), eye_at.center());
    if !eye || ui.rect_contains_pointer(row.rect) {
        crate::manufacture_tree_row::eye(ui, eye_at, &id, &mut eye);
    }
    // Hovering a row says what its cut time counts and how long its toolpaths took to generate
    // (a setup: all of its).
    let count = tr!("ui.cam.setup_line", name = &named, offset = &detail, count = &ops.len().to_string()).to_string();
    let mut said = tree.made.generated_in(&ops).map_or(count.clone(), |time| format!("{count}\n{time}"));
    for p in &out_of_date {
        let name = p.name.as_deref().unwrap_or(&name);
        said.push_str(&format!("\n{name}: {}", tr!("ui.cam.nc.changed")));
        crate::manufacture_out_of_date::words(p).iter().for_each(|w| said.push_str(&format!("\n{w}")));
    }
    let row = hover_times(row, cut_time.as_ref(), Some(said));
    if eye != was {
        crate::manufacture_toolpath_view::set_ops_shown(ui.ctx(), &ops, eye);
    }
    setup_mark(app, ui, &row, lines, on_toolpaths, &id);
    // The arrow folds its toolpaths away and back.
    if drawn.folded {
        if open {
            w.folded.push(id.clone());
        } else {
            w.folded.retain(|f| *f != id);
        }
    }
    if row.clicked() || row.secondary_clicked() {
        look_at_setup(w, &id);
    }
    // A setup is not dragged anywhere, so a drag from its row picks operations.
    if row.drag_started_by(egui::PointerButton::Primary) {
        out.sweep_from = true;
    }
    if row.double_clicked() {
        out.asked = Some(RowAction::EditSetup(id.clone()));
    }
    if let Some(a) = row_menu(&row, || {
        let machines = machine_choices(app);
        let mut menu = setup_menu(&id, &app.session.doc.manufacture, machines);
        // After Edit, New Toolpath and Manual NC.
        menu.insert(3, crate::manufacture_copy::paste_item(app, &id, None));
        menu
    }) {
        out.asked = Some(a);
    }
    let under = under_a_name();
    // A zero that followed an earlier setup's says so under the setup, until it is saved.
    for f in s["findings"].as_array().into_iter().flatten().filter(|f| f["kind"] == "zero_followed") {
        let by = crate::length_input::shown(&app.session.doc, f["by"].as_f64().unwrap_or_default());
        let words = tr!("ui.cam.zero_followed", from = f["from"].as_str().unwrap_or_default(), by = &by);
        ui.horizontal(|ui| {
            ui.add_space(under);
            ui_kit::text(ui, &words, ui_kit::Text::Note(&format!("cam_zero_followed_{id}")));
        });
    }
    row.rect
}

/// The lines under a setup's row that say which version of the op before it its stock is from.
fn stock_lines(app: &SolveApp, ui: &mut egui::Ui, tree: &Tree<'_>, id: &str) {
    let under = under_a_name();
    // Which of two machines' versions its stock is from.
    let m = &app.session.doc.manufacture;
    let whole = |x: &solidcraft_engine::doc::manufacture::model::Setup| {
        x.operations.iter().any(|o| !o.suppressed) && x.operations.iter().filter(|o| !o.suppressed).all(|o| tree.made.has(&o.id))
    };
    if let Some((from, differs)) = m.setup(id).and_then(|x| crate::manufacture_versions::stock_words(m, x, whole)) {
        ui.horizontal(|ui| {
            ui.add_space(under);
            ui_kit::text(ui, &from, ui_kit::Text::Note(&format!("cam_stock_from_{id}")));
        });
        if let Some(words) = differs {
            ui.horizontal(|ui| {
                ui.add_space(under);
                ui_kit::text(ui, &words, ui_kit::Text::Note(&format!("cam_stock_differs_{id}")))
                    .backing_on_hover_text(tr!("ui.cam.versions_other_stock.about"));
            });
        }
    }
}

/// The row of operation `oi` of setup `si`, and what is said under it.
fn toolpath_row(app: &mut SolveApp, ui: &mut egui::Ui, tree: &Tree<'_>, (si, oi): (usize, usize), w: &mut ManufactureWindow, out: &mut Rows) {
    let Some(s) = tree.setups.get(si) else { return };
    let id = text(&s["id"]).to_string();
    let Some(op) = s["operations"].get(oi) else { return };
    let ops: Vec<&str> = s["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()).collect();
    let under = under_a_name();
    let oid = text(&op["id"]).to_string();
    let (mut label, tool) = operation_words(tree.program, op);
    // Its H or D stands apart from its T number: said here, with no tool list in the panel.
    let wrong = tool_of(tree.program, op).and_then(crate::manufacture_tool_offsets::words);
    let math = tree.wrong_math.get(&oid);
    let picked = w.pick == Some(Pick::Operation(oid.clone())) || w.also.contains(&oid);
    let suppressed = op["suppressed"] == true;
    let was = crate::manufacture_toolpath_view::op_shown(ui.ctx(), &oid);
    let mut eye = was;
    // While Generate makes it, how far along and for how long goes in front of its name: a
    // line of its own under the row moved the Simulate and Post buttons as a generate ran.
    let state = crate::manufacture_making::row(app, &oid);
    if let Some(Some(done)) = state {
        let at = format!("{}%", crate::manufacture_generate::percent(done));
        let seconds = crate::manufacture_making::seconds(app, &oid);
        label = format!("{} {label}", crate::manufacture_generate::with_seconds(ui.ctx(), &at, seconds));
    }
    let note = text(&op["note"]);
    let marks = Marks::of(app, tree.made, &oid, suppressed).and_math(if suppressed { 0 } else { tree.wrong_in(&oid) });
    // Gone while it is made again: the time of moves on their way out is no use.
    let cut_time = if suppressed || state.is_some() { None } else { tree.made.cut_time(&[oid.as_str()]) };
    let mark = marks.room(ui).max(crate::manufacture_tree_row::MARKS);
    let (row, name) = crate::manufacture_tree_row::toolpath(
        ui,
        &crate::manufacture_tree_row::Row {
            key: &oid,
            icon: operation_icon(op),
            name: &label,
            tool: &tool,
            tool_wrong: wrong.is_some(),
            kind: kind_words(op),
            time: cut_time.as_ref().map_or("", |time| time.short.as_str()),
            note: !note.is_empty(),
            picked,
            cutting: tree.cutting == Some(oid.as_str()),
            dim: suppressed,
            marks: mark,
            two_lines: app.preferences.cam_two_lines,
            eye: true,
        },
        &mut eye,
    );
    if let Some(list) = marks.show(ui, row.rect, &oid, &|| solidcraft_engine::cmd::manufacture_fixture_files::newer_in_library(&app.session, &oid)) {
        use crate::manufacture_warnings::Of;
        w.pick = Some(Pick::Operation(oid.clone()));
        let of = if list == RowList::Found { Of::Output(id.clone()) } else { Of::Operation(oid.clone()) };
        crate::manufacture_warnings::open(app, ui.ctx(), of);
    }
    if cut_time.is_some() {
        crate::scenario::publish_target(&format!("cam:cut-time:{oid}"), row.rect);
    }
    let row = hover_times(row, cut_time.as_ref(), tree.made.generated_in(&[oid.as_str()]).filter(|_| state.is_none()));
    let row = if let Some(wrong) = &wrong { row.on_hover_text(wrong) } else { row };
    let row = if let Some(math) = math { row.on_hover_text(math.join("\n")) } else { row };
    let row = if note.is_empty() { row } else { row.on_hover_text(note) };
    let row = match state {
        Some(Some(done)) => row.on_hover_text(tr!("ui.cam.generating_row", percent = &crate::manufacture_generate::percent(done)).to_string()),
        Some(None) => row.on_hover_text(waiting_text(app, tree.program, &oid)),
        None => row,
    };
    // One of several picked: its eye and its menu are for all of them.
    let together = picked_operations(w);
    let several = together.len() > 1 && together.contains(&oid);
    if eye != was {
        let ops: Vec<&str> = if several { together.iter().map(String::as_str).collect() } else { vec![oid.as_str()] };
        crate::manufacture_toolpath_view::set_ops_shown(ui.ctx(), &ops, eye);
    }
    out.drops.push((row.rect, (si, oi), (si, oi + 1)));
    out.ops.push((oid.clone(), row.rect));
    if row.clicked() || (row.secondary_clicked() && !several) {
        // A right-click on a row that is not picked acts on it alone, and shows that by
        // picking it.
        let how = match ui.input(|i| (i.modifiers.command, i.modifiers.shift)) {
            _ if row.secondary_clicked() => PickHow::One,
            (_, true) => PickHow::Range,
            (true, false) => PickHow::Toggle,
            _ => PickHow::One,
        };
        pick_operation(w, &oid, how, tree.order);
    }
    let on_name = |p: Option<egui::Pos2>| p.is_some_and(|p| name.contains(p));
    if w.drag.is_none() && w.sweep.is_none() && row.hovered() && on_name(ui.input(|i| i.pointer.hover_pos())) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    // A drag that starts on the name moves the operation; beside it, or with Ctrl or Shift
    // held, it picks every operation it crosses.
    let started = row.drag_started_by(egui::PointerButton::Primary);
    // On the name of a picked one Ctrl copies them, as it does held at the drop.
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let adds = shift || (ctrl && !picked_operations(w).contains(&oid));
    let picks = started && (adds || !on_name(ui.input(|i| i.pointer.press_origin())));
    if picks {
        out.sweep_from = true;
    } else if started {
        let picked = picked_operations(w);
        let mut moving = if picked.contains(&oid) { picked } else { vec![oid.clone()] };
        moving.sort_by_key(|id| tree.order.iter().position(|o| o == id));
        w.drag = Some(moving);
    }
    if row.double_clicked() {
        out.asked = Some(RowAction::EditOperation(oid.clone()));
    }
    if several {
        let first = ops.iter().find(|o| together.iter().any(|t| t == *o)).copied().unwrap_or(&oid);
        match row_menu(&row, || {
            let mut menu = several_menu(&together, &id, first, suppressed, was);
            let only = RowAction::PostPart { setup: id.clone(), part: crate::manufacture_post_rest::Part::Only(together.clone()) };
            // After Generate and Simulate.
            menu.insert(2, (crate::manufacture_post_rest::only_item(app, ui.ctx(), &id, &together), SeveralAction::Row(only)));
            // Under the last of them in this setup, before Delete.
            let last = ops.iter().rfind(|o| together.iter().any(|t| t == *o)).copied();
            let clip = [crate::manufacture_copy::copy_item(&together), crate::manufacture_copy::paste_item(app, &id, last)];
            menu.splice(menu.len().saturating_sub(1)..menu.len().saturating_sub(1), clip.map(|(item, a)| (item, SeveralAction::Row(a))));
            menu
        }) {
            Some(SeveralAction::Row(a)) => out.asked = Some(a),
            Some(SeveralAction::Eyes(shown)) => {
                let ops: Vec<&str> = together.iter().map(String::as_str).collect();
                crate::manufacture_toolpath_view::set_ops_shown(ui.ctx(), &ops, shown);
            }
            Some(SeveralAction::Change) => {
                w.open_form(Form::Change(Box::new(crate::manufacture_change_several::ChangeForm::new(together.clone()))));
            }
            None => {}
        }
    } else if let Some(a) = row_menu(&row, || {
        let mut menu = operation_menu(&oid, &id, suppressed, &ops);
        // After Edit, Generate and Simulate.
        menu.splice(3..3, compare_item(app, &oid));
        let one = std::slice::from_ref(&oid);
        let only = RowAction::PostPart { setup: id.clone(), part: crate::manufacture_post_rest::Part::Only(one.to_vec()) };
        menu.insert(3, (crate::manufacture_post_rest::only_item(app, ui.ctx(), &id, one), only));
        if let Some(item) = crate::manufacture_post_rest::from_item(app, ui.ctx(), &id, &oid) {
            let from = crate::manufacture_post_rest::Part::From(oid.clone());
            menu.insert(4, (item, RowAction::PostPart { setup: id.clone(), part: from }));
        }
        // Beside Duplicate, which is both at once.
        let at = menu.iter().position(|(item, _)| item.id == "cam:duplicate").unwrap_or(menu.len());
        menu.splice(at..at, [crate::manufacture_copy::copy_item(one), crate::manufacture_copy::paste_item(app, &id, Some(&oid))]);
        menu
    }) {
        out.asked = Some(a);
    }
    // Why there is no toolpath is said under its row, also while it is made again.
    let none = crate::manufacture_toolpath_view::no_toolpath(app, ui.ctx(), tree.made, &oid).filter(|_| !suppressed);
    if crate::manufacture_making::stopped(app, &oid) && !tree.made.has(&oid) && !suppressed {
        ui.horizontal(|ui| {
            ui.add_space(under);
            ui_kit::text(ui, tr!("ui.cam.generate_stopped_row"), ui_kit::Text::Note(&format!("cam_stopped_{oid}")));
        });
    } else if let Some(why) = none {
        ui.horizontal(|ui| {
            ui.add_space(under);
            if crate::manufacture_toolpath_view::no_toolpath_line(app, ui, &oid, &why) {
                w.pick = Some(Pick::Operation(oid.clone()));
            }
        });
    } else if let Some(waits) = waits_for(s, op) {
        let (words, about) = match waits {
            WaitsFor::Compare => (tr!("ui.cam.waits_for_compare"), tr!("ui.cam.waits_for_compare.about")),
            WaitsFor::You => (tr!("ui.cam.waits_for_you"), tr!("ui.cam.waits_for_you.about")),
        };
        ui.horizontal(|ui| {
            ui.add_space(under);
            ui_kit::text(ui, words, ui_kit::Text::Note(&format!("cam_waits_{oid}"))).on_hover_text(about);
        });
    }
}

/// What stands after a setup's toolpaths: the row for the next one, then its programs.
fn setup_end(app: &mut SolveApp, ui: &mut egui::Ui, tree: &Tree<'_>, si: usize, w: &mut ManufactureWindow, out: &mut Rows) {
    let Some(s) = tree.setups.get(si) else { return };
    let id = text(&s["id"]).to_string();
    new_row(app, ui, &id, w);
    let key = format!("cam:create-toolpath:{id}");
    if crate::manufacture_tree_row::add(ui, &key, Adds::Toolpath, tr!("ui.cam.create_toolpath")).clicked() {
        out.asked = Some(RowAction::NewOperation(id.clone()));
    }
    let programs = crate::manufacture_nc_program::show_rows(app, ui, tree.nc_rows, &id, w.nc.as_deref());
    if programs.picked.is_some() {
        (w.pick, w.nc) = (Some(Pick::Setup(id.clone())), programs.picked);
        w.also.clear();
    }
    if programs.action.is_some() {
        out.asked = programs.action;
    }
}

/// The versions of one op beside each other in a wide panel: a column for each machine, the same
/// toolpath on one line, and what differs shaded. `si` is the version whose tab would be on: the column
/// clicked in last. `above` is where a drop over it lands.
fn side_by_side(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    tree: &Tree<'_>,
    si: usize,
    columns: &crate::manufacture_versions::Columns,
    above: (usize, usize),
    w: &mut ManufactureWindow,
    out: &mut Rows,
) {
    let Some(s) = tree.setups.get(si) else { return };
    let id = text(&s["id"]).to_string();
    // The other columns are folded and opened with this one.
    w.folded.retain(|f| !columns.setups.iter().any(|c| c.id == *f));
    let name = text(&s["name"]);
    let key = format!("op:{id}");
    let band = rows::Band { key: &key, title: name, open: Some(true), fold_help: tr!("ui.cam.fold_setup"), ..Default::default() };
    let drawn = rows::band_with(ui, &band, Some("cam_setup"));
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}"), drawn.row.rect.center());
    out.drops.push((drawn.row.rect, above, above));
    if drawn.folded {
        w.folded.push(id.clone());
    }
    if drawn.row.clicked() || drawn.row.secondary_clicked() {
        look_at_setup(w, &id);
    }
    if drawn.row.double_clicked() {
        out.asked = Some(RowAction::EditSetup(id.clone()));
    }
    // The menu of the machine clicked in last: right-clicked, its column lights up.
    if let Some(a) = row_menu(&drawn.row, || {
        let machines = machine_choices(app);
        let mut menu = setup_menu(&id, &app.session.doc.manufacture, machines);
        // After Edit, New Toolpath and Manual NC.
        menu.insert(3, crate::manufacture_copy::paste_item(app, &id, None));
        menu
    }) {
        out.asked = Some(a);
    }
    out.sweep_from |= drawn.row.drag_started_by(egui::PointerButton::Primary);
    drawn.row.backing_on_hover_text(tr!("ui.cam.versions_side_by_side.about"));
    crate::manufacture_versions::side_differ(app, ui, columns, w);

    let place = ui.available_rect_before_wrap();
    let width = place.width() / columns.setups.len().max(1) as f32;
    let top = place.top();
    let t = solidcraft_theme::Tokens::get();
    let last = columns.setups.len().saturating_sub(1);
    // One column's part of a line, from `top` down; how far down it goes.
    let cell = |ui: &mut egui::Ui, at: usize, line: usize, top: f32, draw: &mut dyn FnMut(&mut egui::Ui)| {
        let x = egui::Rangef::new(place.left() + at as f32 * width, place.left() + (at + 1) as f32 * width);
        // A heading's name keeps off the line before its column.
        let from = if line == 0 && at > 0 { x.min + t.space_8 } else { x.min };
        let rect = egui::Rect::from_x_y_ranges(egui::Rangef::new(from, x.max), egui::Rangef::new(top, top.max(place.bottom())));
        let salt = ("cam_side", &columns.setups[at].id, line);
        let mut part = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        // A row fills what it is clipped to: its own column, and the panel's edge beside the outer ones.
        let clip = ui.clip_rect();
        let sides = egui::Rangef::new(if at == 0 { clip.left() } else { x.min }, if at == last { clip.right() } else { x.max });
        part.set_clip_rect(egui::Rect::from_x_y_ranges(sides, clip.y_range()));
        draw(&mut part);
        // Where its next row would start: an eye drawn over a row reaches past it.
        part.next_widget_position().y.max(top)
    };
    let mut y = top;
    let mut bottom = y;
    for (at, column) in columns.setups.iter().enumerate() {
        let look = Look::Column { machine: column.machine.clone(), goes_on: column.goes_on };
        let end = cell(ui, at, 0, y, &mut |ui| {
            let row = setup_row(app, ui, tree, column.at, look.clone(), w, out);
            crate::scenario::publish_target(&format!("cam:version:{}", column.id), row);
            out.drops.push((row.with_min_x(place.left() + at as f32 * width), (column.at, 0), (column.at, 0)));
            stock_lines(app, ui, tree, &column.id);
        });
        bottom = bottom.max(end);
    }
    for (n, line) in columns.lines.iter().enumerate() {
        y = bottom;
        for (at, (column, op)) in columns.setups.iter().zip(line).enumerate() {
            let Some(op) = *op else { continue };
            let shade = ui.painter().add(egui::Shape::Noop);
            let end = cell(ui, at, n + 1, y, &mut |ui| toolpath_row(app, ui, tree, (column.at, op), w, out));
            if column.differ.contains(&op) {
                let x = egui::Rangef::new(place.left() + at as f32 * width, place.left() + (at + 1) as f32 * width);
                let row = egui::Rect::from_x_y_ranges(x, egui::Rangef::new(y, end));
                ui.painter().set(shade, egui::Shape::rect_filled(row, 0.0, t.warning.gamma_multiply(0.12)));
            }
            bottom = bottom.max(end);
        }
        // Where this version has no such toolpath a drop lands between its neighbors.
        for (at, (column, _)) in columns.setups.iter().zip(line).enumerate().filter(|(_, (_, op))| op.is_none()) {
            let next = columns.lines[n..].iter().find_map(|l| l[at]).unwrap_or(tree.op_count(column.at));
            let x = egui::Rangef::new(place.left() + at as f32 * width, place.left() + (at + 1) as f32 * width);
            out.drops.push((egui::Rect::from_x_y_ranges(x, egui::Rangef::new(y, bottom)), (column.at, next), (column.at, next)));
        }
    }
    y = bottom;
    for (at, column) in columns.setups.iter().enumerate() {
        let end = cell(ui, at, columns.lines.len() + 1, y, &mut |ui| setup_end(app, ui, tree, column.at, w, out));
        bottom = bottom.max(end);
    }
    for at in 1..columns.setups.len() {
        ui.painter().vline(place.left() + at as f32 * width, top..=bottom, egui::Stroke::new(1.0, t.border));
    }
    ui.allocate_rect(egui::Rect::from_x_y_ranges(place.x_range(), egui::Rangef::new(top, bottom)), egui::Sense::hover());
}

/// How far what is said under a row starts from the tree's side: under its name.
fn under_a_name() -> f32 {
    crate::manufacture_tree_row::indent() + ui_kit::row_height()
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
        // One of another machine's column is picked alone.
        PickHow::Toggle => order.contains(&id),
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
pub(crate) fn picked_operations(w: &ManufactureWindow) -> Vec<String> {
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
        // Of columns beside each other, the one it started in.
        let whole = rows.iter().map(|r| r.1.x_range()).reduce(|a, b| egui::Rangef::new(a.min.min(b.min), a.max.max(b.max)));
        let column: Vec<_> = rows.iter().filter(|r| whole.is_some_and(|whole| in_column(r.1, whole, from.x))).cloned().collect();
        for id in swept(&column, from.y, to.y) {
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
/// `cam.operation.move` for all of them (one undo step), or with Ctrl held where copies of them go.
/// Esc cancels.
fn drag_operations(
    ui: &mut egui::Ui,
    setups: &[Value],
    drops: &[DropRow],
    w: &mut ManufactureWindow,
    run: &mut Option<(&'static str, Value)>,
) -> Option<crate::manufacture_copy::Dropped> {
    let moving = w.drag.clone()?;
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        w.drag = None;
        return None;
    }
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let copies = ui.input(|i| i.modifiers.command);
    ui.ctx().set_cursor_icon(if copies { egui::CursorIcon::Copy } else { egui::CursorIcon::Grabbing });
    // Not from one machine's version of an op to another's: that would take it off the first machine.
    let op_of = |s: &Value| text(if s["copy_of"].is_string() { &s["copy_of"] } else { &s["id"] }).to_string();
    let has = |s: &Value| s["operations"].as_array().into_iter().flatten().any(|o| moving.iter().any(|m| o["id"] == m.as_str()));
    let other_machine = |to: &Value| setups.iter().any(|from| has(from) && from["id"] != to["id"] && op_of(from) == op_of(to));
    let target = pointer.and_then(|p| drop_slot(drops, p)).filter(|(si, ..)| setups.get(*si).is_some_and(|to| copies || !other_machine(to)));
    if let Some((_, _, line)) = target {
        ui.painter().line_segment(line, egui::Stroke::new(2.0, solidcraft_theme::Tokens::get().accent));
    }
    if !ui.input(|i| i.pointer.any_released()) {
        ui.ctx().request_repaint();
        return None;
    }
    w.drag = None;
    let ((si, slot, _), first) = (target?, moving.first()?);
    let setup = setups.get(si)?;
    let ops: Vec<&str> = setup["operations"].as_array().into_iter().flatten().filter_map(|o| o["id"].as_str()).collect();
    if copies {
        let before = ops.get(slot).map(|o| (*o).to_string());
        return Some(crate::manufacture_copy::Dropped { operations: moving, setup: text(&setup["id"]).into(), before });
    }
    let before = drop_before(&ops, slot, &moving);
    // Dropped where they already are: nothing to do.
    let staying = moving.iter().all(|m| ops.contains(&m.as_str()));
    let place = ops.iter().position(|o| o == first);
    let after = place.map(|p| ops[p..].iter().find(|o| !moving.iter().any(|m| m == *o)).map(|o| (*o).to_string()));
    let together = place.is_some_and(|p| ops.get(p..p + moving.len()).is_some_and(|run| run.iter().zip(&moving).all(|(a, b)| a == b)));
    if staying && together && after == Some(before.clone()) {
        return None;
    }
    let mut params = json!({"operation": first, "also": moving[1..], "setup": text(&setup["id"])});
    if let Some(b) = before {
        params["before"] = json!(b);
    }
    *run = Some(("cam.operation.move", params));
    None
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
    // A press there takes the vise's handle, not what is behind it.
    if f.workholding.build.sliding.is_some() || f.workholding.build.on_handle {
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

/// The setup's fixtures with places for zero, known as the setup knows them: the ones the library
/// names, and the ones every vise has. The fixture that holds the stock is first.
pub(crate) fn zero_fixtures(w: &crate::manufacture_workholding::WorkholdingFields) -> Vec<crate::manufacture_setup::ZeroFixture> {
    let own = |def: &solidcraft_engine::doc::manufacture::model::FixtureDef, extra: bool| -> Vec<(String, String, bool)> {
        places_of(def).into_iter().map(|p| (p.id().to_string(), vise_place_name(p).to_string(), extra || !p.sets_zero())).collect()
    };
    let holder = crate::manufacture_workholding::holder_of(w).map(|(id, _)| id);
    let mut out: Vec<_> = w
        .uses
        .iter()
        .map(|u| crate::manufacture_setup::ZeroFixture {
            id: u.use_id().to_string(),
            name: w.called(u).to_string(),
            datums: if u.def.datums.is_empty() {
                own(&u.def, false)
            } else {
                // The library's own make up its zero; the vise's bed is still there to pick.
                let named = u.def.datums.iter().map(|d| (d.id.clone(), d.name.clone(), d.moves_with_jaw));
                named.chain(own(&u.def, true)).collect()
            },
        })
        .collect();
    out.sort_by_key(|x| Some(&x.id) != holder.as_ref());
    out
}

/// What a place every vise has is called.
fn vise_place_name(p: VisePlace) -> &'static str {
    match p {
        VisePlace::Bed => tr!("ui.cam.zero_vise_bed"),
        VisePlace::FixedJaw => tr!("ui.cam.zero_vise_fixed_jaw"),
        VisePlace::Width => tr!("ui.cam.zero_vise_width"),
        VisePlace::Between => tr!("ui.cam.zero_vise_between"),
        VisePlace::JawTop => tr!("ui.cam.zero_vise_jaw_top"),
    }
}

/// Whether `p`, a place every vise has, lies on one the library names on that fixture.
pub(crate) fn lies_on_a_named_one(p: &ZeroPlace, places: &[ZeroPlace]) -> bool {
    let every_vises = |p: &ZeroPlace| VisePlace::of_id(&p.place).is_some();
    every_vises(p) && places.iter().any(|q| q.fixture == p.fixture && !every_vises(q) && same_plane(p, q))
}

/// Keeps what the zero rows offer in step with the setup as last drawn: the fixtures' places,
/// those square to each axis, and where a zero left as it is stands.
fn keep_zero_places(app: &SolveApp, f: &mut SetupForm) {
    f.place.fixtures = zero_fixtures(&f.workholding);
    let doc = &app.session.doc;
    if let Some((_, away)) = f.place.zero_was.as_deref().and_then(crate::manufacture_setup::axes_rows) {
        f.place.away_was = away.map(|by| crate::length_input::shown(doc, by));
    }
    let Some((_, Some(drawn))) = &f.preview else { return };
    f.place.square = [0, 1, 2].map(|axis| {
        // A place every vise has is left out where the library names one there: two beds read wrong.
        let square = drawn.zero_places.iter().filter(|p| p.axis == Some(axis) && !lies_on_a_named_one(p, &drawn.zero_places));
        square.map(|p| crate::manufacture_setup::datum_pick(&p.fixture, &p.place)).collect()
    });
    if matches!(f.place.origin, crate::manufacture_setup::Origin::AsSet) {
        f.place.sides_now = drawn.zero_sides;
    }
}

/// Takes a click in the view on a fixture of the open setup form while it waits for one for zero:
/// a fixture in front of what the pointer is on in the design. One it can't use is said in the
/// form. The design's own selection is then left alone.
pub(crate) fn zero_click(app: &mut SolveApp, proj: &crate::viewport::Proj, clicked: Option<egui::Pos2>) {
    let Some(p) = clicked.filter(|p| !crate::shell::covered(app, *p)) else { return };
    let Some(Form::Setup(f)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { return };
    let made = f.preview.as_ref().and_then(|(_, p)| p.as_ref()).and_then(|p| Some((p.made.clone()?, p.zero_places.clone())));
    let Some((made, places)) = made.filter(|_| f.place.takes_fixture() && !f.workholding.uses.is_empty()) else { return };
    let (o, d) = proj.ray(p);
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    let (origin, direction) = ([o.x, o.y, o.z], [d.x, d.y, d.z]);
    let hit = solidcraft_engine::cmd::manufacture_zero_click::on_fixture(&made.0, made.1, &places, std::path::Path::new(&folder), origin, direction);
    let hit = match hit {
        Ok(None) => return,
        Ok(Some(hit)) => {
            let along = |q: [f64; 3]| (0..3).map(|k| (q[k] - origin[k]) * direction[k]).sum::<f64>();
            // What the pointer is on in the design hides the fixture behind it.
            use crate::viewport::Hit;
            let design = match app.viewport.hover.as_ref() {
                Some(Hit::Face { point, .. } | Hit::Edge { point, .. } | Hit::Vertex { point, .. }) => Some([point.x, point.y, point.z]),
                Some(Hit::Plane { .. }) | None => None,
                Some(_) => return,
            };
            if design.is_some_and(|q| along(q) <= along(hit.at)) {
                return;
            }
            Ok(hit)
        }
        Err(why) => Err(shop_error(&why).to_string()),
    };
    if let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        match hit {
            Ok(hit) => f.place.take_fixture(&hit.fixture, hit.pick.and_then(|p| serde_json::to_value(p).ok()), &hit.axes),
            Err(why) => f.place.missed = Some(why),
        }
    }
    let _ = app.run("select.set", json!({"items": []}));
}

/// For a setup being edited whose zero was made from picks: what happened when the picks no
/// longer give the saved zero, in the shop's words; `None` while they hold.
fn zero_moved_words(app: &SolveApp, f: &mut SetupForm) -> Option<String> {
    use solidcraft_engine::cmd::manufacture_zero::{ZeroCheck, check_setup_in_window};
    f.place.zero_was.as_ref()?;
    let id = f.editing.clone()?;
    let beside = solidcraft_engine::cmd::manufacture_fixture_solids::models_beside_changed();
    let key = (app.session.uid, app.session.work_revision(), beside, id);
    if let Some((was, words)) = &f.zero_moved
        && *was == key
    {
        return words.clone();
    }
    let last = f.zero_moved.take().filter(|(was, _)| was.0 == key.0 && was.3 == key.3).and_then(|(_, words)| words);
    let words = app.session.doc.manufacture.setup(&key.3).and_then(|setup| match check_setup_in_window(&app.session, setup) {
        // Its fixture's model is read beside the window.
        None => last,
        Some(ZeroCheck::Holds) => None,
        Some(ZeroCheck::Moved { by }) => Some(tr!("ui.cam.zero_moved", by = &crate::length_input::shown(&app.session.doc, by)).to_string()),
        Some(ZeroCheck::Unresolved(why)) => Some(tr!("ui.cam.zero_unread", why = &why).to_string()),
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

/// Asks the engine again what the form's zero picks give, when they or the setup changed, or
/// `again`. While a fixture's model is read beside the window, what the same picks gave stands.
fn refresh_zero_read(app: &SolveApp, f: &mut SetupForm, again: bool) {
    let Some(picks) = f.place.zero_picks(&app.session.doc) else {
        f.zero_read = None;
        return;
    };
    let picks = &picks;
    let mut probe = f.clone();
    (probe.preview, probe.hovered, probe.zero_read) = (None, None, None);
    let Some(bare) = params_without_picks(&app.session.doc, &probe) else {
        f.zero_read = None;
        return;
    };
    if !again && f.zero_read.as_ref().is_some_and(|(was, had, _)| *was == bare && had == picks) {
        return;
    }
    let last = f.zero_read.take().filter(|(_, had, _)| had == picks).and_then(|(_, _, read)| read);
    let read = serde_json::from_value::<Vec<solidcraft_engine::doc::manufacture::model::ZeroPick>>(Value::Array(picks.clone()))
        .ok()
        .and_then(|typed| solidcraft_engine::cmd::manufacture_zero::read_in_window(&app.session, &bare, &typed).ok())
        .and_then(|read| read.or(last));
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
    (probe.preview, probe.hovered, probe.zero_read) = (None, None, None);
    probe.workholding = crate::manufacture_workholding::new_fields();
    probe.offset = "G54".into();
    probe.offset_place.clone_from(&probe.offset_place_was);
    probe.op_number.clear();
    let Some(params) = params_without_picks(&app.session.doc, &probe) else { return };
    // The bore follows a typed diameter and a dovetail blank's height its tenon, so both count too.
    // So does ProShop's answer, whenever the drive gives it.
    let from =
        json!([app.session.work_revision(), f.stock.kind, f.stock.diameter, f.stock.tenon_height, f.stock.proshop.key(), f.stock.changed, params]);
    if f.stock.filled.from.as_ref() == Some(&from) {
        return;
    }
    let read =
        |params: &Value| solidcraft_engine::cmd::manufacture_pick::stock_of(&app.session, params).ok().and_then(|s| serde_json::to_value(s).ok());
    // The part on its own, for which way ProShop's block sits and whether the stock covers it;
    // the extra around it doesn't change that.
    let none = crate::length_input::shown(&app.session.doc, 0.0);
    for extra in [&mut probe.stock.side, &mut probe.stock.top, &mut probe.stock.bottom, &mut probe.stock.round_to] {
        extra.clone_from(&none);
    }
    probe.stock.extra = [none.clone(), none];
    let part_from = params_without_picks(&app.session.doc, &probe).map(|p| json!([app.session.work_revision(), p]));
    if part_from.is_none() || f.stock.filled.part_from != part_from {
        let part = part_from.as_ref().and_then(|p| read(&p[1]));
        f.stock.filled.part = part.as_ref().and_then(crate::manufacture_stock::part_size);
        if let Some(at) = part.as_ref().and_then(crate::manufacture_stock::middle_and_top) {
            crate::manufacture_stock::say_where_it_stands(&app.session.doc, &mut f.stock, at);
        }
        let faces = part_from.as_ref().and_then(|p| solidcraft_engine::cmd::manufacture_pick::preview(&app.session, &p[1]).ok());
        f.stock.filled.axes = faces.map(|p| [p.x, p.y, p.z]);
        f.stock.filled.part_from = part_from;
    }
    let doc = &app.session.doc;
    let turned = f.stock.filled.axes.and_then(|axes| crate::manufacture_stock::turn(doc, &mut f.stock, axes));
    if let Some(stock) = read(&params) {
        crate::manufacture_stock::refill(&app.session.doc, &mut f.stock, &stock);
    }
    if let Some(part) = f.stock.filled.part {
        if let Some(turned) = turned {
            crate::manufacture_stock::settle_turned(doc, &mut f.stock, turned, part);
        }
        // Changed in Design, the typed stock is turned once it is put back.
        if !f.stock.changed {
            f.stock.filled.stands_in = f.stock.filled.axes.map(|axes| (axes, part));
        }
    }
    crate::manufacture_stock::drive_tenon_width(doc, &mut f.stock);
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

/// The stock's size along the setup's X, Y and Z as the preview draws it.
fn stock_size(p: &solidcraft_engine::cmd::manufacture_pick::Preview) -> Option<[f64; 3]> {
    let along = |axis: [f64; 3]| {
        let at = |q: &[f64; 3]| q[0] * axis[0] + q[1] * axis[1] + q[2] * axis[2];
        let (lo, hi) = p.stock_edges.iter().flatten().map(at).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), z| (lo.min(z), hi.max(z)));
        (hi > lo && (hi - lo).is_finite()).then_some(hi - lo)
    };
    Some([along(p.x)?, along(p.y)?, along(p.z)?])
}

/// A length to show only: to 0.0001 in the design's unit, the shop's tenth in inches.
pub(crate) fn tenths(doc: &solidcraft_engine::doc::Document, mm: f64) -> String {
    let scale = solidcraft_engine::doc::expr::unit_info(length_input::unit(doc)).map_or(1.0, |(_, scale)| scale);
    length_input::shown(doc, (mm / scale * 1e4).round() / 1e4 * scale)
}

/// The line over a setup's Save: what Save would stop at, that nothing holds the stock, or that it
/// is ready. With it, everything to look at, for the list Show opens.
pub(crate) fn setup_checks(doc: &solidcraft_engine::doc::Document, f: &SetupForm) -> (Checks, Vec<crate::manufacture_warnings::Line>) {
    let mut items = crate::manufacture_workholding::missing(&f.workholding);
    if f.stock.nothing_to_cut() {
        items.push(if f.stock.is_casting() { tr!("ui.cam.casting_none") } else { tr!("ui.cam.stock_still_part") }.to_string());
    }
    if let Some((_, Some(drawn))) = f.preview.as_ref().filter(|(was, _)| !was.is_null()) {
        items.extend(crate::manufacture_workholding::dovetail_wrong(&f.workholding, &drawn.dovetail));
        items.extend(crate::manufacture_workholding::open_too_far(doc, &f.workholding, &drawn.open_too_far, &drawn.wide_reversed));
        items.extend(crate::manufacture_workholding::reversed_wrong(doc, &f.workholding, &drawn.reversed));
        items.extend(crate::manufacture_workholding::jaws_above(doc, &f.workholding, &drawn.jaws_above));
        items.extend(crate::manufacture_stock_joint::said(doc, &f.workholding, &drawn.joined));
    }
    // What Save would stop on comes first: the rest is only to look at.
    let line = if let Err(why) = setup_params(doc, f) {
        items.insert(0, why.clone());
        why
    } else if crate::manufacture_workholding::nothing_holds(&f.workholding) {
        tr!("ui.cam.fix_nothing_holds").to_string()
    } else if let Some(first) = items.first() {
        first.clone()
    } else {
        tr!("ui.cam.setup_ready").to_string()
    };
    let tone = if items.is_empty() { ui_kit::StatusTone::Dim } else { ui_kit::StatusTone::Warning };
    let then = if items.iter().any(|item| *item != line) { Then::Show } else { Then::Nothing };
    (Checks { line, tone, then, cut_time: None }, items.iter().map(|item| crate::manufacture_warnings::Line::words(item, false)).collect())
}

/// The name a setup saves under: the one typed, else made from the op number, else from its place.
pub(crate) fn setup_name(app: &SolveApp, f: &SetupForm) -> String {
    let typed = f.name.trim();
    if typed.is_empty() { made_setup_name(app, f) } else { typed.to_string() }
}

fn made_setup_name(app: &SolveApp, f: &SetupForm) -> String {
    match f.op_number.trim().parse::<u32>() {
        Ok(op) => format!("OP{op}"),
        Err(_) => format!("Setup {}", app.session.doc.manufacture.setups.len() + 1),
    }
}

/// The setup's name to type over, what the form is, and From template.
fn setup_head(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm) {
    let new = f.editing.is_none();
    if new {
        crate::manufacture_templates::refresh(app, f);
    }
    // A blank name is made from the op number, else the setup's place: the box shows that name
    // (George, 2026-12-17: nothing looks blank).
    let made = made_setup_name(app, f);
    let what = if new { tr!("cmd.cam.setup.create") } else { tr!("cmd.cam.setup.update") };
    let open_id = egui::Id::unique("cam_setup_templates_open");
    let templates = new && !f.template.list.is_empty();
    let pressed = page::head(ui, "cam_setup", |ui| {
        ui_kit::named_control(ui, tr!("ui.cam.name"), |ui| {
            ui.spacing_mut().text_edit_width = ui.available_width();
            ui_kit::text_field_tip(ui, &mut f.name, &made, tr!("ui.cam.name_hint"))
        });
        if templates {
            page::head_line(ui, what, tr!("ui.cam.from_template"), "cam_template", tr!("ui.cam.template_tip"), "cam:from-template")
        } else {
            false
        }
    });
    if new {
        // The list stays open while a template fills the form, so the form says which.
        let open = ui.data(|d| d.get_temp(open_id).unwrap_or(false)) != pressed;
        ui.data_mut(|d| d.insert_temp(open_id, open));
        crate::manufacture_templates::show(app, ui, f, open || f.template.pick != 0);
    }
}

/// Whether two lists name the same bodies, in any order.
fn same_bodies(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

/// What the last setup's toolpaths leave where the vise is placed, read again when the setup as
/// drawn, the design or a toolpath changed.
fn refresh_left(app: &SolveApp, ctx: &egui::Context, f: &mut SetupForm) {
    use solidcraft_engine::cmd::manufacture_stock_holding::begin_left_in_view;
    use solidcraft_engine::doc::manufacture::model::SetupFinding;
    let SetupForm { left_read, preview, workholding, .. } = f;
    let made =
        preview.as_ref().filter(|(was, _)| workholding.last_stock && !was.is_null()).and_then(|(was, p)| Some((was, p.as_ref()?.made.clone()?)));
    match made {
        Some((was, made)) => {
            let toolpaths = solidcraft_engine::cmd::manufacture_toolpath::toolpaths_made().to_string();
            left_read.follow(Some(ctx), (app.session.uid, app.session.revision, toolpaths, was.clone()), || {
                let job = begin_left_in_view(&app.session, &made.0)?;
                Some(move |stop: &std::sync::atomic::AtomicBool| job.run(stop))
            });
        }
        None => left_read.clear(),
    }
    workholding.left_on = left_read.read.as_ref().map(|left| left.findings.clone()).unwrap_or_default();
    workholding.on_sides_left = left_read.read.as_ref().filter(|left| left.whole || left.narrower).map(|left| left.narrower.then_some(left.past));
    // Only an answer says so: a setup that doesn't read, or a read that failed, tells nothing of
    // the sides (Verify Vera, 2026-12-25).
    let on_sides = |f: &SetupFinding| matches!(f, SetupFinding::StockLeftWhereHeld { on_bed: false, .. });
    workholding.sides_cut = left_read.read.as_ref().map(|left| !left.findings.iter().any(on_sides));
}

/// The form as the setup is drawn from it.
fn drawn_from(f: &SetupForm) -> SetupForm {
    let mut probe = f.clone();
    (probe.preview, probe.hovered, probe.zero_read) = (None, None, None);
    // Until the casting has its first change, the setup is drawn round the part.
    if probe.stock.is_casting() && probe.stock.casting.copies.is_empty() {
        probe.stock.casting.copies.clone_from(&probe.place.part);
    }
    probe
}

/// Works out the stock and zero drawn while the pointer is on what a click would take, `place`.
/// The fixtures are left out: placed, read and drawn again at every spot the pointer went over,
/// they held the whole window up.
fn refresh_hovered(app: &SolveApp, f: &mut SetupForm, place: Option<crate::manufacture_setup::Placement>, again: bool) {
    let hovered = place.and_then(|place| {
        let mut probe = SetupForm { place, ..drawn_from(f) };
        if let Some(axes) = probe.place.axes() {
            probe.stock = crate::manufacture_stock::seen_along(&app.session.doc, &probe.stock, axes);
        }
        let params = setup_params(&app.session.doc, &probe).ok().or_else(|| params_without_picks(&app.session.doc, &probe))?;
        if let Some(last) = f.hovered.take().filter(|(was, _)| !again && *was == params) {
            return Some(last);
        }
        let mut bare = params.clone();
        if let Some(bare) = bare.as_object_mut() {
            for of_fixtures in ["run_on", "run_order", "fixture_avoid", "fixture_bodies", "offset_place"] {
                bare.remove(of_fixtures);
            }
            bare.insert("workholding".into(), json!([]));
        }
        let read = |params: &Value| solidcraft_engine::cmd::manufacture_pick::preview(&app.session, params).ok();
        // Zero on a fixture still needs them.
        let drawn = read(&bare).or_else(|| read(&params));
        Some((params, drawn))
    });
    f.hovered = hovered;
}

/// Works the drawn setup out again when the form's parameters changed; `shown` is its placement
/// with what is under the pointer clicked.
pub(crate) fn refresh_preview(app: &SolveApp, f: &mut SetupForm, shown: Option<crate::manufacture_setup::Placement>) {
    let beside = solidcraft_engine::cmd::manufacture_fixture_solids::models_beside_changed();
    let again = std::mem::replace(&mut f.models_beside, beside) != beside;
    refresh_zero_read(app, f, again);
    refresh_hovered(app, f, shown, again);
    let probe = drawn_from(f);
    // While the zero picks do not pin a point yet, the stock is still drawn, with zero where it
    // was.
    let Some(params) = setup_params(&app.session.doc, &probe).ok().or_else(|| params_without_picks(&app.session.doc, &probe)) else {
        // A number half typed, or left blank: the stock and zero stay as last drawn instead of
        // blinking off at every key. `Null` marks them old, for whatever takes the setup as it now
        // stands. Round another part they would be wrong.
        match &mut f.preview {
            Some((was, Some(p))) if p.made.as_ref().is_some_and(|m| same_bodies(&m.0.part_bodies, &f.place.part)) => *was = Value::Null,
            drawn => *drawn = None,
        }
        (f.workholding.build.not_drawn, f.workholding.build.off_picture) = (None, None);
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
    crate::manufacture_workholding::follow_offsets(&mut f.workholding, &mut f.offset);
    crate::manufacture_same_part::settle(&mut f.workholding);
    if !again && f.preview.as_ref().is_some_and(|(was, _)| *was == params) {
        return;
    }
    let preview = solidcraft_engine::cmd::manufacture_pick::preview(&app.session, &params);
    let why = preview.as_ref().err().filter(|_| !f.workholding.uses.is_empty()).map(|e| shop_error(e).to_string());
    let mut made = preview.ok();
    if made.is_none()
        && probe.place.zero_picks(&app.session.doc).is_some()
        && let Some(bare) = params_without_picks(&app.session.doc, &probe)
    {
        made = solidcraft_engine::cmd::manufacture_pick::preview(&app.session, &bare).ok();
    }
    // Why no fixture is drawn, for the Fixture section to say: drawn without the picks, they are.
    f.workholding.build.not_drawn = why.filter(|_| made.is_none());
    f.workholding.build.off_picture = made.as_ref().and_then(|p| p.off_picture.first().cloned());
    if let Some(drawn) = made.as_ref() {
        crate::manufacture_workholding::take_said(&mut f.workholding, drawn);
    }
    if let Some(made) = made.as_ref().and_then(|p| p.made.as_ref()) {
        crate::manufacture_workholding::take_turns(&mut f.workholding, &made.0.workholding);
        f.workholding.same_part.drawn(&made.0);
    }
    f.preview = Some((params, made));
}

/// One part of the setup form under a header that folds it away. Folded, the header keeps
/// one line saying what the part holds; egui keeps each fold as it was left, form to form.
fn setup_part(ui: &mut egui::Ui, id: &str, title: &str, summary: &str, add: impl FnOnce(&mut egui::Ui)) {
    if ui_kit::section(ui, id, title, true, |ui| page::kept(ui, id, add)).is_none() && !summary.is_empty() {
        ui_kit::text(ui, summary, ui_kit::Text::Note(id));
    }
}

/// The parts of a folded section's line that say something.
fn joined(parts: &[String]) -> String {
    parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

/// The bodies being machined, as listed.
pub(crate) fn part_summary(p: &crate::manufacture_setup::Placement) -> String {
    p.part.iter().map(|b| p.body_words(b)).collect::<Vec<_>>().join(", ")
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
        StockType::Body | StockType::Casting => s.stock_bodies().join(", "),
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

/// The setup form's part and stock, and what follows from a change of either.
fn stock_part(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, size: Option<[f64; 3]>, error: &mut Option<String>) {
    let stock_was = f.stock.stock_bodies().to_vec();
    let kind_was = f.stock.kind;
    // The casting stock is a copy of the part as ticked now.
    f.stock.casting.part.clone_from(&f.place.part);
    let casting_tool = f.stock.casting.tool;
    let changes_were = f.stock.casting.changes.clone();
    f.place.called = crate::manufacture_operation_form::part_number(app);
    let summary = joined(&[part_summary(&f.place), material_summary(&f.material), stock_summary(&f.stock)]);
    setup_part(ui, "cam_setup_stock", tr!("ui.cam.section_part_stock"), &summary, |ui| {
        crate::manufacture_setup::show_model(ui, &mut f.place);
        // The casting stock is a copy of the part as ticked now.
        f.stock.casting.part.clone_from(&f.place.part);
        crate::manufacture_material::show(app, ui, &mut f.material);
        crate::manufacture_stock::show(app, ui, &mut f.stock);
        if f.stock.stock_type() == crate::manufacture_stock::StockType::Body {
            crate::manufacture_setup::pick_row(ui, &mut f.place, PickFor::Stock);
        }
        if let Some([x, y, z]) = size.map(|s| s.map(|mm| tenths(&app.session.doc, mm))) {
            let words = tr!("ui.cam.stock_is", x = x.as_str(), y = y.as_str(), z = z.as_str());
            ui_kit::text(ui, &words, ui_kit::Text::Note("cam_stock_is"));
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
    // One thing at a time takes the clicks in the view: the casting's tools or the placement.
    if !f.stock.is_casting() {
        f.stock.casting.tool = None;
    } else if f.stock.casting.tool.is_some() && casting_tool.is_none() {
        f.place.pick = None;
    } else if f.place.pick.is_some() {
        f.stock.casting.tool = None;
    }
    // The copies are the stock, never offered as the part.
    if f.stock.is_casting() {
        let copies = &f.stock.casting.copies;
        f.place.bodies.retain(|b| !copies.contains(b));
        for copy in copies {
            if !f.stock.bodies.contains(copy) {
                f.stock.bodies.push(copy.clone());
            }
        }
    }
    // The copy changed under the same name: the setup is drawn round it as it is now.
    if f.stock.casting.changes != changes_were {
        (f.preview, f.hovered, f.zero_read) = (None, None, None);
    }
    // What an earlier setup left has no box to put zero on yet: the part's box stands in.
    *f = std::mem::take(f).with_origin_on_the_part_after_earlier_setups();
    // A zero pick on a fixture body or on the stock's body says which it is on. On a stock of
    // several bodies the pick keeps the body's own name instead.
    f.place.fixture_bodies.clone_from(&f.workholding.design);
    f.place.stock_body = match f.stock.stock_bodies() {
        [one] => Some(one.clone()),
        _ => None,
    };
    f.workholding.build.one_waits(&mut f.place.pick);
    take_setup_click(app, f, error);
    // A body newly picked as the stock is not part of the part to machine (it would cut itself),
    // unless the stock holds every body of the part.
    let taken: Vec<String> = f.stock.stock_bodies().iter().filter(|b| !stock_was.contains(b)).cloned().collect();
    if !taken.is_empty() && f.place.part.iter().any(|p| !taken.contains(p)) {
        f.place.part.retain(|p| !taken.contains(p));
    }
}

/// The setup form's vises, risers and clamps, and how far toolpaths stay off them.
fn fixture_part(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm) {
    // Not from an old drawing: parallels ticked now keep the height they get.
    let drawn = f.preview.as_ref().filter(|(was, _)| !was.is_null()).and_then(|(_, p)| p.as_ref());
    f.workholding.stock_height = drawn.and_then(stock_size).map(|s| s[2]).or_else(|| {
        // A body as the stock is not drawn again; its box is known once a fixture is in.
        let (min, max) = drawn?.made.as_ref()?.1?;
        Some(max[2] - min[2])
    });
    f.workholding.bar_under = drawn.and_then(|p| p.bar_under);
    f.workholding.last_stock = f.stock.stock_type() == crate::manufacture_stock::StockType::FromSetup;
    f.workholding.on_sides = drawn.map(|p| crate::manufacture_workholding::on_sides(&p.jaws_above)).unwrap_or_default();
    f.workholding.openings = drawn.map(|p| p.openings.clone()).unwrap_or_default();
    refresh_left(app, ui.ctx(), f);
    crate::manufacture_workholding::follow_stock(&app.session.doc, &mut f.workholding);
    let summary = fixture_summary(&f.workholding);
    crate::manufacture_on_machine::refresh(app, &mut f.workholding, f.machine.as_deref().filter(|m| !m.is_empty()));
    // It folds like the others, also with nothing in it (George, 2026-12-29): the line then says so.
    let summary = if summary.is_empty() { tr!("ui.cam.fix_none_picked").to_string() } else { summary };
    setup_part(ui, "cam_setup_fixture", tr!("ui.cam.fix_heading"), &summary, |ui| {
        crate::manufacture_templates::show_usual(app, ui, f);
        crate::manufacture_workholding::show(app, ui, &mut f.workholding);
        crate::manufacture_workholding::show_design(ui, &mut f.workholding, &f.place.bodies, &mut f.place.part);
        crate::manufacture_workholding::show_clearance(ui, &app.session.doc, &mut f.workholding);
    });
}

/// The setup form's tool axis and X.
fn orientation_part(ui: &mut egui::Ui, f: &mut SetupForm) {
    let summary = orientation_summary(&f.place);
    setup_part(ui, "cam_setup_orientation", tr!("ui.cam.section_orientation"), &summary, |ui| {
        crate::manufacture_setup::show_orientation(ui, &mut f.place)
    });
}

/// The setup form's zero and work offset. The placement a hovered direction or origin would make.
fn origin_part(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, size: Option<[f64; 3]>) -> Option<crate::manufacture_setup::Placement> {
    let shown = hovered_placement(app, f);
    let st = app.session.world_state().ok();
    let words = crate::manufacture_setup::origin_words(shown.as_ref().unwrap_or(&f.place), st.as_deref());
    let editing = f.editing.is_some();
    keep_zero_places(app, f);
    let fixtures = f.place.fixtures.clone();
    let read = f.zero_read.as_ref().and_then(|(_, _, read)| read.clone());
    let moved = zero_moved_words(app, &mut *f);
    let follows =
        crate::manufacture_workholding::holder_of(&f.workholding).is_some_and(|(_, offset)| !offset.is_empty() && offset == f.offset.trim());
    let summary = joined(&[words.clone().unwrap_or_default(), f.offset.trim().to_string()]);
    setup_part(ui, "cam_setup_origin", tr!("ui.cam.section_zero"), &summary, |ui| {
        f.place.no_stock_box = f.stock.stock_type() == crate::manufacture_stock::StockType::FromSetup;
        crate::manufacture_setup::show_origin(ui, &mut f.place, editing, &fixtures, read.as_ref(), size.map(|[x, y, _]| [x, y]));
        crate::manufacture_setup::show_origin_words(ui, words.as_deref());
        let mark = follows.then(|| page::follows(tr!("ui.cam.offset_from_vise")));
        ui_kit::marked_expr_row(ui, tr!("ui.cam.work_offset"), &mut f.offset, "", mark);
    });
    // Said whether or not the section is folded.
    if let Some(moved) = moved.filter(|_| matches!(f.place.origin, crate::manufacture_setup::Origin::AsSet)) {
        ui_kit::text(ui, &moved, ui_kit::Text::Error("cam_zero_moved"));
    }
    shown
}

/// The setup form. False when it closes (Cancel, or OK sent its command).
fn setup_form(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, run: &mut Option<(&'static str, Value)>, error: &mut Option<String>) -> bool {
    crate::manufacture_setup_figure::set_stock_color(ui.ctx(), crate::prefs::cam_stock_colour(&app.preferences));
    load_machines(app, f);
    setup_head(app, ui, f);
    let out_of_reach = crate::manufacture_shop_folder::out_of_reach(f);
    crate::manufacture_shop_folder::show(ui, &out_of_reach);
    page::pair(ui, f, machine_row, |ui, f| {
        ui_kit::text_row(ui, tr!("ui.cam.op_number"), &mut f.op_number, tr!("ui.cam.on_machine_hint"));
    });
    newer_machine_line(app, ui, f, error);
    let size = f.drawn().and_then(stock_size);
    for line in long_stock_lines(&app.session.doc, f, size) {
        ui_kit::status_line(ui, &line, ui_kit::StatusTone::Warning);
    }
    // Each section folds away once it is done (George 2026-12-07), and folded shows what it holds.
    let mut shown = None;
    let faced = f.place.axes();
    for part in crate::manufacture_setup_order::order(&app.preferences.cam_setup_order) {
        match part {
            SetupPart::Stock => stock_part(app, ui, f, size, error),
            SetupPart::Orientation => orientation_part(ui, f),
            SetupPart::Origin => shown = origin_part(app, ui, f, size),
            SetupPart::Fixture => fixture_part(app, ui, f),
        }
    }
    // Read by the sections just now: the line is over them.
    if crate::manufacture_shop_folder::out_of_reach(f) != out_of_reach {
        ui.ctx().request_repaint();
    }
    // Turned just now: the stock is drawn where it stands, not turned with the axes for a moment.
    if f.place.axes() != faced {
        follow_stock_sizes(app, f);
    }
    refresh_preview(app, f, shown);
    // Saved as one fixture from the setup as it now stands.
    let made = f.preview.as_ref().filter(|(params, p)| p.is_some() && !params.is_null()).map(|(params, _)| params.clone());
    crate::manufacture_fixture_build::settle_save(app, &mut f.workholding, made.as_ref());
    let place = f.offset_place.trim();
    let rounded = f.stock.stock_type().relative().then(|| f.stock.round_to.trim());
    let more = [(tr!("ui.cam.offset_place"), if place.is_empty() { tr!("ui.cam.not_known") } else { place })];
    let more = page::more_line(&[&more[..], &rounded.map(|r| (tr!("ui.cam.stock_round_to"), r)).into_iter().collect::<Vec<_>>()].concat());
    if ui_kit::section(ui, "cam_setup_more", tr!("ui.cam_op_more"), false, |ui| {
        let unit = length_input::unit(&app.session.doc);
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.offset_place_tip"), |ui| {
            // The unit in the label: the hint shows only while the row is empty (Bench Ben, #448).
            ui_kit::text_row(ui, &format!("{} ({unit})", tr!("ui.cam.offset_place")), &mut f.offset_place, tr!("ui.cam.not_known"));
        });
        crate::manufacture_stock::show_more(app, ui, &mut f.stock);
    })
    .is_none()
    {
        ui_kit::text(ui, &more, ui_kit::Text::Note("cam_setup_more"));
    }
    if let Some(id) = &f.editing
        && std::mem::take(&mut f.stock.put_back)
    {
        *run = Some(("cam.setup.stock_as_typed", json!({ "setup": id })));
    }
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
    let call = || {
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
    };
    // Pressed on a fixture's card: what is typed is saved first, then its component is opened.
    if f.workholding.to_design.is_some() {
        match call() {
            Ok(save) => *run = Some(save),
            Err(e) => *error = Some(e),
        }
    }
    let mut vises = f.vises_read.clone();
    let closed = form_buttons(ui, call, run, error);
    let of = (f.editing.as_deref(), f.workholding.to_design.as_deref());
    if crate::manufacture_vises_read::hold(app, ui.ctx(), &mut vises, of, run) && run.is_none() {
        match call() {
            Ok(save) => *run = Some(save),
            Err(e) => *error = Some(e),
        }
    }
    f.vises_read = vises;
    closed
}

/// Where Save and Cancel go while a form is drawn by [`with_pinned_buttons`], and what that strip is known by.
fn footer_id() -> egui::Id {
    egui::Id::unique("cam_form_footer")
}

/// Buttons in the strip at the bottom of a form drawn by [`with_pinned_buttons`], or where `ui` is
/// when it has none.
pub(crate) fn in_the_strip<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let Some((rect, id)) = ui.ctx().data(|d| d.get_temp::<(egui::Rect, egui::Id)>(footer_id())) else { return ui.horizontal(add).inner };
    let inner = rect.shrink2(egui::vec2(0.0, ui_kit::row_height() * 0.3));
    // Known by the strip and not by how many widgets are over it: a line that came or went there
    // between press and release, like what a check found, lost the click. Each form's own, since
    // the tool form may be in view beside another.
    let known = egui::UiBuilder::new().scope_id(id);
    let mut child = ui.new_child(known.max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.set_clip_rect(rect);
    child.horizontal(add).inner
}

/// A form's fields scroll in `add`, above a strip at the panel's bottom where [`form_buttons`]
/// puts Save and Cancel, so they never move (George, 2026-12-07: "locked to the bottom of the
/// window").
///
/// `error` is why the last Save was refused. It shows in the same strip, over the buttons, so it
/// is in view wherever the form is scrolled to.
pub(crate) fn with_pinned_buttons(ui: &mut egui::Ui, salt: &str, error: Option<&str>, add: impl FnOnce(&mut egui::Ui)) {
    with_pinned_checks(ui, salt, false, error, None, add);
}

/// What the button at the end of a form's [`Checks`] line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Then {
    /// No button.
    Nothing,
    /// Stops the work going on.
    Stop,
    /// Opens the list of things to check.
    Show,
}

/// What a form's bottom strip says over its buttons, on one line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Checks {
    pub line: String,
    pub tone: ui_kit::StatusTone,
    pub then: Then,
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

impl Checks {
    /// The line's room with nothing in it.
    fn quiet() -> Self {
        Checks { line: String::new(), tone: ui_kit::StatusTone::Dim, then: Then::Nothing, cut_time: None }
    }
}

/// [`with_pinned_buttons`] with `checks` on one line over the buttons, so any number of things to
/// check never pushes the form away or locks it (George, 2026-12-22). `top` starts it at its top.
/// Returns what its button was pressed for.
pub(crate) fn with_pinned_checks(
    ui: &mut egui::Ui,
    salt: &str,
    top: bool,
    error: Option<&str>,
    checks: Option<&Checks>,
    add: impl FnOnce(&mut egui::Ui),
) -> Option<Then> {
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
    let line = if checks.is_some() { ui_kit::row_height() + t.space_4 } else { 0.0 };
    let cut_time = checks.and_then(|c| c.cut_time.as_ref());
    let checks_top = footer.top() - line;
    let line_top = checks_top - if cut_time.is_some() { ui_kit::row_height() } else { 0.0 };
    let strip = egui::Rect::from_min_max(egui::pos2(full.left(), line_top - reason), full.max);
    ui.ctx().data_mut(|d| d.insert_temp(footer_id(), (footer, footer_id().with(salt))));
    // The scroll bar runs down the panel's own edge, in the side room right of the fields, so it
    // never lies over a box (George, 2026-12-10: "just move the scroll bar"). The fields stay
    // where they were: the area reaches into the side room and its content stops short of it.
    let side = side_space();
    let fields = egui::Rect::from_min_max(full.min, egui::pos2(full.right(), strip.top().max(full.top())));
    let area = fields.with_max_x(fields.right() + side);
    let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(*ui.layout()));
    let mut rows = egui::ScrollArea::vertical().id_salt(salt).max_height(area.height()).auto_shrink([false, false]);
    if top {
        rows = rows.vertical_scroll_offset(0.0);
    }
    rows.show_viewport(&mut scroll, |ui, seen| {
        egui::Frame::NONE.inner_margin(egui::Margin { right: side as i8, ..egui::Margin::ZERO }).show(ui, add);
        // Scrolled to its end, a form that gets shorter keeps its rows where they are, with room
        // under the last one until the person scrolls up: they slid under the pointer otherwise.
        // A few rows at most, so what is left is never out of sight.
        let gone = (seen.bottom() - ui.min_rect().height()).min(ui_kit::row_height() * 4.0).min(seen.height() / 2.0);
        if gone > 0.0 {
            ui.allocate_exact_size(egui::vec2(0.0, (gone - ui.spacing().item_spacing.y).max(0.0)), egui::Sense::hover());
        }
    });
    ui.allocate_rect(fields, egui::Sense::hover());
    ui.ctx().data_mut(|d| d.remove::<(egui::Rect, egui::Id)>(footer_id()));
    ui.painter().hline(strip.x_range(), strip.top(), egui::Stroke::new(1.0, t.border));
    if let Some(e) = error {
        let at = egui::Rect::from_min_max(strip.min, egui::pos2(strip.right(), line_top)).shrink2(egui::vec2(0.0, t.space_4));
        ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
            ui.set_clip_rect(at);
            egui::ScrollArea::vertical().id_salt((salt, "error")).show(ui, |ui| ui_kit::text(ui, e, ui_kit::Text::Error("cam_error")));
        });
    }
    if let Some(time) = cut_time {
        cut_time_line(ui, egui::Rect::from_x_y_ranges(strip.x_range(), line_top..=checks_top), time);
    }
    let pressed = checks.and_then(|c| checks_line(ui, egui::Rect::from_x_y_ranges(strip.x_range(), checks_top..=footer.top()), c));
    ui.allocate_rect(strip, egui::Sense::hover());
    pressed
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
    let side = t.form_icon_size;
    let icon = egui::Rect::from_center_size(egui::pos2(inside.left() + side / 2.0, at.center().y), egui::vec2(side, side));
    crate::icons::paint_icon(ui.painter(), icon, "timeline_play", 1.0);
    let inside = egui::Rect::from_min_max(egui::pos2(icon.right() + t.space_4, inside.top()), inside.max);
    let words = egui::RichText::new(tr!("ui.cam.cut_time")).size(t.font_label).color(t.form_ink);
    let room = (left - t.space_4 - inside.left()).max(0.0);
    let words = egui::WidgetText::from(words).into_galley(ui, Some(egui::TextWrapMode::Truncate), room, egui::FontId::proportional(t.font_label));
    ui.painter().galley(egui::pos2(inside.left(), at.center().y - words.size().y / 2.0), words, t.form_ink);
    crate::scenario::publish_target("cam:cut-time", at);
    ui.interact(at, ui.scope_id().with("cam_cut_time"), egui::Sense::hover()).on_hover_text(&now.hint);
}

/// The one line of [`Checks`] in `at`, with its button at the end; what the button was pressed for.
fn checks_line(ui: &mut egui::Ui, at: egui::Rect, c: &Checks) -> Option<Then> {
    if c.line.is_empty() {
        return None;
    }
    // A warning too long for its line is read whole in the list.
    let font = egui::FontId::proportional(solidcraft_theme::Tokens::get().font_label);
    let cut_off = || ui.painter().layout_no_wrap(c.line.clone(), font, ui.visuals().text_color()).size().x > at.width();
    let then = if c.then == Then::Nothing && c.tone == ui_kit::StatusTone::Warning && cut_off() { Then::Show } else { c.then };
    let button = match then {
        Then::Nothing => None,
        Then::Stop => Some((tr!("ui.cam.stop_generate"), "cam:draft-stop")),
        Then::Show => Some((tr!("ui.cam_op_checks_show"), "cam:checks-show")),
    };
    let mut pressed = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        if let Some((word, target)) = button {
            let button = ui_kit::button(ui, word, ui_kit::Button::Enabled(true));
            crate::scenario::publish_target(target, button.rect);
            pressed = button.clicked();
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui_kit::status_line_short(ui, &c.line, c.tone));
    });
    pressed.then_some(then)
}

/// OK and Cancel under a form. False when the form closes; OK leaves the command in `run`, and
/// an unusable value stays in the form with its reason.
pub(crate) fn form_buttons(
    ui: &mut egui::Ui,
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    form_buttons_with(ui, false, params, run, error)
}

/// [`form_buttons`] with Save in the main button's colour, as the toolpath form's is.
pub(crate) fn form_buttons_with(
    ui: &mut egui::Ui,
    main_save: bool,
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    form_buttons_after(ui, None, (tr!("ui.cam.save"), "save", true, main_save), params, run, error).0
}

/// [`form_buttons`] with other words and picture on Save, and whether it can be pressed.
pub(crate) fn form_buttons_named(
    ui: &mut egui::Ui,
    (words, icon, on): (&str, &str, bool),
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    form_buttons_after(ui, None, (words, icon, on, true), params, run, error).0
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
    form_buttons_after(ui, Some(first), (tr!("ui.cam.save"), "save", true, false), params, run, error)
}

fn form_buttons_after(
    ui: &mut egui::Ui,
    first: Option<(&str, &str, bool)>,
    // Its words, picture, whether it can be pressed, and whether it has the main button's color.
    (save, icon, can, main_save): (&str, &str, bool, bool),
    params: impl FnOnce() -> Result<(&'static str, Value), String>,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> (bool, bool) {
    let (mut open, mut firsts) = (true, false);
    in_the_strip(ui, |ui| {
        if let Some((words, icon, on)) = first {
            let button = ui_kit::icon_label_button(ui, words, icon, on, false);
            crate::scenario::publish_target("cam:form-first", button.rect);
            firsts = button.clicked();
        }
        if ui_kit::icon_label_action(ui, save, Some(icon), can, main_save).clicked() || firsts {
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
