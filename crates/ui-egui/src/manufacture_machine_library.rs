//! The machine library: the shop adds, copies, changes and removes its machines without anyone
//! changing the app. It looks and works as the fixture library does.
//!
//! A new machine starts as a copy of the one most like it, which brings its control, axes and head
//! along; what is typed over it is saved in one file every PC reads
//! ([`solidcraft_engine::cmd::manufacture_machine_library`]). A saved job keeps its own copy.

use std::sync::Arc;

use serde_json::{Value, json};
use solidcraft_cam_library::machines::{Entry, Listed, Table};
use solidcraft_engine::cmd::manufacture_machine_library::{self as engine, ShopList};
use solidcraft_engine::cmd::{machine_shown_name, shop_machines};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{AxisKind, Machine};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_fixture_hover::What;
use crate::manufacture_fixture_library::words;
use crate::manufacture_fixture_rows::{self as fixture_rows, Asked, Fixture};
use crate::manufacture_machine_shelf as shelf;
use crate::manufacture_setup_art as art;
use crate::manufacture_window::tenths;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;
use crate::{length_input, manufacture_tool_shelf as tool_shelf, manufacture_window};

/// A number as it opened and as typed: one nobody touched is saved as it was, not as it reads.
#[derive(Clone, Debug, Default, PartialEq)]
struct Typed {
    text: String,
    was: Option<(String, f64)>,
}

impl Typed {
    fn of(text: String, value: f64) -> Typed {
        Typed { text: text.clone(), was: Some((text, value)) }
    }

    fn length(doc: &Document, mm: f64) -> Typed {
        Typed::of(tenths(doc, mm), mm)
    }

    /// A feed in the shop's unit a minute, its unit said beside the box.
    fn feed(doc: &Document, mm: f64) -> Typed {
        let scale = length_input::eval(doc, "1", Kind::Length).unwrap_or(1.0);
        Typed::of(plain((mm / scale * 10.0).round() / 10.0), mm)
    }

    fn value(&self, doc: &Document, kind: Kind, what: &str) -> Result<f64, String> {
        match &self.was {
            Some((text, value)) if *text == self.text => Ok(*value),
            _ => length_input::eval(doc, &self.text, kind)
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or_else(|| tr!("ui.cam.machlib_bad_number", what = what).to_string()),
        }
    }
}

fn plain(v: f64) -> String {
    let text = format!("{v:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_string)
}

/// A machine being added or changed.
#[derive(Clone, Debug)]
pub struct Edit {
    /// What it was opened with; a new one has no id.
    entry: Entry,
    /// Its hash when editing began; `None` for a new one.
    was: Option<String>,
    /// The machine a new one starts from: its place in the list.
    from: usize,
    name: String,
    post: usize,
    travel: Option<[Typed; 3]>,
    rpm: Typed,
    feed: Typed,
    rapid: Typed,
    /// Length, width and the spindle's height over it; `None` for a table that turns.
    table: Option<[Typed; 3]>,
    setter: Option<bool>,
    library: Option<String>,
    /// The name of a tool library being made.
    new_library: Option<String>,
    proshop: String,
    note: Option<Result<String, String>>,
    /// Save was pressed with a row that doesn't read: which one is said until it does.
    unread: bool,
}

/// The Machine library panel.
#[derive(Clone, Debug, Default)]
pub struct MachinesForm {
    looked: bool,
    find: String,
    note: Option<Result<String, String>>,
    /// The machine Remove was pressed on once: pressed again, it is removed.
    remove_ask: Option<String>,
    /// The machine just removed, by id and name, and what puts it back.
    undo: Option<(String, String, Value)>,
    edit: Option<Box<Edit>>,
    /// Opened from a setup's Machine list to add one: it closes once that is done.
    adding: bool,
    /// The machine added, for the setup that asked.
    pub(crate) made: Option<String>,
    /// The tool libraries read, and one made here that they don't have yet.
    libraries: Vec<String>,
    library_made: Option<String>,
    /// The tool libraries are being read for this form.
    libraries_asked: bool,
}

impl MachinesForm {
    /// Open on a new machine, for the setup form whose Machine list asked.
    pub(crate) fn add_one() -> MachinesForm {
        MachinesForm { adding: true, ..MachinesForm::default() }
    }
}

fn run(app: &mut SolveApp, id: &str, p: Value) -> Result<Value, String> {
    app.session.execute(id, &p).map_err(|e| words(&e.to_string()))
}

/// The machines as listed now.
fn list(app: &SolveApp) -> Arc<ShopList> {
    app.session.cam_machines.clone().unwrap_or_else(|| Arc::new(ShopList::built_in()))
}

/// The posts there are, and what their control is called.
fn posts() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for m in shop_machines() {
        if !out.iter().any(|(post, _)| *post == m.post) {
            let name = match m.post.as_str() {
                "haas-ngc" => tr!("ui.cam.machlib_post_haas").to_string(),
                "mazak-smooth" => tr!("ui.cam.machlib_post_mazak").to_string(),
                other => other.to_string(),
            };
            out.push((m.post, name));
        }
    }
    out
}

