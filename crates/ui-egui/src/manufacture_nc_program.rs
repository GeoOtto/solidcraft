//! A setup's saved NC programs in the Manufacture panel:
//! each has a row under the setup's toolpaths that says when it was
//! posted and whether anything was changed since, a right-click menu, and a form with its name,
//! number, machine, folder and toolpaths. The form opens at a setup's first post; after that Post
//! writes the program again with the same choices, and a double-click opens the form.

use egui::{FontId, Rect, Sense, pos2, vec2};
use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_nc_program::{ProgramRow, ProgramState, first_program, program_rows};
use solidcraft_engine::cmd::manufacture_try_files::{before, try_letter};
use solidcraft_engine::doc::manufacture_program::{NcProgram, PostTo};
use solidcraft_theme::Tokens;

use crate::manufacture_window::RowAction;
use crate::{
    SolveApp, manufacture_post_as as post_as, manufacture_post_rest as post_rest, manufacture_post_where as post_where, manufacture_rows as rows, tr,
    ui_kit,
};

/// The design's saved program `id`.
pub(crate) fn find<'a>(app: &'a SolveApp, id: &str) -> Option<&'a NcProgram> {
    app.session.doc.manufacture.nc_programs.iter().find(|p| p.id == id)
}

/// The program Post writes for `setup`: the `picked` one when it is the setup's, else the first not
/// posted yet, else one with all its toolpaths, else the first that was changed, else its first.
/// `None` when the setup was never posted.
pub(crate) fn to_post(app: &SolveApp, setup: &str, picked: Option<&str>) -> Option<String> {
    let its = || app.session.doc.manufacture.nc_programs.iter().filter(|p| p.setup == setup);
    if let Some(p) = its().find(|p| Some(p.id.as_str()) == picked) {
        return Some(p.id.clone());
    }
    let rows = program_rows(&app.session);
    let is = |id: &str, state: ProgramState| rows.iter().any(|r| r.id == id && r.state == state);
    // Its parts stay beside the whole one; it is that one that goes on.
    let whole = |p: &&NcProgram| p.try_as.is_none() && post_rest::holds_all(app, p) && its().any(|x| x.try_as.is_some());
    its()
        .find(|p| is(&p.id, ProgramState::NotPosted))
        .or_else(|| its().find(whole))
        .or_else(|| its().find(|p| is(&p.id, ProgramState::Changed)))
        .or_else(|| its().next())
        .map(|p| p.id.clone())
}

/// The form Post opens in place of posting, and what it says: `setup`'s first post asks how, and a
/// program with no machine to post for asks for one, where it is picked. With no program `picked`,
/// one that is as it was posted, or has no toolpath left, is not written while toolpaths of the
/// setup are in none: its form says which, to tick them there. The folder of a machine is asked for
/// once, by the first post that goes there (as `only_now`, when it is posted so this once).
pub(crate) fn first_asked(
    app: &SolveApp,
    setup: &str,
    program: Option<&str>,
    picked: Option<&str>,
    only_now: Option<&'static str>,
) -> Option<(ProgramForm, Option<String>)> {
    let Some(program) = program else { return Some((ProgramForm::first(app, setup), None)) };
    let mut form = ProgramForm::edit(app, program)?;
    let left = || {
        let asked_for = picked == Some(program);
        let as_posted = || program_rows(&app.session).iter().any(|r| r.id == program && matches!(r.state, ProgramState::Posted | ProgramState::NotChecked));
        let left = if asked_for { Vec::new() } else { in_no_program(app, setup) };
        let empty = || !app.session.doc.manufacture.setup(&form.setup).is_some_and(|s| s.operations.iter().any(|o| !form.left.contains(&o.id)));
        (!left.is_empty() && (empty() || as_posted())).then(|| tr!("ui.cam.nc.in_none", names = &left.join(", ")).to_string())
    };
    let no_folder = || {
        let p = find(app, program)?;
        post_where::no_folder(app, p, post_where::choice_of(app, p, only_now))
    };
    let why = form.no_machine(app).or_else(left).or_else(no_folder)?;
    if let Some(i) = only_now.and_then(|now| post_as::CHOICES.iter().position(|c| *c == now)) {
        form.post_as = i;
    }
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
    if post_rest::press(app, setup) == post_rest::Press::Asks && !left.is_empty() {
        if show_new(app, ui, setup, &left) {
            asked.action = Some(RowAction::PostPart { setup: setup.to_string(), part: post_rest::Part::Rest });
        }
    } else if !left.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(crate::manufacture_tree_row::indent());
            ui_kit::status_line(ui, &tr!("ui.cam.nc.in_none", names = &left.join(", ")), ui_kit::StatusTone::Warning);
        });
    }
    asked
}

