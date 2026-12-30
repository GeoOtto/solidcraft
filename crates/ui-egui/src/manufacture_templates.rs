//! Setup templates in the Manufacture workspace: the shop's saved way of starting a setup on a
//! machine (like a CAM template per machine, "UMC-500 A: vise on riser"). A new setup's form has a
//! Template row at the top: picking one fills the form (stock, fixtures, which way the part sits,
//! work offset, machine) and nothing is made until Save, so a template never hides a choice. A new
//! setup on a machine that has templates starts from that machine's first one (George's card,
//! 2026-12-06). A setup's right-click menu saves its choices as a template.
//!
//! Templates are files in the fixture library folder (Preferences); the engine reads and writes
//! them (`cam.setup.templates`, `cam.setup.template_params`, `cam.setup.save_template`).

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_fixture_piece::PieceNow;
use solidcraft_engine::cmd::manufacture_templates::left_out;
use solidcraft_engine::doc::manufacture::model::DesignPiece;
use solidcraft_engine::schema::manufacture_templates::TemplateLeaves;

use crate::SolveApp;
use crate::manufacture_fixture_view::piece_state;
use crate::manufacture_shop_folder as shop_folder;
use crate::manufacture_window::SetupForm;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// What a new setup starts from once the templates are read.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Start {
    /// Nothing picked.
    #[default]
    Blank,
    /// The first template of the setup's machine (a plain New Setup), when it has any.
    MachineFirst,
    /// The first template in the list (New Setup from Template), its machine's default first.
    First,
}

/// The Template row of a new setup's form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemplateChoice {
    /// The folder the list was read from; `None` before the first read.
    pub read: Option<String>,
    /// `(id, label, machine)`, in the engine's order.
    pub list: Vec<(String, String, Option<String>)>,
    /// Those of `list` with fixtures: `(id, name, machine)`. Offered in the Fixture section as what
    /// usually stands on that machine; one that names no machine (empty) on every one.
    pub usual: Vec<(String, String, String)>,
    /// 0: none; `i`: `list[i - 1]`.
    pub pick: usize,
    /// The pick the form was last filled from.
    pub applied: usize,
    pub start: Start,
    /// What the picked template named that is not there, or why the list could not be read.
    pub notes: Vec<String>,
}

impl TemplateChoice {
    pub fn starting(start: Start) -> Self {
        Self { start, ..Self::default() }
    }
}

fn read_list(app: &mut SolveApp, folder: &str, usual: &mut Vec<(String, String, String)>) -> Result<Vec<(String, String, Option<String>)>, String> {
    let answer = app.session.execute("cam.setup.templates", &json!({ "folder": folder })).map_err(|e| shop_folder::why(folder, &e.to_string()))?;
    let held = answer["templates"].as_array().into_iter().flatten().filter(|t| t["fixtures"].as_array().is_some_and(|x| !x.is_empty()));
    *usual = held
        .filter_map(|t| {
            let id = t["id"].as_str()?;
            Some((id.to_string(), t["name"].as_str().unwrap_or(id).to_string(), t["machine"].as_str().unwrap_or_default().to_string()))
        })
        .collect();
    Ok(answer["templates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let id = t["id"].as_str()?.to_string();
            let name = t["name"].as_str().unwrap_or(&id).to_string();
            let machine = t["machine"].as_str().map(str::to_string);
            let label = match &machine {
                Some(m) => format!("{m}: {name}"),
                None => name,
            };
            Some((id, label, machine))
        })
        .collect())
}

