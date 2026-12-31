//! A setup's saved NC programs in the Manufacture panel:
//! each has a row under the setup's toolpaths that says when it was
//! posted and whether anything was changed since, a right-click menu, and a form with its name,
//! number, machine, folder and toolpaths. The form opens at a setup's first post; after that Post
//! writes the program again with the same choices, and a double-click opens the form.

use egui::{FontId, Rect, Sense, pos2, vec2};
use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_nc_program::{ProgramRow, ProgramState, first_program, program_rows};
use solidcraft_engine::doc::manufacture_program::NcProgram;
use solidcraft_theme::Tokens;

use crate::manufacture_window::RowAction;
use crate::{SolveApp, manufacture_post_as as post_as, manufacture_rows as rows, tr, ui_kit};

/// The room a row's mark takes at its end, points.
const MARKS: f32 = 24.0;

/// How far a program's row starts from its setup's, points: as far as its toolpaths' rows.
fn indent() -> f32 {
    ui_kit::row_height() * 2.0
}

/// The design's saved program `id`.
pub(crate) fn find<'a>(app: &'a SolveApp, id: &str) -> Option<&'a NcProgram> {
    app.session.doc.manufacture.nc_programs.iter().find(|p| p.id == id)
}

/// The program Post writes for `setup`: the `picked` one when it is the setup's, else the first not
/// posted yet, else the first that was changed, else its first. `None` when the setup was never posted.
pub(crate) fn to_post(app: &SolveApp, setup: &str, picked: Option<&str>) -> Option<String> {
    let its = || app.session.doc.manufacture.nc_programs.iter().filter(|p| p.setup == setup);
    if let Some(p) = its().find(|p| Some(p.id.as_str()) == picked) {
        return Some(p.id.clone());
    }
    let rows = program_rows(&app.session);
    let is = |id: &str, state: ProgramState| rows.iter().any(|r| r.id == id && r.state == state);
    [ProgramState::NotPosted, ProgramState::Changed]
        .into_iter()
        .find_map(|state| its().find(|p| is(&p.id, state)))
        .or_else(|| its().next())
        .map(|p| p.id.clone())
}

/// The form Post opens in place of posting, and what it says: `setup`'s first post asks how, and a
/// program with no machine to post for asks for one, where it is picked. With no program `picked`,
/// one that is as it was posted, or has no toolpath left, is not written while toolpaths of the
/// setup are in none: its form says which, to tick them there.
pub(crate) fn first_asked(app: &SolveApp, setup: &str, program: Option<&str>, picked: Option<&str>) -> Option<(ProgramForm, Option<String>)> {
    let Some(program) = program else { return Some((ProgramForm::first(app, setup), None)) };
    let form = ProgramForm::edit(app, program)?;
    let left = || {
        let asked_for = picked == Some(program);
        let as_posted =
            || program_rows(&app.session).iter().any(|r| r.id == program && matches!(r.state, ProgramState::Posted | ProgramState::NotChecked));
        let left = if asked_for { Vec::new() } else { in_no_program(app, setup) };
        let empty = || !app.session.doc.manufacture.setup(&form.setup).is_some_and(|s| s.operations.iter().any(|o| !form.left.contains(&o.id)));
        (!left.is_empty() && (empty() || as_posted())).then(|| tr!("ui.cam.nc.in_none", names = &left.join(", ")).to_string())
    };
    let why = form.no_machine(app).or_else(left)?;
    Some((form, Some(why)))
}

/// What was asked on a program's row.
#[derive(Default)]
pub(crate) struct Asked {
    /// The row was clicked: it is picked.
    pub picked: Option<String>,
    pub action: Option<RowAction>,
}

