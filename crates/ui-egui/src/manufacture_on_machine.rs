//! "Set its place on the machine", under More on the card of the bottom fixture: where it stands on
//! the machine's table (George, 2026-12-22: "i would like to be able to select where it a fixture is
//! on the machine"). Not ticked, the setup says nothing of it: a place nobody gave would be checked
//! as if it were true. Typed from the middle of the table where the machine's table is known, else as
//! machine coordinates. The engine works the work offset's place out from it.

use egui::Stroke;
use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_on_machine as engine;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{OffsetFrom, OffsetPlace, TableTop};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_window::Form;
use crate::manufacture_workholding::WorkholdingFields;
use crate::ui_kit;
use crate::viewport::Proj;

/// The rows on the card of the fixture on the table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OnMachine {
    /// Whether the place is given: the rows count only then.
    pub set: bool,
    pub x: String,
    pub y: String,
    /// Asked only where the table is not known: machine Z.
    pub z: String,
    /// The machine the rows are for, and its table.
    machine: Option<String>,
    table: Option<TableTop>,
    /// The place the setup was opened with: the fixture and its mount, in machine coordinates.
    opened: Option<(String, [f64; 3])>,
    /// The rows and their machine once `opened` was put in them.
    was: Option<([String; 3], Option<String>)>,
}

impl OnMachine {
    /// For a setup being edited, from its `offset_place`.
    pub(crate) fn opened(place: &Value) -> OnMachine {
        let place: Option<OffsetPlace> = serde_json::from_value(place.clone()).ok();
        let opened = place.and_then(|p| match p.from {
            OffsetFrom::Fixture { use_id, mount } => Some((use_id, mount)),
            OffsetFrom::Typed => None,
        });
        OnMachine { opened, ..OnMachine::default() }
    }

    /// Puts the rows on `machine`, whose table is `table`. From the middle of a table and machine
    /// coordinates are different numbers, so going from one to the other empties the rows; back on
    /// the machine the setup was opened with, they are as it was.
    fn put_on(&mut self, machine: Option<&str>, table: Option<TableTop>) {
        if self.table.is_some() != table.is_some() {
            let opened = self.was.as_ref().filter(|(_, on)| on.as_deref() == machine);
            self.set = opened.is_some() && self.opened.is_some();
            [self.x, self.y, self.z] = opened.map(|(rows, _)| rows.clone()).unwrap_or_default();
        }
        self.table = table;
        self.machine = machine.map(str::to_string);
    }

    /// Gives the place or takes it off. A new one starts at the middle of the table; where the table
    /// is not known, 0 is only the machine's own zero, so the rows ask for their numbers.
    fn tick(&mut self, on: bool) {
        self.set = on;
        for row in [&mut self.x, &mut self.y, &mut self.z] {
            if on && self.table.is_some() && row.trim().is_empty() {
                *row = "0".into();
            }
        }
    }

    /// Whether the rows say where the fixture is: ticked, and with no number still asked for.
    fn given(&self) -> bool {
        self.set && (self.table.is_some() || self.rows().iter().all(|row| !row.is_empty()))
    }

    fn rows(&self) -> [String; 3] {
        [self.x.trim().to_string(), self.y.trim().to_string(), self.z.trim().to_string()]
    }
}

/// Follows the setup's machine: its table, and the saved place in rows measured on it.
pub(crate) fn refresh(app: &SolveApp, f: &mut WorkholdingFields, machine: Option<&str>) {
    let rows = &mut f.build.on_machine;
    if rows.was.is_some() && rows.machine.as_deref() == machine {
        return;
    }
    let doc = &app.session.doc;
    rows.put_on(machine, machine.and_then(|id| engine::table(&doc.manufacture, id)));
    if rows.was.is_none() {
        if let Some((_, at)) = &rows.opened {
            let from = rows.table.as_ref().map_or([0.0; 3], |t| t.middle);
            let shown = |k: usize| length_input::shown(doc, at[k] - from[k]);
            (rows.x, rows.y, rows.z) = (shown(0), shown(1), shown(2));
            rows.set = true;
        }
        rows.was = Some((rows.rows(), rows.machine.clone()));
    }
}