/// Fill a new setup's form from template `id`: its stock, fixtures, axes, work offset, machine and
/// a zero on its fixtures' named places. The part bodies stay the form's own, and so does the
/// origin when the template has no zero.
pub fn fill(app: &mut SolveApp, f: &mut SetupForm, id: &str) -> Result<Vec<String>, String> {
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    let answer = app
        .session
        .execute("cam.setup.template_params", &json!({ "folder": folder, "template": id }))
        .map_err(|e| shop_folder::why(&folder, &e.to_string()))?;
    let preview = &answer["preview"];
    let doc = &app.session.doc;
    if preview["stock"].is_object() {
        let mut stock = crate::manufacture_stock::edit_fields(doc, preview, f.stock.bodies.clone(), f.stock.setups.clone());
        stock.loaded = None;
        // Where the template's stock stood on its own job says nothing here: only how far off the
        // middle of the part it was.
        stock.stands = None;
        for (typed, off) in stock.off_center.iter_mut().zip(preview["off_center"].as_array().into_iter().flatten()) {
            *typed = crate::length_input::shown(doc, off.as_f64().unwrap_or_default());
        }
        if let Some(top) = preview["over_part"].as_f64() {
            stock.fixed_top = crate::length_input::shown(doc, top);
        }
        f.stock = stock;
    }
    let axes = &preview["wcs"];
    if axes["z_axis"].is_array() {
        let placed = crate::manufacture_setup::Placement::edit(f.place.bodies.clone(), &json!({ "wcs": axes }));
        f.place.z = placed.z;
        f.place.x = placed.x;
    }
    if axes["offset"].is_object() {
        f.offset = crate::manufacture_window::offset_text(&axes["offset"]);
    }
    fill_fixtures(app, f, preview);
    // A template with no machine keeps the one the form shows.
    if let Some(m) = preview["machine"].as_str() {
        f.machine = Some(m.to_string());
    }
    Ok(answer["findings"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect())
}

/// The fixtures of a template's `preview`, and its zero on them (a vise's fixed jaw face, bed and
/// center) when it has one.
fn fill_fixtures(app: &SolveApp, f: &mut SetupForm, preview: &Value) {
    let uses: Vec<solidcraft_engine::doc::manufacture::model::FixtureUse> =
        serde_json::from_value(preview["workholding"].clone()).unwrap_or_default();
    f.workholding = crate::manufacture_workholding::template_fields(&app.session.doc, &uses);
    f.workholding.same_part = crate::manufacture_same_part::SamePartFields::started(preview);
    if let Some(picks) = preview["zero_from"].as_array().filter(|p| !p.is_empty()) {
        f.place.origin = crate::manufacture_setup::Origin::Picks(picks.clone());
    }
}

/// What usually stands on the setup's machine, one press each, while the setup has no fixture
/// (George, 2026-12-29: "quick selection of common machine fixtures", its riser and zero with it).
/// Nothing else in the form changes: not the stock, the orientation or the machine.
pub(crate) fn show_usual(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm) {
    if !f.workholding.uses.is_empty() {
        return;
    }
    let on = f.machine.as_deref().unwrap_or_default();
    let here: Vec<(String, String)> =
        f.template.usual.iter().filter(|(.., m)| m.is_empty() || m == on).map(|(id, name, _)| (id.clone(), name.clone())).collect();
    // An empty row still takes a line's room.
    if here.is_empty() {
        return;
    }
    let mut pressed = None;
    ui.horizontal_wrapped(|ui| {
        for (id, name) in &here {
            let button = ui_kit::icon_label_button(ui, name, "cam_template", true, false).backing_on_hover_text(tr!("ui.cam.fix_usual_tip"));
            crate::scenario::publish_target(&format!("cam:usual-fixtures:{id}"), button.rect);
            if button.clicked() {
                pressed = Some(id.clone());
            }
        }
    });
    let Some(id) = pressed else { return };
    f.template.notes = take_usual(app, f, &id).unwrap_or_else(|e| vec![e]);
}

fn take_usual(app: &mut SolveApp, f: &mut SetupForm, id: &str) -> Result<Vec<String>, String> {
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    let answer = app
        .session
        .execute("cam.setup.template_params", &json!({ "folder": folder, "template": id }))
        .map_err(|e| shop_folder::why(&folder, &e.to_string()))?;
    let preview = &answer["preview"];
    fill_fixtures(app, f, preview);
    let zeroed = preview["zero_from"].as_array().is_some_and(|p| !p.is_empty());
    let offset = &preview["wcs"]["offset"];
    if zeroed && offset.is_object() {
        f.offset = crate::manufacture_window::offset_text(offset);
    }
    Ok(answer["findings"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect())
}

fn apply(app: &mut SolveApp, f: &mut SetupForm) {
    let pick = f.template.pick;
    f.template.applied = pick;
    f.template.notes.clear();
    let Some((id, _, _)) = pick.checked_sub(1).and_then(|i| f.template.list.get(i)).cloned() else { return };
    match fill(app, f, &id) {
        Ok(notes) => f.template.notes = notes,
        Err(e) => f.template.notes = vec![e],
    }
}

/// Read the list when the folder is first known or changes, and start the form as asked.
pub fn refresh(app: &mut SolveApp, f: &mut SetupForm) {
    let folder = crate::manufacture_fixture_view::library_folder(app, f.template.read.is_none());
    if f.template.read.as_deref() == Some(folder.as_str()) {
        return;
    }
    f.template.read = Some(folder.clone());
    f.template.list.clear();
    f.template.usual.clear();
    f.template.notes.clear();
    f.template.pick = 0;
    f.template.applied = 0;
    if folder.trim().is_empty() {
        if f.template.start == Start::First {
            f.template.notes.push(tr!("ui.cam.template_no_folder").to_string());
        }
        return;
    }
    match read_list(app, &folder, &mut f.template.usual) {
        Ok(list) => f.template.list = list,
        Err(e) => {
            f.template.notes.push(e);
            return;
        }
    }
    let first = match std::mem::take(&mut f.template.start) {
        Start::Blank => None,
        Start::First => (!f.template.list.is_empty()).then_some(0),
        Start::MachineFirst => f.machine.as_ref().and_then(|m| f.template.list.iter().position(|(_, _, tm)| tm.as_ref() == Some(m))),
    };
    if let Some(i) = first {
        f.template.pick = i + 1;
        apply(app, f);
    }
}

/// The Template row at the top of a new setup's form.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut SetupForm, open: bool) {
    if open && !f.template.list.is_empty() {
        let mut names = vec![tr!("ui.cam.template_none").to_string()];
        names.extend(f.template.list.iter().map(|(_, label, _)| label.clone()));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.template_tip"), |ui| {
            ui_kit::choice_row(ui, tr!("ui.cam.template"), "cam_setup_template", &mut f.template.pick, &names);
        });
        if f.template.pick != f.template.applied {
            apply(app, f);
        }
    }
    // A folder out of reach is said once, for the whole form.
    for note in f.template.notes.iter().filter(|n| **n != shop_folder::away()) {
        ui_kit::status_line(ui, note, ui_kit::StatusTone::Warning);
    }
}