/// The rows of `setup`'s programs, of all the design's `programs`, under its toolpaths. Then the
/// toolpaths that go in none of them, by name.
pub(crate) fn show_rows(app: &mut SolveApp, ui: &mut egui::Ui, programs: &[ProgramRow], setup: &str, picked: Option<&str>) -> Asked {
    let mut asked = Asked::default();
    if !app.session.doc.manufacture.nc_programs.iter().any(|p| p.setup == setup) {
        return asked;
    }
    for row in programs {
        let Some(program) = find(app, &row.id).filter(|p| p.setup == setup).cloned() else { continue };
        let drawn = show_row(app, ui, row, &program, picked == Some(row.id.as_str()));
        if drawn.clicked() || drawn.secondary_clicked() {
            asked.picked = Some(row.id.clone());
        }
        if drawn.double_clicked() {
            asked.action = Some(RowAction::EditProgram(row.id.clone()));
        }
        if ui_kit::Menu::context_active(&drawn)
            && let Some(item) = ui_kit::Menu::context_items(&drawn, &menu(app, &program))
        {
            asked.action = action(&item.id, &program);
        }
    }
    let left = in_no_program(app, setup);
    if !left.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(indent());
            ui_kit::status_line(ui, &tr!("ui.cam.nc.in_none", names = &left.join(", ")), ui_kit::StatusTone::Warning);
        });
    }
    asked
}

/// The names of `setup`'s toolpaths that none of its programs has: one made after they were split
/// is posted by nothing until it is ticked.
pub(crate) fn in_no_program(app: &SolveApp, setup: &str) -> Vec<String> {
    let m = &app.session.doc.manufacture;
    let taken = |id: &str| m.nc_programs.iter().any(|p| p.setup == setup && p.takes(id));
    m.setup(setup).into_iter().flat_map(|s| &s.operations).filter(|o| !o.suppressed && !taken(&o.id)).map(|o| o.name.clone()).collect()
}

/// The name on `row`: the file as it was posted, or as it will be.
fn shown_name(app: &SolveApp, row: &ProgramRow, program: &NcProgram) -> String {
    if let Some(file) = program.last_post.as_ref().and_then(|l| l.files.first()) {
        return file.rsplit(['/', '\\']).next().unwrap_or(file).to_string();
    }
    match &row.name {
        Some(name) => format!("{name}.{}", crate::manufacture_actions::ext_of(app, program)),
        None => tr!("ui.cam.nc.unnamed").to_string(),
    }
}

/// The words under a program's name, and whether they are said in the warning color.
pub(crate) fn state_words(row: &ProgramRow, program: &NcProgram) -> (String, bool) {
    let number = |n: u32| format!("O{n:05}");
    let Some(last) = &program.last_post else {
        return (format!("{} · {}", number(row.number), tr!("ui.cam.nc.not_posted")), false);
    };
    let at = crate::revision_dialog::local_time_words(&last.at).unwrap_or_default();
    if row.state == ProgramState::Changed {
        (format!("{} · {}", number(last.number), tr!("ui.cam.nc.changed")), true)
    } else if row.files_away {
        (format!("{} · {}", number(last.number), tr!("ui.cam.since.files_away")), false)
    } else if row.state == ProgramState::NotChecked && last.from.is_empty() {
        (format!("{} · {}", number(last.number), tr!("ui.cam.since.not_checked")), false)
    } else {
        (format!("{} · {}", number(last.number), tr!("ui.cam.nc.posted_at", time = &at)), false)
    }
}