/// The row under the programs for the toolpaths made since, `left` by name, and the button that
/// posts them; whether it was pressed.
fn show_new(app: &SolveApp, ui: &mut egui::Ui, setup: &str, left: &[String]) -> bool {
    let t = Tokens::get();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), crate::manufacture_tree_row::height(true)), Sense::hover());
    let picture = ui_kit::row_height() * 1.05;
    let start = rect.left() + crate::manufacture_tree_row::indent();
    let at = Rect::from_min_size(pos2(start, rect.center().y - picture / 2.0), vec2(picture, picture));
    crate::icons::paint_icon(ui.painter(), at, "cam_program", 1.0);
    let ready = crate::manufacture_actions::can_post(app, setup);
    let place = egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center));
    let button = ui
        .scope_builder(place, |ui| ui.add_enabled_ui(ready, |ui| ui_kit::button(ui, tr!("ui.cam.nc.post_rest"), ui_kit::Button::Small)).inner)
        .inner;
    crate::scenario::publish_target(&format!("cam:nc-rest:{setup}"), button.rect);
    let start = at.right() + t.space_8;
    let room = button.rect.left() - t.space_4 - start;
    let count = if left.len() == 1 {
        tr!("ui.cam.nc.new_toolpath").to_string()
    } else {
        tr!("ui.cam.nc.new_toolpaths", count = &left.len().to_string()).to_string()
    };
    let name = rows::words(ui, &count, ui_kit::type_face::semibold(t.font_label), t.form_ink, room);
    let detail = rows::words(ui, tr!("ui.cam.nc.not_posted"), FontId::proportional(t.font_small), t.form_dim, room);
    let top = rect.center().y - (name.size().y + detail.size().y) / 2.0;
    ui.painter().galley(pos2(start, top + name.size().y), detail, t.form_dim);
    ui.painter().galley(pos2(start, top), name, t.form_ink);
    response.on_hover_text(left.join("\n"));
    button.clicked()
}