/// The bottom fixture's id.
fn bottom(doc: &Document, f: &WorkholdingFields) -> Option<String> {
    let uses = crate::manufacture_workholding::uses_of(doc, f).ok()?;
    engine::on_the_table(&uses).map(|u| u.use_id().to_string())
}

/// The `offset_place` parameter the rows make: `None` when they are as the setup was opened.
///
/// # Errors
/// A row that is not a length.
pub(crate) fn param(doc: &Document, f: &WorkholdingFields) -> Result<Option<Value>, String> {
    let rows = &f.build.on_machine;
    let now = rows.rows();
    if !rows.given() {
        return Ok(rows.opened.is_some().then(|| json!({ "at": null })));
    }
    let Some(id) = bottom(doc, f) else { return Ok(None) };
    if rows.opened.as_ref().is_some_and(|(was, _)| *was == id) && rows.was.as_ref().is_some_and(|(was, on)| *was == now && *on == rows.machine) {
        return Ok(None);
    }
    let read =
        |t: &str| if t.is_empty() { Ok(0.0) } else { length_input::eval(doc, t, Kind::Length).map_err(|_| tr!("ui.cam.on_machine_bad").to_string()) };
    let (x, y, z) = (read(&now[0])?, read(&now[1])?, read(&now[2])?);
    let mount = match &rows.table {
        // It stands on the table's top; a saved height off it stays.
        Some(t) => [t.middle[0] + x, t.middle[1] + y, t.middle[2] + z],
        None => [x, y, z],
    };
    Ok(Some(json!({ "fixture": id, "mount": mount })))
}

/// Whether fixture `i` is the one that stands on the machine's table, whose card has the rows.
pub(crate) fn on_the_table(doc: &Document, f: &WorkholdingFields, i: usize) -> bool {
    f.build.on_machine.machine.is_some() && f.uses.get(i).is_some_and(|u| bottom(doc, f).is_some_and(|id| id == u.use_id()))
}

/// The rows, under More on the card of the fixture called `name`, which stands on the table: a
/// tick, and with it the place, which starts at the middle of the table.
pub(crate) fn show_rows(ui: &mut egui::Ui, rows: &mut OnMachine, name: &str) {
    let known = rows.table.is_some();
    let mut tip = if known { tr!("ui.cam.on_machine_middle", name = name) } else { tr!("ui.cam.on_machine_typed", name = name) };
    if rows.table.as_ref().is_some_and(|t| !t.measured) {
        tip = format!("{tip}\n{}", tr!("ui.cam.on_machine_nominal"));
    }
    if ui_kit::checkbox_row_with_help(ui, "cam_on_machine", tr!("ui.cam.on_machine"), rows.set, &tip) {
        rows.tick(!rows.set);
    }
    if !rows.set {
        return;
    }
    let (x, y) =
        if known { (tr!("ui.cam.on_machine_x"), tr!("ui.cam.on_machine_y")) } else { (tr!("ui.cam.on_machine_mx"), tr!("ui.cam.on_machine_my")) };
    let empty = if known { "0" } else { tr!("ui.cam.on_machine_needed") };
    ui_kit::with_row_label_tooltip(ui, &tip, |ui| {
        ui_kit::hint_row(ui, x, &mut rows.x, empty);
        ui_kit::hint_row(ui, y, &mut rows.y, empty);
        if !known {
            ui_kit::hint_row(ui, tr!("ui.cam.on_machine_mz"), &mut rows.z, empty);
        }
    });
}

/// Draws the machine's table round the fixtures while the setup form is open and says where it is.
pub(crate) fn show(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    let edge = || {
        let Form::Setup(f) = app.manufacture.as_ref()?.form.as_ref()? else { return None };
        let table = f.workholding.build.on_machine.table.as_ref()?;
        let made = f.preview.as_ref()?.1.as_ref()?.made.as_ref()?;
        engine::table_edge(&made.0, table)
    };
    let Some(edge) = edge() else { return };
    let ink = Stroke::new(1.5, Tokens::get().dimension);
    for pair in edge.windows(2) {
        if let [a, b] = pair
            && let (Some(a), Some(b)) = (proj.to_screen((*a).into()), proj.to_screen((*b).into()))
        {
            painter.line_segment([a, b], ink);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_on_machine_tests.rs"]
mod tests;