fn show_row(app: &SolveApp, ui: &mut egui::Ui, row: &ProgramRow, program: &NcProgram, picked: bool) -> egui::Response {
    let t = Tokens::get();
    let side = ui_kit::row_height();
    let high = ui_kit::row_height() * 1.5;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("cam_nc", &row.id)), Sense::click());
    if picked {
        rows::fill(ui, rect, t.selected_bg, true);
    } else if ui.rect_contains_pointer(rect) {
        rows::fill(ui, rect, t.hover, false);
    }
    let picture = side * 1.05;
    let left = rect.left() + indent();
    let at = Rect::from_min_size(pos2(left, rect.center().y - picture / 2.0), vec2(picture, picture));
    crate::icons::paint_icon(ui.painter(), at, "cam_program", 1.0);
    let (ink, soft) = if picked { (t.selected_ink, t.selected_ink) } else { (t.form_ink, t.form_dim) };
    // At its end, where a toolpath has its marks: how many red lines it was posted with, else
    // whether its file is what the design makes now.
    let right = rect.right() - MARKS;
    let alerts = program.last_post.as_ref().map_or(0, |l| l.alerts.len());
    let mark = pos2(rect.right() - side * 0.42, rect.center().y);
    if alerts > 0 {
        let pill = rows::pill(ui, pos2(rect.right(), rect.center().y), alerts, t.error);
        let said = tr!("ui.cam.nc.posted_with", count = &alerts.to_string());
        let button = ui.interact(pill, ui.scope_id().with(("cam_nc_alerts", &row.id)), Sense::click()).on_hover_text(said);
        crate::scenario::publish_target(&format!("cam:nc-alerts:{}", row.id), pill);
        if button.clicked() {
            crate::manufacture_warnings::open(app, ui.ctx(), crate::manufacture_warnings::Of::Program(row.id.clone()));
        }
    } else if row.state == ProgramState::Posted {
        // Gray: it is posted, which says nothing of what a check would find.
        let s = side * 0.16;
        let line = [mark + vec2(-s, 0.0), mark + vec2(-s * 0.25, s * 0.8), mark + vec2(s * 1.1, -s * 0.8)];
        ui.painter().add(egui::Shape::line(line.to_vec(), egui::Stroke::new(1.6, soft)));
    } else if row.state == ProgramState::Changed {
        crate::manufacture_out_of_date::mark(ui.painter(), mark, side * 0.48, t.warning);
    } else {
        ui.painter().circle_stroke(mark, side * 0.13, egui::Stroke::new(1.2, soft));
    }
    let start = at.right() + t.space_8;
    let room = right - t.space_4 - start;
    let full = shown_name(app, row, program);
    let name = rows::words(ui, &full, ui_kit::type_face::semibold(t.font_label), ink, room);
    let (words, orange) = state_words(row, program);
    let detail = rows::words(ui, &words, FontId::proportional(t.font_small), if orange { t.warning } else { soft }, room);
    let top = rect.center().y - (name.size().y + detail.size().y) / 2.0;
    ui.painter().galley(pos2(start, top + name.size().y), detail, soft);
    ui.painter().galley(pos2(start, top), name, ink);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, format!("{full} · {words}")));
    crate::scenario::publish_target(&format!("cam:nc:{}", row.id), Rect::from_min_max(at.min, pos2(right, rect.bottom())));
    let since: String = crate::manufacture_out_of_date::words(row).iter().map(|w| format!("\n{w}")).collect();
    response.on_hover_text(format!("{full}\n{words}{since}"))
}

/// The tries a program is posted as by its menu, one at a time.
const TRIES: std::ops::Range<usize> = 1..6;

/// A program's right-click menu.
fn menu(app: &SolveApp, program: &NcProgram) -> Vec<ui_kit::Item> {
    use ui_kit::Item;
    let ready = crate::manufacture_actions::can_post(app, &program.setup);
    let folder = can_have_tries(app, program);
    let last = program.last_post.as_ref();
    let names = post_as::names();
    let tries: Vec<Item> = TRIES.map(|i| Item::action(post_as::CHOICES[i], names[i], "cam_post").on(ready && folder)).collect();
    vec![
        Item::action("nc_post", tr!("manufacture.output.post"), "cam_post").on(ready),
        Item::submenu("nc_try", tr!("ui.cam.nc.post_try"), "cam_post", tries),
        Item::action("proven", tr!("ui.cam.nc.proven"), "shield").on(ready && folder),
        Item::action("next_revision", tr!("ui.cam.nc.next_revision"), "cam_op_number").on(ready && folder),
        Item::sep(),
        Item::action("nc_edit", tr!("ui.cam.edit"), "edit"),
        Item::action("nc_copy", tr!("ui.cam.nc.copy"), "copy"),
        Item::action("nc_folder", tr!("ui.cam.nc.open_folder"), "folder").on(last.is_some() && app.services.show_in_folder.is_some()),
        Item::action("nc_delete", tr!("ui.cam.delete"), "delete"),
    ]
}

/// Whether a try, a proven program or a new revision can be posted: they are named by what is in
/// the folder.
fn can_have_tries(app: &SolveApp, program: &NcProgram) -> bool {
    app.session.cam_job.sheet_folder.is_some() || program.folder.is_some()
}