/// The names of `setup`'s toolpaths that none of its programs has: one made after they were split
/// is posted by nothing until it is ticked.
pub(crate) fn in_no_program(app: &SolveApp, setup: &str) -> Vec<String> {
    let m = &app.session.doc.manufacture;
    let left = post_rest::new_toolpaths(app, setup);
    m.setup(setup).into_iter().flat_map(|s| &s.operations).filter(|o| left.contains(&o.id)).map(|o| o.name.clone()).collect()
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

/// The words under a program's name, and whether they are said in the warning color. A part of its
/// setup says which part, and what is run before it while something above it was never cut.
pub(crate) fn state_words(app: &SolveApp, row: &ProgramRow, program: &NcProgram) -> (String, bool) {
    let m = &app.session.doc.manufacture;
    let parts = m.nc_programs.iter().any(|p| p.setup == program.setup && p.try_as.is_some());
    let what = program.try_as.map(|letter| {
        let its: Vec<&str> =
            m.setup(&program.setup).into_iter().flat_map(|s| &s.operations).filter(|o| program.takes(&o.id)).map(|o| o.name.as_str()).collect();
        match its.as_slice() {
            [one] => (*one).to_string(),
            all => format!("{} · {}", post_as::names()[post_as::of_letter(letter)], tr!("ui.cam.nc.toolpaths_in", count = &all.len().to_string())),
        }
    });
    let number = |n: u32| match &what {
        Some(what) => what.clone(),
        None if parts && post_rest::holds_all(app, program) => format!("O{n:05} · {}", tr!("ui.cam.nc.whole_setup")),
        None => format!("O{n:05}"),
    };
    let Some(last) = &program.last_post else {
        return (format!("{} · {}", number(row.number), tr!("ui.cam.nc.not_posted")), false);
    };
    let at = crate::revision_dialog::local_time_words(&last.at).unwrap_or_default();
    if row.state == ProgramState::Changed {
        (format!("{} · {}", number(last.number), tr!("ui.cam.nc.changed")), true)
    } else if let Some((_, probe)) = before(m, program).angle {
        (format!("{} · {}", number(last.number), tr!("ui.cam.nc.angle_left_out", probe = &probe)), true)
    } else if !row.run_first.is_empty() && !before(m, program).never_posted.is_empty() {
        (format!("{} · {}", number(last.number), run_first_words(row)), true)
    } else if let Some(file) = last.at_machine.first().filter(|_| whole_is_proven(app, program)) {
        // Nothing takes it off the machine by itself: the row stays until a person deletes it.
        let folder = file.rsplit(['/', '\\']).nth(1).unwrap_or_default();
        (format!("{} · {}", number(last.number), tr!("ui.cam.nc.still_there", folder = folder)), false)
    } else if row.files_away {
        (format!("{} · {}", number(last.number), tr!("ui.cam.since.files_away")), false)
    } else if row.state == ProgramState::NotChecked && last.from.is_empty() {
        (format!("{} · {}", number(last.number), tr!("ui.cam.since.not_checked")), false)
    } else {
        (format!("{} · {}", number(last.number), tr!("ui.cam.nc.posted_at", time = &at)), false)
    }
}

/// Whether `program` is a try of a part of a setup whose whole program went out after it.
pub(crate) fn whole_is_proven(app: &SolveApp, program: &NcProgram) -> bool {
    let at = |p: &NcProgram| p.last_post.as_ref().map(|l| l.at.clone());
    let its = app.session.doc.manufacture.nc_programs.iter().filter(|p| p.setup == program.setup && p.try_as.is_none());
    program.try_as.is_some() && its.filter(|p| post_rest::holds_all(app, p)).any(|p| at(p) > at(program))
}

/// What is run before `row`'s program: `run OP50R1, OP50D1 first`.
fn run_first_words(row: &ProgramRow) -> String {
    tr!("ui.cam.nc.run_first", programs = &row.run_first.join(", ")).to_string()
}

fn show_row(app: &SolveApp, ui: &mut egui::Ui, row: &ProgramRow, program: &NcProgram, picked: bool) -> egui::Response {
    let t = Tokens::get();
    let side = ui_kit::row_height();
    let high = crate::manufacture_tree_row::height(true);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("cam_nc", &row.id)), Sense::click());
    if picked {
        rows::fill(ui, rect, t.selected_bg, true);
    } else if ui.rect_contains_pointer(rect) {
        rows::fill(ui, rect, t.hover, false);
    }
    let picture = side * 1.05;
    let left = rect.left() + crate::manufacture_tree_row::indent();
    let at = Rect::from_min_size(pos2(left, rect.center().y - picture / 2.0), vec2(picture, picture));
    crate::icons::paint_icon(ui.painter(), at, "cam_program", 1.0);
    let (ink, soft) = if picked { (t.selected_ink, t.selected_ink) } else { (t.form_ink, t.form_dim) };
    // At its end, where a toolpath has its marks: how many red lines it was posted with, else
    // whether its file is what the design makes now.
    let right = rect.right() - crate::manufacture_tree_row::MARKS;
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
    let (words, orange) = state_words(app, row, program);
    let detail = rows::words(ui, &words, FontId::proportional(t.font_small), if orange { t.warning } else { soft }, room);
    let top = rect.center().y - (name.size().y + detail.size().y) / 2.0;
    ui.painter().galley(pos2(start, top + name.size().y), detail, soft);
    ui.painter().galley(pos2(start, top), name, ink);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, format!("{full} · {words}")));
    crate::scenario::publish_target(&format!("cam:nc:{}", row.id), Rect::from_min_max(at.min, pos2(right, rect.bottom())));
    let first = if row.run_first.is_empty() { String::new() } else { format!("\n{}", run_first_words(row)) };
    let since: String = crate::manufacture_out_of_date::words(row).iter().map(|w| format!("\n{w}")).collect();
    response.on_hover_text(format!("{full}\n{words}{since}{first}"))
}