/// What the shop calls it.
fn called(l: &Listed) -> &str {
    machine_shown_name(&l.machine.id, &l.machine.name)
}

/// The letters of its turning axes.
fn turning(m: &Machine) -> Vec<char> {
    m.head_axes.iter().chain(&m.table_axes).filter(|a| a.kind == AxisKind::Rotary).map(|a| a.address).collect()
}

/// The line under a machine's name: its travels, and its turning axes or top RPM.
fn detail(doc: &Document, m: &Machine) -> String {
    let unit = length_input::unit(doc);
    let scale = length_input::eval(doc, "1", Kind::Length).unwrap_or(1.0);
    let size: Option<Vec<String>> = ['X', 'Y', 'Z'].into_iter().map(|a| m.travel(a).map(|mm| plain((mm / scale * 10.0).round() / 10.0))).collect();
    let size = size.map(|s| format!("{} {unit}", s.join(" × ")));
    let second = match turning(m).as_slice() {
        [] => tr!("ui.cam.machlib_rpm", rpm = grouped(m.max_spindle_rpm).as_str()),
        [one] => one.to_string(),
        [first, rest @ ..] => tr!("ui.cam.machlib_axes", first = first.to_string().as_str(), last = rest.iter().collect::<String>().as_str()),
    };
    size.into_iter().chain([second]).collect::<Vec<_>>().join(", ")
}