/// What item `id` of [`menu`] asks for.
fn action(id: &str, program: &NcProgram) -> Option<RowAction> {
    let p = || program.id.clone();
    Some(match id {
        "nc_post" => RowAction::PostProgram { program: p(), post_as: None },
        "nc_edit" => RowAction::EditProgram(p()),
        "nc_copy" => RowAction::Run("cam.program.copy", json!({ "program": program.id })),
        "nc_folder" => RowAction::ShowFile(program.last_post.as_ref()?.files.first()?.clone()),
        "nc_delete" => RowAction::Run("cam.program.delete", json!({ "program": program.id })),
        _ => RowAction::PostProgram { program: p(), post_as: Some(post_as::CHOICES.into_iter().find(|c| *c == id)?) },
    })
}

/// Shows file `path` in its folder.
pub(crate) fn show_file(app: &SolveApp, path: &str) {
    if let Some(show) = &app.services.show_in_folder {
        show(path);
    }
}

/// Under the list, for the picked program or the one just posted: what its file lacks, said in red
/// without a press, then its folder and setup sheet.
pub(crate) fn detail(app: &SolveApp, ui: &mut egui::Ui, id: &str) {
    let Some(last) = find(app, id).and_then(|p| p.last_post.clone()) else { return };
    for (k, name) in last.left_out.iter().enumerate() {
        ui_kit::text(ui, &tr!("ui.cam.nc.left_out", name = name), ui_kit::Text::Report(&format!("cam_nc_left_out_{k}"), true));
    }
    if last.unchecked {
        ui_kit::text(ui, tr!("ui.cam.nc.unchecked"), ui_kit::Text::Report("cam_nc_unchecked", true));
    }
    let (program, sheet) = (last.files.first().cloned(), last.files.last().filter(|_| last.files.len() > 1).cloned());
    let mut refused = None;
    ui.horizontal_wrapped(|ui| {
        let mut button = |words: &str, icon: &str, target: &str, path: Option<&String>, can: bool| {
            let Some(path) = path else { return false };
            let button = ui_kit::icon_label_button(ui, words, icon, can, false).on_hover_text(path);
            crate::scenario::publish_target(target, button.rect);
            button.clicked()
        };
        let shows = app.services.show_in_folder.is_some();
        let folder = button(tr!("ui.cam.nc.open_folder"), "folder", "cam:nc-folder", program.as_ref(), shows);
        let opened = button(tr!("ui.cam.nc.open_sheet"), "list", "cam:nc-sheet", sheet.as_ref(), app.services.open_path.is_some());
        if let Some(path) = program.filter(|_| folder) {
            show_file(app, &path);
        }
        if let (Some(path), Some(open)) = (sheet.filter(|_| opened), &app.services.open_path) {
            refused = open(&path).err();
        }
    });
    let id = egui::Id::unique("sc_cam_nc_refused");
    if refused.is_some() {
        ui.data_mut(|d| d.insert_temp(id, refused));
    }
    if let Some(why) = ui.data(|d| d.get_temp::<Option<String>>(id)).flatten() {
        ui_kit::text(ui, &why, ui_kit::Text::Error("cam_nc_refused"));
    }
}

/// A program being made at a setup's first post, or changed. Its boxes start with what it posts
/// under now; one left as it was follows the setup and the
/// shop's standard.
#[derive(Clone, Debug)]
pub struct ProgramForm {
    pub setup: String,
    /// The program being changed; `None` for the setup's first.
    pub editing: Option<String>,
    pub name: String,
    pub number: String,
    /// The machine picked; `None` for the setup's.
    pub machine: Option<String>,
    pub folder: String,
    /// The toolpaths that are not in it, by id.
    pub left: Vec<String>,
    post_as: usize,
    /// The name, number and folder the standard gives, as the boxes show them.
    standard: [String; 3],
}

impl ProgramForm {
    /// The form for `setup`'s first program.
    #[must_use]
    pub fn first(app: &SolveApp, setup: &str) -> Self {
        let standard = standard(app, setup, &first_program(&app.session, setup));
        let [name, number, folder] = standard.clone();
        ProgramForm { setup: setup.into(), editing: None, name, number, machine: None, folder, left: Vec::new(), post_as: 0, standard }
    }