/// The Save as Template form, from a setup's right-click menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SaveTemplateForm {
    pub setup: String,
    pub name: String,
    pub default: bool,
    pub replace: bool,
}

/// The parameters Save as Template sends, or why it can't.
pub fn save_params(app: &SolveApp, f: &SaveTemplateForm) -> Result<Value, String> {
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    if folder.is_empty() {
        return Err(tr!("ui.cam.template_no_folder").to_string());
    }
    if f.name.trim().is_empty() {
        return Err(tr!("ui.cam.template_name_first").to_string());
    }
    Ok(json!({ "folder": folder, "setup": f.setup, "name": f.name.trim(), "default": f.default, "replace": f.replace }))
}

/// What a save found the template can't keep, which couldn't be told before it.
pub(crate) fn not_kept(saved: &Value) -> Option<String> {
    let left = saved["left_out"].as_array()?;
    left.iter().any(|l| l == "stock_place").then(|| tr!("ui.cam.template_no_stock_place").to_string())
}

/// The setup's fixtures with a plate or soft jaws a person changed in the design: a template keeps
/// the library's fixture, not that change.
fn changed_in_design(app: &SolveApp, setup: &str) -> Vec<String> {
    let changed = |piece: &DesignPiece| piece_state(app, piece).0 == PieceNow::Edited;
    let uses = app.session.doc.manufacture.setup(setup).map(|s| s.workholding.as_slice()).unwrap_or_default();
    uses.iter().filter(|u| u.piece.iter().chain(&u.jaws).any(changed)).map(|u| u.def.name.clone()).collect()
}

/// The Save as Template form. False when it closes.
pub fn save_form(
    app: &SolveApp,
    ui: &mut egui::Ui,
    f: &mut SaveTemplateForm,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    ui_kit::text(ui, tr!("cmd.cam.setup.save_template"), ui_kit::Text::Heading("cam_save_template"));
    ui_kit::text_row(ui, tr!("ui.cam.name"), &mut f.name, tr!("ui.cam.template_name_hint"));
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.template_default_tip"), |ui| ui_kit::checkbox(ui, tr!("ui.cam.template_default"), &mut f.default));
    ui_kit::checkbox(ui, tr!("ui.cam.template_replace"), &mut f.replace);
    let changed = changed_in_design(app, &f.setup);
    if !changed.is_empty() {
        let line = tr!("ui.cam.fix_piece_not_in_template", names = changed.join(", ").as_str());
        ui_kit::text(ui, &line, ui_kit::Text::Note("cam_template_piece_changed"));
    }
    // What the template can't keep is said before it is saved: each job sets it.
    for leaves in app.session.doc.manufacture.setup(&f.setup).map(left_out).unwrap_or_default() {
        let (id, line) = match leaves {
            TemplateLeaves::Stock => ("cam_template_no_stock", tr!("ui.cam.template_no_stock")),
            TemplateLeaves::StockPlace => ("cam_template_no_stock_place", tr!("ui.cam.template_no_stock_place")),
            TemplateLeaves::StockChanges => ("cam_template_no_stock_changes", tr!("ui.cam.template_no_stock_changes")),
            TemplateLeaves::DesignFixtures => ("cam_template_no_design_fixtures", tr!("ui.cam.template_no_design_fixtures")),
            TemplateLeaves::Joints => ("cam_template_no_joints", tr!("ui.cam.template_no_joints")),
            TemplateLeaves::Material => ("cam_template_no_material", tr!("ui.cam.template_no_material")),
            TemplateLeaves::Zero => ("cam_template_no_zero", tr!("ui.cam.template_no_zero")),
        };
        ui_kit::text(ui, line, ui_kit::Text::Note(id));
    }
    crate::manufacture_window::form_buttons(ui, || save_params(app, f).map(|p| ("cam.setup.save_template", p)), run, error)
}

#[cfg(test)]
#[path = "manufacture_templates_tests.rs"]
mod tests;