/// 12000 as 12,000.
fn grouped(v: f64) -> String {
    let digits = format!("{:.0}", v.max(0.0));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn unproved(l: &Listed) -> bool {
    engine::post_unproved(&l.machine, l.entry.as_ref().and_then(|e| e.proved.as_ref()))
}

impl Edit {
    /// The form on `l`: that machine itself, or a new one that starts as a copy of it.
    fn of(doc: &Document, l: &Listed, copy: bool, from: usize) -> Edit {
        let mut entry = engine::shown(l);
        if copy {
            // Nor the tools standing in the other machine.
            entry = Entry { id: String::new(), name: String::new(), proshop_resources: None, tool_library: None, model: None, proved: None, ..entry };
        }
        Edit {
            was: (!copy).then(|| engine::hash_of(l)),
            from,
            name: entry.name.clone(),
            post: posts().iter().position(|(post, _)| Some(post) == entry.post.as_ref()).unwrap_or_default(),
            travel: entry.travel.map(|t| t.map(|mm| Typed::length(doc, mm))),
            rpm: Typed::of(plain(l.machine.max_spindle_rpm), l.machine.max_spindle_rpm),
            feed: Typed::feed(doc, l.machine.max_feed),
            rapid: Typed::feed(doc, l.machine.rapid_feed),
            table: entry.table.map(|t| [t.size[0], t.size[1], t.below_spindle].map(|mm| Typed::length(doc, mm))),
            setter: entry.tool_setter,
            library: entry.tool_library.clone(),
            new_library: None,
            proshop: entry.proshop_resources.iter().flatten().cloned().collect::<Vec<_>>().join(", "),
            note: None,
            unread: false,
            entry,
        }
    }

    fn is_new(&self) -> bool {
        self.was.is_none()
    }

    /// A new machine starts from `l` instead. Its names and its tool library are its own, whatever
    /// it starts from.
    fn start_from(&mut self, doc: &Document, l: &Listed, from: usize) {
        let (name, proshop) = (std::mem::take(&mut self.name), std::mem::take(&mut self.proshop));
        let (library, new_library, unread) = (self.library.take(), self.new_library.take(), self.unread);
        *self = Edit { name, proshop, library, new_library, unread, ..Edit::of(doc, l, true, from) };
    }

    /// The machine the rows make, ready to save.
    ///
    /// # Errors
    /// The first row that doesn't read, in the person's words.
    fn machine(&self, doc: &Document) -> Result<Entry, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(tr!("ui.cam.machlib_need_name").to_string());
        }
        let lengths = |rows: &[Typed; 3], what: &str| -> Result<[f64; 3], String> {
            let [a, b, c] = rows;
            Ok([a.value(doc, Kind::Length, what)?, b.value(doc, Kind::Length, what)?, c.value(doc, Kind::Length, what)?])
        };
        let travel = self.travel.as_ref().map(|t| lengths(t, tr!("ui.cam.machlib_travel"))).transpose()?;
        let table = self.table.as_ref().map(|t| lengths(t, tr!("ui.cam.machlib_table"))).transpose()?;
        let proshop: Vec<String> = self.proshop.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        Ok(Entry {
            name: name.to_string(),
            post: posts().get(self.post).map(|(post, _)| post.clone()).or_else(|| self.entry.post.clone()),
            travel,
            max_spindle_rpm: Some(self.rpm.value(doc, Kind::Unitless, tr!("ui.cam.machlib_top_rpm"))?),
            max_feed: Some(self.feed.value(doc, Kind::Length, tr!("ui.cam.machlib_feed"))?),
            rapid_feed: Some(self.rapid.value(doc, Kind::Length, tr!("ui.cam.machlib_rapid"))?),
            table: table.map(|[x, y, below_spindle]| Table { size: [x, y], below_spindle }),
            tool_setter: self.setter,
            tool_library: self.library.clone(),
            proshop_resources: (!proshop.is_empty() || self.entry.proshop_resources.is_some()).then_some(proshop),
            ..self.entry.clone()
        })
    }
}

/// Draw the panel. True while it stays open.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut MachinesForm) -> bool {
    if !std::mem::replace(&mut f.looked, true) {
        shelf::look_again(ui.ctx());
    }
    let shelf = shelf::shelf(ui.ctx());
    if f.adding && f.edit.is_none() && !shelf.reading() {
        let list = list(app);
        let last = app.session.doc.manufacture.setups.iter().rev().find_map(|s| s.machine.clone());
        let from = list.machines.iter().position(|l| Some(&l.machine.id) == last.as_ref()).unwrap_or_default();
        f.edit = list.machines.get(from).map(|l| Box::new(Edit::of(&app.session.doc, l, true, from)));
    }
    if let Some(mut e) = f.edit.take() {
        let mut open = true;
        match edit_rows(app, ui, &shelf.folder, f, &mut e) {
            After::Stays => f.edit = Some(e),
            After::Closed => open = !f.adding,
            After::Saved(id) => {
                shelf::took(app, ui.ctx());
                f.note = Some(Ok(tr!("ui.cam.machlib_saved", name = e.name.trim())));
                open = !f.adding;
                f.made = f.adding.then_some(id);
            }
        }
        return open;
    }
    if shelf.folder.is_empty() && !shelf.reading() {
        ui_kit::status_line(ui, tr!("ui.cam.machlib_no_folder"), ui_kit::StatusTone::Dim);
    }
    if let Some(why) = &shelf.away {
        ui_kit::status_line(ui, tr!("ui.cam.machlib_away"), ui_kit::StatusTone::Warning).backing_on_hover_text(why);
    }
    match &f.note {
        Some(Ok(said)) => {
            ui_kit::text(ui, said, ui_kit::Text::Note("cam_machlib_said"));
        }
        Some(Err(why)) => {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_machlib_error"));
        }
        None => {}
    }
    if let Some((id, _, entry)) = f.undo.clone()
        && ui_kit::icon_label_button(ui, tr!("ui.cam.machlib_undo"), "undo", true, false).clicked()
    {
        restore(app, ui.ctx(), f, &shelf.folder, &id, entry);
    }
    list_rows(app, ui, f, &shelf.folder)
}