    /// The form for the saved program `id`; `None` when there is none.
    #[must_use]
    pub fn edit(app: &SolveApp, id: &str) -> Option<Self> {
        let p = find(app, id)?.clone();
        let rows = program_rows(&app.session);
        let [name, number, folder] = standard(app, &p.setup, rows.iter().find(|r| r.id == id)?);
        // A box that was typed in has no standard to go back to but an empty one.
        let own = |typed: bool, shown: &String| if typed { String::new() } else { shown.clone() };
        let standard = [own(p.name.is_some(), &name), own(p.number.is_some(), &number), own(p.folder.is_some(), &folder)];
        let setup = app.session.doc.manufacture.setup(&p.setup)?;
        let left = setup.operations.iter().filter(|o| !p.takes(&o.id)).map(|o| o.id.clone()).collect();
        let picked = post_as::choice(&app.manufacture_actions.post_as, id);
        let post_as = post_as::CHOICES.iter().position(|c| *c == picked).unwrap_or_default();
        Some(ProgramForm { setup: p.setup, editing: Some(p.id), name, number, machine: p.machine, folder, left, post_as, standard })
    }

    /// The program number typed: 0 when the box is as the standard fills it, `Err` with what is
    /// typed when that is no number.
    fn number(&self) -> Result<u32, String> {
        let typed = self.number.trim();
        if typed.is_empty() || typed == self.standard[1] {
            return Ok(0);
        }
        typed.trim_start_matches(['O', 'o']).parse().map_err(|_| typed.to_string())
    }

    /// What to say while the number typed is another setup's; Post goes through all the same.
    fn number_taken(&self, app: &SolveApp) -> Option<String> {
        let number = self.number().ok().filter(|n| *n > 0)?;
        solidcraft_engine::cmd::manufacture_nc_program::number_taken(&app.session, &self.setup, self.editing.as_deref(), number)
    }

    /// What to say when there is no machine to post for, in the form or in its setup.
    fn no_machine(&self, app: &SolveApp) -> Option<String> {
        let setups = app.session.doc.manufacture.setup(&self.setup).and_then(|s| s.machine.as_ref());
        self.machine.as_ref().filter(|m| !m.is_empty()).or(setups).is_none().then(|| tr!("ui.cam.nc.pick_machine").to_string())
    }

    /// The command that saves the form and its parameters, or why it can't.
    fn save(&self, app: &SolveApp) -> Result<(&'static str, Value), String> {
        let [name, _, folder] = &self.standard;
        // As the box shows it is left to the standard: an empty text, or 0.
        let own = |typed: &str, standard: &str| if typed.trim() == standard { String::new() } else { typed.trim().to_string() };
        let number = self.number().map_err(|typed| tr!("ui.cam_op_bad_value", field = tr!("ui.cam.nc.number"), reason = &typed).to_string())?;
        let setup = app.session.doc.manufacture.setup(&self.setup).ok_or_else(|| tr!("ui.cam.no_setup").to_string())?;
        let ops: Vec<&str> = setup.operations.iter().map(|o| o.id.as_str()).filter(|o| !self.left.iter().any(|l| l == o)).collect();
        let mut p = json!({
            "name": own(&self.name, name), "number": number, "folder": own(&self.folder, folder),
            "machine": self.machine.clone().unwrap_or_default(), "operations": ops,
        });
        Ok(match &self.editing {
            Some(id) => {
                p["program"] = json!(id);
                ("cam.program.update", p)
            }
            None => {
                p["setup"] = json!(self.setup);
                ("cam.program.create", p)
            }
        })
    }
}

/// The name, number and folder of `row`, a program of `setup`. With no part or op number to name it
/// by it goes by its setup's name, which is also the file name offered when it is posted.
fn standard(app: &SolveApp, setup: &str, row: &ProgramRow) -> [String; 3] {
    let by_setup = || app.session.doc.manufacture.setup(setup).map(|s| s.name.clone()).unwrap_or_default();
    [row.name.clone().unwrap_or_else(by_setup), format!("O{:05}", row.number), row.folder.clone().unwrap_or_default()]
}

/// The form as it is saved: what to run, and what to post it as once that is done (`None`: Save).
pub(crate) struct Pressed {
    pub run: (&'static str, Value),
    /// The choice the form has now, by its place in [`post_as::CHOICES`].
    pub post_as: usize,
    pub post: bool,
}

/// A text box with `tip` over its label.
fn typed(ui: &mut egui::Ui, tip: &str, label: &str, text: &mut String, hint: &str) {
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::text_row(ui, label, text, hint));
}