/// The tries a program is posted as by its menu, one at a time.
const TRIES: std::ops::Range<usize> = 1..6;

/// A program's right-click menu.
fn menu(app: &SolveApp, program: &NcProgram) -> Vec<ui_kit::Item> {
    use ui_kit::Item;
    let ready = crate::manufacture_actions::can_post(app, &program.setup);
    let folder = can_have_tries(app, program);
    // A part of the setup is only ever a try.
    let m = &app.session.doc.manufacture;
    let its_own = !m.nc_programs.iter().any(|p| p.setup == program.setup && p.try_as.is_none());
    let whole = folder && (program.try_as.is_none() || its_own && post_rest::holds_all(app, program));
    let last = program.last_post.as_ref();
    let names = post_as::names();
    let tries: Vec<Item> = TRIES.map(|i| Item::action(post_as::CHOICES[i], names[i], "cam_post").on(ready && folder)).collect();
    vec![
        Item::action("nc_post", tr!("manufacture.output.post"), "cam_post").on(ready),
        Item::submenu("nc_try", tr!("ui.cam.nc.post_try"), "cam_post", tries),
        Item::action("proven", tr!("ui.cam.nc.proven"), "shield").on(ready && whole),
        Item::action("next_revision", tr!("ui.cam.nc.next_revision"), "cam_op_number").on(ready && whole),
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
/// without a press, then its folder and setup sheet. `timed`: its time is on another line.
pub(crate) fn detail(app: &SolveApp, ui: &mut egui::Ui, id: &str, timed: bool) {
    let Some(last) = find(app, id).and_then(|p| p.last_post.clone()) else { return };
    for (k, name) in last.left_out.iter().enumerate() {
        ui_kit::text(ui, &tr!("ui.cam.nc.left_out", name = name), ui_kit::Text::Report(&format!("cam_nc_left_out_{k}"), true));
    }
    if last.unchecked {
        ui_kit::text(ui, tr!("ui.cam.nc.unchecked"), ui_kit::Text::Report("cam_nc_unchecked", true));
    }
    if let Some(runs) = last.runs.filter(|_| !timed) {
        let time = crate::manufacture_actions::clock(runs);
        ui_kit::status_line(ui, &tr!("manufacture.output.at_least", time = &time), ui_kit::StatusTone::Dim);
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
    /// The machine saved with it by an earlier version, when that is not its setup's.
    pub machine: Option<String>,
    pub folder: String,
    /// The folders it goes to as a try or the setup's program, and as proven or a new revision.
    to: [post_where::Ticks; 2],
    /// The setup is asked for, to pick its machine there.
    pub(crate) to_setup: bool,
    /// The toolpaths that are not in it, by id.
    pub left: Vec<String>,
    post_as: usize,
    /// Whether that was picked by a person: until then it goes by the toolpaths ticked.
    by_hand: bool,
    /// The name, number and folder the standard gives, as the boxes show them.
    standard: [String; 3],
}

impl ProgramForm {
    /// The form for `setup`'s first program.
    #[must_use]
    pub fn first(app: &SolveApp, setup: &str) -> Self {
        let standard = standard(app, setup, &first_program(&app.session, setup));
        let [name, number, folder] = standard.clone();
        let mut f = ProgramForm {
            setup: setup.into(),
            editing: None,
            name,
            number,
            machine: None,
            folder,
            to: [PostTo::Machine.into(), PostTo::Part.into()],
            to_setup: false,
            left: Vec::new(),
            post_as: 0,
            by_hand: false,
            standard,
        };
        f.by_toolpaths(app);
        f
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
        let post_as = p.try_as.map_or_else(|| post_as::CHOICES.iter().position(|c| *c == picked).unwrap_or_default(), post_as::of_letter);
        Some(ProgramForm {
            to: [p.goes_to(false).into(), p.goes_to(true).into()],
            to_setup: false,
            machine: p.machine.filter(|m| Some(m) != setup.machine.as_ref()),
            setup: p.setup,
            editing: Some(p.id),
            name,
            number,
            folder,
            left,
            post_as,
            by_hand: true,
            standard,
        })
    }

    /// What it is posted as while nobody picked that: a part of the setup is a try, and so is a rough
    /// alone, as nothing in it finishes; anything else is the setup's program.
    fn by_toolpaths(&mut self, app: &SolveApp) {
        if self.by_hand {
            return;
        }
        let setup = app.session.doc.manufacture.setup(&self.setup);
        let cutting = || setup.into_iter().flat_map(|s| &s.operations).filter(|o| !o.suppressed);
        let letter = try_letter(cutting().filter(|o| !self.left.contains(&o.id)));
        let whole = letter != 'R' && !cutting().any(|o| self.left.contains(&o.id));
        self.post_as = if whole || !self.has_folder(app) { 0 } else { post_as::of_letter(letter) };
    }

    /// Whether it goes to a folder, which names a try by what is in it.
    fn has_folder(&self, app: &SolveApp) -> bool {
        app.session.cam_job.sheet_folder.is_some() || !self.folder.trim().is_empty()
    }

    /// The name of each choice with what it would post under beside it, once the folder is read. The
    /// name box shows the picked one's while nobody typed there.
    fn named_choices(&mut self, app: &mut SolveApp, ctx: &egui::Context) -> Vec<String> {
        let folder = self.folder.trim().to_string();
        let names = post_as::names();
        let full: Vec<Option<String>> = (0..names.len())
            .map(|i| match post_as::CHOICES[i] {
                "next_revision" => None,
                _ => post_rest::next_full(app, ctx, &self.setup, post_as::letter(i), &folder),
            })
            .collect();
        if let Some(name) = full.get(self.post_as).cloned().flatten()
            && !self.standard[0].is_empty()
            && self.name == self.standard[0]
        {
            (self.name, self.standard[0]) = (name.clone(), name);
        }
        let short = solidcraft_engine::cmd::manufacture_try_files::short_name;
        names.iter().zip(&full).map(|(n, full)| full.as_ref().map_or_else(|| (*n).to_string(), |f| format!("{n} · {}", short(f)))).collect()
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

    /// The folder rows' ticks for what it is posted as now.
    fn ticks(&mut self) -> &mut post_where::Ticks {
        let last = post_where::is_final(post_as::CHOICES.get(self.post_as).copied().unwrap_or_default());
        &mut self.to[usize::from(last)]
    }

    /// What to say when it goes nowhere yet: nothing is ticked, or its machine's folder was never
    /// picked.
    fn no_place(&mut self, app: &SolveApp) -> Option<String> {
        let ticks = *self.ticks();
        if !self.has_folder(app) {
            return None;
        }
        if ticks.saved().is_none() {
            return Some(tr!("ui.cam.nc.tick_folder").to_string());
        }
        let (id, name) = post_where::machine_of(app, &self.setup, self.machine.as_deref()).filter(|_| ticks.machine)?;
        post_where::folder_of(app, &id).is_none().then(|| tr!("ui.cam.nc.pick_folder", machine = &name).to_string())
    }

    /// The probe of the part's angle that its toolpaths turn by, when it is not ticked.
    fn angle_left_out(&self, app: &SolveApp) -> Option<String> {
        let m = &app.session.doc.manufacture;
        let ticked = m.setup(&self.setup)?.operations.iter().map(|o| o.id.clone()).filter(|id| !self.left.contains(id));
        let draft = NcProgram {
            id: self.editing.clone().unwrap_or_default(),
            setup: self.setup.clone(),
            operations: Some(ticked.collect()),
            try_as: Some(post_as::letter(self.post_as).unwrap_or('T')),
            ..NcProgram::default()
        };
        before(m, &draft).angle.map(|(_, probe)| probe)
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
            "try_as": post_as::letter(self.post_as).map(String::from).unwrap_or_default(),
        });
        if self.has_folder(app) {
            for (key, ticks) in [("try_to", self.to[0]), ("proven_to", self.to[1])] {
                if let Some(to) = ticks.saved() {
                    p[key] = json!(to);
                }
            }
        }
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
    /// The choice it posts as, by its place in [`post_as::CHOICES`]; a try is saved with the program.
    pub post_as: usize,
    pub post: bool,
}

/// A text box with `tip` over its label.
fn typed(ui: &mut egui::Ui, tip: &str, label: &str, text: &mut String, hint: &str) {
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::text_row(ui, label, text, hint));
}

/// The machine as plain text, as it is picked in the setup, and which one that is. With none there a
/// button goes to the setup; one saved with the program that is not the setup's is said in red, with
/// a button that lets it go.
fn machine_row(app: &SolveApp, ui: &mut egui::Ui, f: &mut ProgramForm) -> Option<(String, String)> {
    let machine = post_where::machine_of(app, &f.setup, f.machine.as_deref());
    let setups = post_where::machine_of(app, &f.setup, None);
    let shown = machine.as_ref().map_or(tr!("ui.cam.machine_none"), |(_, name)| name.as_str());
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.nc.machine_tip"), |ui| ui_kit::value_row(ui, tr!("ui.cam.machine"), shown));
    if machine.is_none() {
        f.to_setup |= ui_kit::action_row(ui, "cam_nc_to_setup", tr!("ui.cam.nc.machine_in_setup"));
    }
    if let (Some(_), Some((_, name))) = (&f.machine, &setups) {
        ui_kit::text(ui, &tr!("ui.cam.nc.other_machine", machine = name), ui_kit::Text::Report("cam_nc_other_machine", true));
        if ui_kit::action_row(ui, "cam_nc_setups_machine", &tr!("ui.cam.nc.use_machine", machine = name)) {
            f.machine = None;
            return setups;
        }
    }
    machine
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
    let machine = machine_row(app, ui, f);
    if f.has_folder(app) {
        let tip = tr!("manufacture.post_as.tip");
        let choices = f.named_choices(app, ui.ctx());
        let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
        let was = f.post_as;
        ui_kit::with_row_label_tooltip(ui, tip, |ui| {
            ui_kit::choice_row(ui, tr!("manufacture.post_as.label"), "cam_nc_post_as", &mut f.post_as, &choices)
        });
        f.by_hand |= f.post_as != was;
    } else {
        f.post_as = 0;
    }
    let mut pick = false;
    if f.has_folder(app) {
        if let Some(machine) = &machine {
            post_where::machine_row(app, ui, machine, &mut f.ticks().machine);
        }
        let folder = f.folder.clone();
        pick = post_where::part_row(app, ui, &folder, &mut f.ticks().part);
    } else {
        typed(ui, tr!("ui.cam.nc.folder_tip"), tr!("ui.cam.nc.folder"), &mut f.folder, tr!("ui.cam.nc.folder_hint"));
        pick |= app.services.pick_folder.is_some() && ui_kit::action_row(ui, "cam_nc_browse", tr!("ui.cam.nc.browse"));
    }
    if pick {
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
            if on != was {
                f.by_toolpaths(app);
            }
        }
    });
    // Over the buttons, so the boxes keep their place as it comes and goes.
    if let Some(probe) = f.angle_left_out(app) {
        ui_kit::text(ui, &tr!("ui.cam.nc.angle_left_out_tip", probe = &probe), ui_kit::Text::Report("cam_nc_angle", true));
    }
    if let Some(taken) = f.number_taken(app) {
        ui_kit::text(ui, &taken, ui_kit::Text::Report("cam_nc_number_taken", true));
    }
    crate::manufacture_actions::found_line(app, ui, &f.setup);
    let ready = crate::manufacture_actions::can_post(app, &f.setup);
    let mut run = None;
    let (open, post) =
        crate::manufacture_window::form_buttons_first(ui, (tr!("manufacture.output.post"), "cam_post", ready), || f.save(app), &mut run, error);
    if let Some(why) = f.no_machine(app).or_else(|| f.no_place(app)).filter(|_| post) {
        *error = Some(why);
    } else if let Some(run) = run {
        *pressed = Some(Pressed { run, post_as: if post_as::letter(f.post_as).is_some() { 0 } else { f.post_as }, post });
    }
    open
}

#[cfg(test)]
#[path = "manufacture_nc_program_tests.rs"]
pub(crate) mod tests;