fn restore(app: &mut SolveApp, ctx: &egui::Context, f: &mut MachinesForm, folder: &str, id: &str, entry: Value) {
    let back = run(app, "cam.machines.restore", json!({ "folder": folder, "id": id, "entry": entry }));
    let name = || list(app).machines.iter().find(|l| l.machine.id == id).map_or_else(|| id.to_string(), |l| called(l).to_string());
    match back {
        Ok(_) => {
            f.undo = None;
            f.note = Some(Ok(tr!("ui.cam.machlib_back", name = name().as_str())));
            shelf::took(app, ctx);
        }
        Err(why) => f.note = Some(Err(why)),
    }
}

/// The list: its search box, a line for each machine, and a new one's button. False once it is closed.
fn list_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut MachinesForm, folder: &str) -> bool {
    ui_kit::search_field(ui, egui::Id::unique("cam_machlib_find"), &mut f.find, tr!("ui.cam.machlib_find"));
    let list = list(app);
    let typed = f.find.trim().to_lowercase();
    let shown: Vec<(usize, &Listed)> = list.machines.iter().enumerate().filter(|(_, l)| called(l).to_lowercase().contains(&typed)).collect();
    let can_save = !folder.is_empty();
    let menu = |l: &Listed| {
        let mut items = vec![
            ui_kit::Item::action("edit", tr!("ui.cam.fixlib_edit"), "edit"),
            ui_kit::Item::action("copy", tr!("ui.cam.machlib_copy"), "copy"),
            ui_kit::Item::action("remove", tr!("ui.cam.fixlib_remove"), "delete"),
        ];
        if unproved(l) {
            items.insert(2, ui_kit::Item::action("proved", tr!("ui.cam.machlib_proved"), "finish"));
        }
        items
    };
    let rows: Vec<Fixture<'_>> = shown
        .iter()
        .map(|(_, l)| Fixture {
            what: What::Machine,
            stand_in: if turning(&l.machine).is_empty() { art::mill } else { art::mill_that_turns },
            key: &l.machine.id,
            name: called(l),
            part: "",
            detail: detail(&app.session.doc, &l.machine),
            starred: false,
            menu: if can_save { menu(l) } else { Vec::new() },
        })
        .collect();
    let mut answered = None;
    let asked = fixture_rows::show(ui, (folder, "cam:machine"), fixture_rows::Look::Lines, &rows, |ui, k| {
        let Some((i, l)) = shown.get(k) else { return };
        if unproved(l) {
            ui_kit::status_line(ui, tr!("ui.cam.machlib_unproved_short"), ui_kit::StatusTone::Warning)
                .backing_on_hover_text(tr!("ui.cam.machlib_unproved"));
        }
        if f.remove_ask.as_deref() == Some(l.machine.id.as_str())
            && let Some(yes) = remove_rows(ui, called(l))
        {
            answered = Some((*i, yes));
        }
    });
    if shown.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.machlib_not_found"), ui_kit::Text::Note("cam_machlib_empty"));
    }
    // One of the file that can't be read is said, and what it says is in the hover.
    if !list.problems.is_empty() {
        let why: Vec<String> = list.problems.iter().map(|p| format!("{}: {}", p.id, p.why)).collect();
        let said = tr!("ui.cam.machlib_unread", count = list.problems.len().to_string().as_str());
        ui_kit::status_line(ui, &said, ui_kit::StatusTone::Warning).backing_on_hover_text(why.join("\n"));
    }
    let open = foot_row(app, ui, f, folder, &list);
    if let Some(asked) = asked {
        let (k, item) = match asked {
            Asked::Open(k) => (k, "edit".to_string()),
            Asked::Menu(k, item) => (k, item),
        };
        if let Some((i, l)) = shown.get(k).filter(|_| can_save) {
            picked(app, ui.ctx(), f, folder, (*i, l), &item);
        }
    }
    if let Some((i, yes)) = answered {
        f.remove_ask = None;
        if let Some(l) = list.machines.get(i).filter(|_| yes) {
            remove(app, ui.ctx(), f, folder, l);
        }
    }
    open
}