/// Draws the form; `false` once it is cancelled.
pub(crate) fn show_form(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    program: &Value,
    f: &mut ProgramForm,
    pressed: &mut Option<Pressed>,
    error: &mut Option<String>,
) -> bool {
    typed(ui, tr!("ui.cam.nc.name_tip"), tr!("ui.cam.name"), &mut f.name, tr!("ui.cam.nc.name_hint"));
    typed(ui, tr!("ui.cam.nc.number_tip"), tr!("ui.cam.nc.number"), &mut f.number, "");
    let m = &app.session.doc.manufacture;
    let of_setup = m.setup(&f.setup).and_then(|s| s.machine.clone());
    let mut machines: Vec<(String, String)> = m.machines.iter().map(|x| (x.id.clone(), x.name.clone())).collect();
    if of_setup.is_none() {
        machines.insert(0, (String::new(), tr!("ui.cam.machine_none").to_string()));
    }
    let now = f.machine.clone().or_else(|| of_setup.clone()).unwrap_or_default();
    let mut at = machines.iter().position(|(id, _)| *id == now).unwrap_or_default();
    let words: Vec<&str> = machines.iter().map(|(_, name)| name.as_str()).collect();
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.nc.machine_tip"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam.machine"), "cam_nc_machine", &mut at, &words)
    });
    f.machine = machines.get(at).map(|(id, _)| id.clone()).filter(|id| !id.is_empty() && Some(id) != of_setup.as_ref());
    let tries = app.session.cam_job.sheet_folder.is_some() || !f.folder.trim().is_empty();
    if tries {
        let tip = tr!("manufacture.post_as.tip");
        ui_kit::with_row_label_tooltip(ui, tip, |ui| {
            ui_kit::choice_row(ui, tr!("manufacture.post_as.label"), "cam_nc_post_as", &mut f.post_as, &post_as::names())
        });
    } else {
        f.post_as = 0;
    }
    typed(ui, tr!("ui.cam.nc.folder_tip"), tr!("ui.cam.nc.folder"), &mut f.folder, tr!("ui.cam.nc.folder_hint"));
    if app.services.pick_folder.is_some() && ui_kit::action_row(ui, "cam_nc_browse", tr!("ui.cam.nc.browse")) {
        let was = f.folder.clone();
        // The form is not in the window while it is drawn: it takes the folder up at its next look.
        app.pick_folder(&was, |app, path| app.manufacture_actions.folder_picked = path);
    }
    if let Some(path) = app.manufacture_actions.folder_picked.take() {
        f.folder = path;
    }
    let setups = program["setups"].as_array().into_iter().flatten();
    let ops: Vec<&Value> = setups.filter(|s| s["id"] == f.setup.as_str()).flat_map(|s| s["operations"].as_array().into_iter().flatten()).collect();
    ui_kit::section(ui, "cam_nc_toolpaths", tr!("ui.cam.nc.toolpaths"), true, |ui| {
        for op in &ops {
            let (Some(id), Some(name)) = (op["id"].as_str(), op["name"].as_str()) else { continue };
            let mut on = !f.left.iter().any(|l| l == id);
            let was = on;
            let row = ui_kit::checkbox_icon(ui, name, crate::manufacture_window::operation_icon(op), &mut on);
            crate::scenario::publish_target(&format!("cam:nc-tick:{id}"), row.rect);
            if was && !on {
                f.left.push(id.to_string());
            } else if !was && on {
                f.left.retain(|l| l != id);
            }
        }
    });
    // Over the buttons, so the boxes keep their place as it comes and goes.
    if let Some(taken) = f.number_taken(app) {
        ui_kit::text(ui, &taken, ui_kit::Text::Report("cam_nc_number_taken", true));
    }
    crate::manufacture_actions::found_line(app, ui, &f.setup);
    let ready = crate::manufacture_actions::can_post(app, &f.setup);
    let mut run = None;
    let (open, post) =
        crate::manufacture_window::form_buttons_first(ui, (tr!("manufacture.output.post"), "cam_post", ready), || f.save(app), &mut run, error);
    if let Some(why) = f.no_machine(app).filter(|_| post) {
        *error = Some(why);
    } else if let Some(run) = run {
        *pressed = Some(Pressed { run, post_as: f.post_as, post });
    }
    open
}

#[cfg(test)]
#[path = "manufacture_nc_program_tests.rs"]
mod tests;