/// Whether to really remove it: yes, no, or no answer yet.
fn remove_rows(ui: &mut egui::Ui, name: &str) -> Option<bool> {
    ui_kit::text(ui, &tr!("ui.cam.machlib_remove_ask", name = name), ui_kit::Text::Note("cam_machlib_remove_ask"));
    ui.horizontal(|ui| {
        let yes = ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_remove"), "delete", true, true).clicked();
        let no = ui_kit::icon_label_action(ui, tr!("ui.cam.fixlib_cancel"), None, true, false).clicked();
        (yes || no).then_some(yes)
    })
    .inner
}

/// Under the list: one that was taken off put back, and the folder; in the panel's bottom strip a
/// new machine, and Close. False once it is closed.
fn foot_row(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut MachinesForm, folder: &str, list: &ShopList) -> bool {
    ui.add_space(Tokens::get().space_8);
    let can = !folder.is_empty() && !list.newer;
    let (add, close) = manufacture_window::in_the_strip(ui, |ui| {
        let add = ui_kit::icon_label_action(ui, tr!("ui.cam.machine_add"), Some("plus"), can, true);
        let add = if list.newer { add.backing_on_hover_text(tr!("ui.cam.machlib_newer_file")) } else { add };
        (add.clicked(), ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_close"), "close", true, false).clicked())
    });
    if add && let Some(l) = list.machines.first() {
        (f.note, f.undo, f.remove_ask) = (None, None, None);
        f.edit = Some(Box::new(Edit::of(&app.session.doc, l, true, 0)));
    }
    if can && !list.removed.is_empty() {
        let back = ui_kit::icon_label_button(ui, tr!("ui.cam.machlib_bring_back"), "undo", true, false);
        let items: Vec<ui_kit::Item> =
            list.removed.iter().map(|(id, name)| ui_kit::Item::action(id, machine_shown_name(id, name), "cam_machine")).collect();
        if let Some(item) = ui_kit::Menu::button_items(&back, &items) {
            restore(app, ui.ctx(), f, folder, &item.id, Value::Null);
        }
    }
    let choose = ui_kit::icon_label_button(ui, tr!("ui.cam.machlib_choose"), "folder", true, false);
    if choose.backing_on_hover_text(if folder.is_empty() { tr!("ui.cam.machlib_no_folder") } else { folder }).clicked() {
        let folder = folder.to_string();
        app.pick_folder(&folder, |app, path| {
            if let Some(path) = path {
                app.preferences.cam_machine_library = path;
            }
        });
    }
    !close
}

/// Does what a machine's menu, or a press on it, asked for.
fn picked(app: &mut SolveApp, ctx: &egui::Context, f: &mut MachinesForm, folder: &str, (i, l): (usize, &Listed), item: &str) {
    (f.note, f.undo, f.remove_ask) = (None, None, None);
    match item {
        "edit" => f.edit = Some(Box::new(Edit::of(&app.session.doc, l, false, i))),
        "copy" => f.edit = Some(Box::new(Edit::of(&app.session.doc, l, true, i))),
        "proved" => {
            let said = prove(app, ctx, folder, &l.machine.id, true, &engine::hash_of(l));
            f.note = Some(said.map(|()| tr!("ui.cam.machlib_proved_said", name = called(l))));
        }
        "remove" => f.remove_ask = Some(l.machine.id.clone()),
        _ => {}
    }
}

fn prove(app: &mut SolveApp, ctx: &egui::Context, folder: &str, id: &str, proved: bool, was: &str) -> Result<(), String> {
    run(app, "cam.machines.prove", json!({ "folder": folder, "id": id, "proved": proved, "was": was }))?;
    shelf::took(app, ctx);
    Ok(())
}

fn remove(app: &mut SolveApp, ctx: &egui::Context, f: &mut MachinesForm, folder: &str, l: &Listed) {
    match run(app, "cam.machines.remove", json!({ "folder": folder, "id": l.machine.id, "was": engine::hash_of(l) })) {
        Ok(answer) => {
            let name = called(l).to_string();
            f.note = Some(Ok(tr!("ui.cam.machlib_removed", name = name.as_str())));
            f.undo = Some((l.machine.id.clone(), name, answer["entry"].clone()));
            shelf::took(app, ctx);
        }
        Err(why) => f.note = Some(Err(why)),
    }
}

/// What a press in the edit form came to.
enum After {
    Stays,
    Closed,
    /// Saved, under this id.
    Saved(String),
}

fn heading(ui: &mut egui::Ui, text: &str, id: &str) {
    ui_kit::text(ui, text, ui_kit::Text::Heading(id));
}

/// The rows of a machine being added or changed.
fn edit_rows(app: &mut SolveApp, ui: &mut egui::Ui, folder: &str, f: &mut MachinesForm, e: &mut Edit) -> After {
    let list = list(app);
    head(ui, e, &list);
    if e.is_new() {
        let names: Vec<&str> = list.machines.iter().map(called).collect();
        let mut from = e.from;
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_from_tip"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam.machlib_from"), "cam_machlib_from", &mut from, &names);
        });
        if from != e.from
            && let Some(l) = list.machines.get(from)
        {
            e.start_from(&app.session.doc, l, from);
        }
    }
    ui_kit::text_row(ui, tr!("ui.cam.machlib_name"), &mut e.name, tr!("ui.cam.machlib_name_hint"));

    heading(ui, tr!("ui.cam.machlib_control_heading"), "cam_machlib_control");
    let posts = posts();
    let names: Vec<&str> = posts.iter().map(|(_, name)| name.as_str()).collect();
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_control_tip"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.machlib_control"), "cam_machlib_control", &mut e.post, &names);
    });
    proved_rows(app, ui, folder, e, &list, &posts);

    heading(ui, tr!("ui.cam.machlib_size_heading"), "cam_machlib_size");
    if let Some(travel) = &mut e.travel {
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_travel_tip"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam.machlib_travel"), &["X", "Y", "Z"], |ui, i| length_box(ui, "travel", travel, i));
        });
    }
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_top_rpm_tip"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam.machlib_top_rpm"), &[tr!("ui.cam_op_unit_rpm")], |ui, _| {
            ui_kit::expr_row_positive(ui, tr!("ui.cam.machlib_top_rpm"), &mut e.rpm.text);
        });
    });
    let inch = length_input::unit(&app.session.doc) == "in";
    let minute = if inch { tr!("ui.cam_op_unit_ipm") } else { tr!("ui.cam_op_unit_mm_min") };
    let feeds = [
        (tr!("ui.cam.machlib_feed"), tr!("ui.cam.machlib_feed_tip"), &mut e.feed),
        (tr!("ui.cam.machlib_rapid"), tr!("ui.cam.machlib_rapid_tip"), &mut e.rapid),
    ];
    for (label, tip, typed) in feeds {
        ui_kit::with_row_label_tooltip(ui, tip, |ui| {
            ui_kit::boxes_row(ui, label, &[minute], |ui, _| {
                ui_kit::expr_row_positive(ui, label, &mut typed.text);
            });
        });
    }

    heading(ui, tr!("ui.cam.machlib_table_heading"), "cam_machlib_table");
    if let Some(table) = &mut e.table {
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_table_tip"), |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam.machlib_table"), &["X", "Y"], |ui, i| length_box(ui, "table", table, i));
        });
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_below_tip"), |ui| {
            if let Some(below) = table.get_mut(2) {
                ui_kit::expr_row_positive(ui, tr!("ui.cam.machlib_below"), &mut below.text);
            }
        });
    }
    let on = e.setter.unwrap_or(false);
    if ui_kit::checkbox_row_with_help(ui, "cam_machlib_setter", tr!("ui.cam.machlib_setter"), on, tr!("ui.cam.machlib_setter_tip")) {
        e.setter = Some(!on);
    }

    heading(ui, tr!("ui.cam.machlib_tools_heading"), "cam_machlib_tools");
    tool_library_rows(app, ui, f, e);
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_proshop_tip"), |ui| {
        ui_kit::text_row(ui, tr!("ui.cam.machlib_proshop"), &mut e.proshop, tr!("ui.cam.machlib_proshop_hint"));
    });
    match &e.note {
        Some(Ok(said)) => {
            ui_kit::text(ui, said, ui_kit::Text::Note("cam_machlib_note"));
        }
        Some(Err(why)) => {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_machlib_note_error"));
        }
        None => {}
    }
    if e.unread {
        match e.machine(&app.session.doc) {
            Ok(_) => e.unread = false,
            Err(why) => {
                ui_kit::text(ui, &why, ui_kit::Text::Error("cam_machlib_unread"));
            }
        }
    }
    // A setup can ask for a machine where no folder is picked: said where the save would be.
    let can = !folder.is_empty() && !list.newer;
    if !can {
        let why = if list.newer { tr!("ui.cam.machlib_newer_file") } else { tr!("ui.cam.machlib_no_folder_save") };
        ui_kit::status_line(ui, why, ui_kit::StatusTone::Warning);
    }
    let (saves, cancels) = manufacture_window::in_the_strip(ui, |ui| {
        let save = ui_kit::icon_label_action(ui, tr!("ui.cam.fixlib_save"), Some("save"), can, true).clicked();
        (save, ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_cancel"), "close", true, false).clicked())
    });
    if saves {
        e.note = None;
        match e.machine(&app.session.doc) {
            Err(_) => e.unread = true,
            Ok(machine) => match save(app, folder, e, machine) {
                Ok(id) => return After::Saved(id),
                Err(why) => e.note = Some(Err(why)),
            },
        }
    }
    if cancels {
        return After::Closed;
    }
    After::Stays
}

fn length_box(ui: &mut egui::Ui, what: &str, boxes: &mut [Typed; 3], i: usize) {
    if let Some(typed) = boxes.get_mut(i) {
        let name = ["x", "y", "z"].get(i).copied().unwrap_or_default();
        ui_kit::expr_row_positive(ui, &format!("cam_machlib_{what}_{name}"), &mut typed.text);
    }
}

/// The picture and what the form makes.
fn head(ui: &mut egui::Ui, e: &Edit, list: &ShopList) {
    let t = Tokens::get();
    let turns = list.machines.get(e.from).is_some_and(|l| !turning(&l.machine).is_empty());
    ui.horizontal(|ui| {
        let (at, _) = ui.allocate_exact_size(egui::vec2(72.0, 60.0), egui::Sense::hover());
        if turns {
            art::mill_that_turns(ui.painter(), at)
        } else {
            art::mill(ui.painter(), at)
        }
        ui.add_space(t.space_8);
        let said = if e.is_new() { tr!("ui.cam.machine_add") } else { e.entry.name.as_str() };
        ui_kit::text(ui, said, ui_kit::Text::Heading("cam_machlib_head"));
    });
}

/// Whether the post is proved on the machine, and the button that says so.
fn proved_rows(app: &mut SolveApp, ui: &mut egui::Ui, folder: &str, e: &mut Edit, list: &ShopList, posts: &[(String, String)]) {
    let saved = list.machines.iter().find(|l| !e.is_new() && l.machine.id == e.entry.id);
    let same_post = saved.is_some_and(|l| posts.get(e.post).is_some_and(|(post, _)| *post == l.machine.post));
    let proved = saved.and_then(|l| l.entry.as_ref()).and_then(|x| x.proved.as_ref()).filter(|_| same_post);
    let not_proved = !same_post || saved.is_none_or(unproved);
    let mut say = None;
    if not_proved {
        ui_kit::status_line(ui, tr!("ui.cam.machlib_unproved"), ui_kit::StatusTone::Warning);
        // A machine not saved as it stands here has no program to have run yet.
        if same_post
            && ui_kit::icon_label_button(ui, tr!("ui.cam.machlib_proved"), "finish", !folder.is_empty(), false)
                .backing_on_hover_text(tr!("ui.cam.machlib_proved_tip"))
                .clicked()
        {
            say = Some(true);
        }
    } else if let Some(p) = proved {
        ui_kit::status_line(ui, &tr!("ui.cam.machlib_proved_on", day = p.on.as_str()), ui_kit::StatusTone::Dim);
        if ui_kit::icon_label_button(ui, tr!("ui.cam.machlib_not_proved"), "undo", !folder.is_empty(), false).clicked() {
            say = Some(false);
        }
    }
    let Some(say) = say else { return };
    let was = e.was.clone().unwrap_or_default();
    match prove(app, ui.ctx(), folder, &e.entry.id, say, &was) {
        // The rows keep what is typed; only the saved machine they are of is another one now.
        Ok(()) => {
            if let Some(l) = self::list(app).machines.iter().find(|l| l.machine.id == e.entry.id) {
                (e.was, e.note) = (Some(engine::hash_of(l)), None);
            }
        }
        Err(why) => e.note = Some(Err(why)),
    }
}

/// The machine's tool library, or a new one made here without leaving the form.
fn tool_library_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut MachinesForm, e: &mut Edit) {
    let from = tool_shelf::place(app, ui.ctx());
    if let Some(read) = tool_shelf::last(ui.ctx(), &from) {
        f.libraries = read.libraries.iter().filter(|l| !l.job).map(|l| l.link.clone()).collect();
    } else if f.libraries.is_empty() && !from.folder.is_empty() && !std::mem::replace(&mut f.libraries_asked, true) {
        tool_shelf::start(ui.ctx(), from.clone(), false);
    }
    let mut names: Vec<String> = f.libraries.clone();
    for more in f.library_made.iter().chain(&e.library) {
        if !names.contains(more) {
            names.push(more.clone());
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    let can_make = !from.folder.is_empty();
    let mut options = vec![tr!("ui.cam.machlib_no_library")];
    options.extend(names.iter().map(String::as_str));
    if can_make {
        options.push(tr!("ui.cam.machlib_new_library"));
    }
    let mut pick = e.library.as_ref().and_then(|l| names.iter().position(|n| n == l)).map_or(0, |i| i + 1);
    let was = pick;
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.machlib_library_tip"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.machlib_library"), "cam_machlib_library", &mut pick, &options);
    });
    if pick != was {
        match pick.checked_sub(1) {
            None => (e.library, e.new_library) = (None, None),
            Some(i) => match names.get(i) {
                Some(name) => (e.library, e.new_library) = (Some(name.clone()), None),
                None => e.new_library = Some(e.name.trim().to_string()),
            },
        }
    }
    let Some(name) = &mut e.new_library else { return };
    ui_kit::text_row(ui, tr!("ui.cam.machlib_new_library_name"), name, tr!("ui.cam.machlib_new_library_hint"));
    let typed = name.trim().to_string();
    let mut answer = None;
    ui.horizontal(|ui| {
        if ui_kit::icon_label_button(ui, tr!("ui.cam.machlib_make_library"), "plus", !typed.is_empty(), false).clicked() {
            answer = Some(true);
        }
        if ui_kit::icon_label_action(ui, tr!("ui.cam.fixlib_cancel"), None, true, false).clicked() {
            answer = Some(false);
        }
    });
    match answer {
        Some(true) => match run(app, "cam.tools.library_new", json!({ "folder": from.folder, "name": typed })) {
            Ok(_) => {
                e.note = Some(Ok(tr!("ui.cam.machlib_library_made", name = typed.as_str())));
                (e.library, e.new_library, f.library_made) = (Some(typed.clone()), None, Some(typed));
                // The Tools panel and the toolpath forms have it from now on.
                tool_shelf::start(ui.ctx(), from, false);
            }
            Err(why) => e.note = Some(Err(why)),
        },
        Some(false) => e.new_library = None,
        None => {}
    }
}

fn save(app: &mut SolveApp, folder: &str, e: &Edit, machine: Entry) -> Result<String, String> {
    let machine = serde_json::to_value(machine).map_err(|x| x.to_string())?;
    let answer = run(app, "cam.machines.save", json!({ "folder": folder, "machine": machine, "was": e.was }))?;
    Ok(answer["machine"].as_str().unwrap_or_default().to_string())
}

#[cfg(test)]
#[path = "manufacture_machine_library_tests.rs"]
mod tests;
